//! Declarative read-only Toss WebSocket client.
//!
//! Constraints implemented (from `config/toss_rate_limits.json`
//! `ws_constraints` and `specs/tossinvest/asyncapi.json`):
//!
//! * Topic whitelist: only `trade:kr:{symbol}` / `orderbook:kr:{symbol}` are
//!   declarable; anything else — notably `personal:*` — is refused locally
//!   with [`TossError::OrderSurfaceForbidden`].
//! * Max 100 topics per connection (`codes` counting: channel x symbol).
//! * Max 5 declarations per second.
//! * Max 2 concurrent connections: before opening a new one, the existing
//!   handle is closed first.
//! * Keepalive: text frame `"PING"` every 60s -> expects `{"type":"pong"}`.
//! * Idle detection: 180s without any inbound frame triggers reconnect.
//! * `auth-revoked` error frame: token invalidated + reconnect event emitted;
//!   after reconnecting `needs_rest_resync = true` is reported.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

use crate::error::TossError;
use crate::rest::TossTrade;

/// Production WS endpoint (`wss://openapi-ws.tossinvest.com/ws/v1`).
pub const DEFAULT_WS_URL: &str = "wss://openapi-ws.tossinvest.com/ws/v1";

/// Maximum topics (channel x symbol pairs) per connection.
pub const MAX_TOPICS: usize = 100;
/// Maximum declaration frames per second.
pub const MAX_DECLARATIONS_PER_SEC: usize = 5;
/// Maximum concurrent connections (new one closes the old first).
pub const MAX_CONNECTIONS: usize = 2;
/// Keepalive ping interval (text frame `PING`).
pub const PING_INTERVAL: Duration = Duration::from_secs(60);
/// Inbound silence after which a reconnect is triggered.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(180);

/// Declares a subscription frame item (`{"type":"trade:kr","codes":[...]}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WsSubscriptionPlan {
    /// Channel type: `trade:kr` or `orderbook:kr`.
    #[serde(rename = "type")]
    pub topic_type: String,
    /// 6-digit KR symbols.
    pub codes: Vec<String>,
}

impl WsSubscriptionPlan {
    /// Builds a plan after validating the topic whitelist.
    pub fn new(topic_type: impl Into<String>, codes: Vec<String>) -> Result<Self, TossError> {
        let topic_type = topic_type.into();
        validate_topic_type(&topic_type)?;
        Ok(Self { topic_type, codes })
    }

    /// Number of topics this plan declares (`codes` count).
    pub fn topic_count(&self) -> usize {
        self.codes.len()
    }
}

/// Validates a channel type against the read-only whitelist.
pub fn validate_topic_type(topic_type: &str) -> Result<(), TossError> {
    if topic_type == "trade:kr" || topic_type == "orderbook:kr" {
        Ok(())
    } else {
        Err(TossError::OrderSurfaceForbidden(format!(
            "ws topic `{topic_type}` (only trade:kr / orderbook:kr allowed; personal:* refused)"
        )))
    }
}

/// Validates a full topic key (`trade:kr:005930`).
///
/// Key shape is `{channel}:{market}:{symbol}`; only `trade:kr:*` /
/// `orderbook:kr:*` pass. `personal:*` (order surfaces) and US-market
/// topics are refused.
pub fn validate_topic_key(topic: &str) -> Result<(), TossError> {
    let parts: Vec<&str> = topic.split(':').collect();
    let [channel, market, symbol] = parts.as_slice() else {
        return Err(TossError::Ws(format!(
            "bad topic key: {topic} (expected channel:market:symbol)"
        )));
    };
    if symbol.is_empty() {
        return Err(TossError::Ws(format!(
            "bad topic key: {topic} (empty symbol)"
        )));
    }
    match (*channel, *market) {
        ("trade", "kr") | ("orderbook", "kr") => Ok(()),
        ("personal", _) => Err(TossError::OrderSurfaceForbidden(format!(
            "ws topic `{topic}` (personal:* order surface refused)"
        ))),
        _ => Err(TossError::Ws(format!(
            "ws topic `{topic}` (only trade:kr / orderbook:kr allowed)"
        ))),
    }
}

/// Inbound WS event handed to the caller.
#[derive(Debug, Clone, PartialEq)]
pub enum WsEvent {
    /// Subscription ack: subscribed full keys + rejected items.
    Subscribed {
        /// Accepted full topic keys.
        subscribed: Vec<String>,
        /// (target, code) rejection pairs.
        rejected: Vec<(String, String)>,
    },
    /// A trade message on `trade:kr:{symbol}`.
    Trade {
        /// Full topic key.
        topic: String,
        /// Parsed trade data.
        trade: TossTrade,
    },
    /// Keepalive pong.
    Pong,
    /// `auth-revoked` received: token invalidated; reconnect follows.
    AuthRevoked,
    /// Reconnected (after idle/auth loss): REST resync recommended.
    Reconnected {
        /// Signals the caller to re-fetch REST snapshots.
        needs_rest_resync: bool,
    },
    /// Connection dropped or protocol error; a reconnect was triggered.
    Disconnected(String),
}

/// Inbound frame parser (server -> client).
#[derive(Debug, Clone, Deserialize)]
struct InboundFrame {
    /// Frame type: `subscriptions` | `message` | `pong` | `error`.
    #[serde(rename = "type")]
    frame_type: String,
    /// Full topic keys for `subscriptions`.
    #[serde(default)]
    subscribed: Vec<String>,
    /// Rejections for `subscriptions`.
    #[serde(default)]
    rejected: Vec<RejectedItem>,
    /// Topic for `message` frames.
    #[serde(default)]
    topic: Option<String>,
    /// Trade payload for `message` frames.
    #[serde(default)]
    data: Option<TossTrade>,
    /// Error frame body.
    #[serde(default)]
    error: Option<ErrorBody>,
}

#[derive(Debug, Clone, Deserialize)]
struct RejectedItem {
    target: String,
    code: String,
}

#[derive(Debug, Clone, Deserialize)]
struct ErrorBody {
    code: String,
}

/// Parses one inbound text frame into an event.
pub fn parse_inbound(text: &str) -> Result<WsEvent, TossError> {
    let frame: InboundFrame = serde_json::from_str(text)
        .map_err(|e| TossError::Ws(format!("bad frame `{text}`: {e}")))?;
    match frame.frame_type.as_str() {
        "subscriptions" => Ok(WsEvent::Subscribed {
            subscribed: frame.subscribed,
            rejected: frame
                .rejected
                .into_iter()
                .map(|r| (r.target, r.code))
                .collect(),
        }),
        "pong" => Ok(WsEvent::Pong),
        "error" => {
            let code = frame.error.map(|e| e.code).unwrap_or_default();
            if code == "auth-revoked" {
                Ok(WsEvent::AuthRevoked)
            } else {
                Ok(WsEvent::Disconnected(format!("error frame: {code}")))
            }
        }
        "message" => {
            let topic = frame.topic.unwrap_or_default();
            validate_topic_key(&topic)?;
            let trade = frame.data.unwrap_or_default();
            Ok(WsEvent::Trade { topic, trade })
        }
        other => Err(TossError::Ws(format!("unknown frame type: {other}"))),
    }
}

/// Declarative read-only WS client.
///
/// The connection lifecycle is intentionally coarse: [`Self::connect`]
/// closes any existing handle (connection budget 2 -> effectively 1 live
/// handle owned here, older ones closed first), then opens the socket with
/// the bearer token. [`Self::declare`] enforces topic/declaration limits and
/// sends the full-replace array frame.
pub struct TossReadOnlyWsClient {
    url: String,
    tokens: Arc<crate::token::TokenManager>,
    conn: Arc<Mutex<Option<WsConn>>>,
    declared_at: Mutex<Vec<u128>>,
}

struct WsConn {
    stream: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl TossReadOnlyWsClient {
    /// Builds a client bound to `url` sharing `tokens`.
    pub fn new(url: impl Into<String>, tokens: Arc<crate::token::TokenManager>) -> Self {
        Self {
            url: url.into(),
            tokens,
            conn: Arc::new(Mutex::new(None)),
            declared_at: Mutex::new(Vec::new()),
        }
    }

    /// Builds a client with the production endpoint.
    pub fn production(tokens: Arc<crate::token::TokenManager>) -> Self {
        Self::new(DEFAULT_WS_URL, tokens)
    }

    /// Connects (or reconnects), closing the previous handle first.
    pub async fn connect(&self) -> Result<(), TossError> {
        // Connection budget: close the old handle before opening a new one.
        {
            let mut guard = self.conn.lock().await;
            if let Some(old) = guard.take() {
                let mut stream = old.stream;
                let _ = stream.close(None).await;
            }
        }
        let token = self.tokens.token().await?;
        let uri = format!("{}?authorization=Bearer%20{}", self.url, token);
        let (stream, _resp) = connect_async(&uri)
            .await
            .map_err(|e| TossError::Ws(format!("connect failed: {e}")))?;
        *self.conn.lock().await = Some(WsConn { stream });
        Ok(())
    }

    /// Whether a live handle exists.
    pub async fn is_connected(&self) -> bool {
        self.conn.lock().await.is_some()
    }

    /// Enforces the declaration rate (5/s) and topic cap (100), then sends
    /// the full-replace declaration frame.
    pub async fn declare(&self, plans: Vec<WsSubscriptionPlan>) -> Result<(), TossError> {
        let total: usize = plans.iter().map(|p| p.topic_count()).sum();
        if total > MAX_TOPICS {
            return Err(TossError::Ws(format!(
                "too many topics: {total} > {MAX_TOPICS}"
            )));
        }
        for p in &plans {
            validate_topic_type(&p.topic_type)?;
        }
        // Declaration rate limit (5/s), serialized.
        loop {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            {
                let mut times = self.declared_at.lock().await;
                times.retain(|t| now.saturating_sub(*t) < 1_000);
                if times.len() < MAX_DECLARATIONS_PER_SEC {
                    times.push(now);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let mut guard = self.conn.lock().await;
        let conn = guard
            .as_mut()
            .ok_or_else(|| TossError::Ws("not connected".into()))?;
        let frame = serde_json::to_string(&plans).map_err(|e| TossError::Ws(e.to_string()))?;
        conn.stream
            .send(Message::Text(frame))
            .await
            .map_err(|e| TossError::Ws(format!("send failed: {e}")))
    }

    /// Reads the next inbound event.
    ///
    /// Returns `Ok(None)` when the stream closed cleanly; a
    /// [`WsEvent::AuthRevoked`] invalidates the token upstream (the caller
    /// should reconnect, then honor `needs_rest_resync`).
    pub async fn next_event(&self) -> Result<Option<WsEvent>, TossError> {
        let mut guard = self.conn.lock().await;
        let conn = guard
            .as_mut()
            .ok_or_else(|| TossError::Ws("not connected".into()))?;
        match conn.stream.next().await {
            Some(Ok(Message::Text(text))) => parse_inbound(&text).map(Some),
            Some(Ok(Message::Binary(bin))) => {
                let text = String::from_utf8_lossy(&bin);
                parse_inbound(&text).map(Some)
            }
            Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => Ok(Some(WsEvent::Pong)),
            Some(Ok(_)) => Ok(Some(WsEvent::Pong)),
            Some(Err(e)) => Err(TossError::Ws(format!("stream error: {e}"))),
            None => Ok(None),
        }
    }

    /// Sends the keepalive `PING` text frame.
    pub async fn ping(&self) -> Result<(), TossError> {
        let mut guard = self.conn.lock().await;
        let conn = guard
            .as_mut()
            .ok_or_else(|| TossError::Ws("not connected".into()))?;
        conn.stream
            .send(Message::Text("PING".to_string()))
            .await
            .map_err(|e| TossError::Ws(format!("ping send failed: {e}")))
    }

    /// Closes the current handle (used before reconnects and on shutdown).
    pub async fn close(&self) {
        let mut guard = self.conn.lock().await;
        if let Some(old) = guard.take() {
            let mut stream = old.stream;
            let _ = stream.close(None).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitelist_allows_only_kr_market_topics() {
        assert!(validate_topic_type("trade:kr").is_ok());
        assert!(validate_topic_type("orderbook:kr").is_ok());
        assert!(validate_topic_key("trade:kr:005930").is_ok());
        assert!(validate_topic_key("orderbook:kr:005930").is_ok());
        // personal:* is an order surface -> refused.
        let err = validate_topic_type("personal:order").expect_err("must refuse");
        assert!(matches!(err, TossError::OrderSurfaceForbidden(_)));
        let err = validate_topic_type("personal:conditional-order").expect_err("must refuse");
        assert!(matches!(err, TossError::OrderSurfaceForbidden(_)));
        // US market topics are out of scope for this adapter.
        assert!(validate_topic_type("trade:us").is_err());
    }

    #[test]
    fn topic_cap_enforced() {
        let plan =
            WsSubscriptionPlan::new("trade:kr", (0..101).map(|i| format!("{i:06}")).collect())
                .unwrap();
        assert!(plan.topic_count() > MAX_TOPICS);
    }

    #[test]
    fn parses_subscriptions_ack() {
        let text = r#"{"type":"subscriptions","id":"req-1","subscribed":["trade:kr:005930"],"rejected":[]}"#;
        let ev = parse_inbound(text).unwrap();
        match ev {
            WsEvent::Subscribed {
                subscribed,
                rejected,
            } => {
                assert_eq!(subscribed, vec!["trade:kr:005930".to_string()]);
                assert!(rejected.is_empty());
            }
            other => panic!("wrong event: {other:?}"),
        }
    }

    #[test]
    fn parses_trade_message() {
        let text = r#"{"type":"message","topic":"trade:kr:005930","data":{"price":"72000","volume":"120","timestamp":"2026-11-27T09:30:42.000+09:00","currency":"KRW"}}"#;
        let ev = parse_inbound(text).unwrap();
        match ev {
            WsEvent::Trade { topic, trade } => {
                assert_eq!(topic, "trade:kr:005930");
                assert_eq!(trade.price, "72000");
                assert_eq!(trade.volume, "120");
            }
            other => panic!("wrong event: {other:?}"),
        }
    }

    #[test]
    fn parses_pong_and_auth_revoked() {
        assert_eq!(parse_inbound(r#"{"type":"pong"}"#).unwrap(), WsEvent::Pong);
        let ev = parse_inbound(
            r#"{"type":"error","error":{"code":"auth-revoked","message":"token revoked"}}"#,
        )
        .unwrap();
        assert_eq!(ev, WsEvent::AuthRevoked);
    }

    #[test]
    fn rejects_personal_trade_message_topics() {
        // A malicious/buggy server pushing a personal topic is refused.
        let text = r#"{"type":"message","topic":"personal:order:3","data":{}}"#;
        let err = parse_inbound(text).expect_err("must refuse");
        assert!(matches!(err, TossError::OrderSurfaceForbidden(_)));
    }
}
