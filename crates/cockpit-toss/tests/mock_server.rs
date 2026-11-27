//! Shared local mock servers for the e2e tests.
//!
//! * [`spawn_mock_http`] — a minimal HTTP/1.1 server on a `TcpListener`
//!   implementing `POST /oauth2/token` and the read-only GET endpoints with
//!   401/429 behaviors and request accounting.
//! * [`spawn_mock_ws`] — a minimal WebSocket echo server implementing the
//!   declare/ack/PING-pong/message flow of the Toss declarative protocol.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

/// Counters observed by the mock HTTP server.
#[derive(Debug, Default)]
pub struct HttpCounters {
    /// Successful `POST /oauth2/token` calls.
    pub token_calls: AtomicU32,
    /// Calls that returned 401 with `token-revoked`.
    pub revoked_calls: AtomicU32,
    /// Calls that returned 429.
    pub throttled_calls: AtomicU32,
    /// Total authenticated GET requests received.
    pub get_calls: AtomicU32,
    /// `Retry-After` seconds to answer 429s with.
    pub retry_after: AtomicU64,
    /// Fail the first N GET calls with 401 token-revoked.
    pub fail_first_gets_with_revoked: AtomicU32,
}

/// A running mock HTTP server.
pub struct MockHttp {
    /// Bound address (`http://127.0.0.1:{port}`).
    pub base_url: String,
    /// Shared counters.
    pub counters: Arc<HttpCounters>,
}

/// Spawns the mock HTTP server on an ephemeral port.
pub fn spawn_mock_http() -> MockHttp {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr: SocketAddr = listener.local_addr().expect("addr");
    let counters = Arc::new(HttpCounters::default());
    let counters_bg = counters.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let counters = counters_bg.clone();
            std::thread::spawn(move || {
                handle_http_conn(stream, counters);
            });
        }
    });
    MockHttp {
        base_url: format!("http://{addr}"),
        counters,
    }
}

/// Reads one HTTP request and writes a canned response; loops per connection.
fn handle_http_conn(stream: std::net::TcpStream, counters: Arc<HttpCounters>) {
    let mut reader = BufReader::new(stream);
    loop {
        // Request line.
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let path_q = parts.next().unwrap_or("").to_string();
        let path = path_q.split('?').next().unwrap_or("").to_string();

        // Headers.
        let mut content_length = 0usize;
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).unwrap_or(0) == 0 {
                return;
            }
            let h = h.trim_end();
            if h.is_empty() {
                break;
            }
            let lower = h.to_ascii_lowercase();
            if let Some(v) = lower.strip_prefix("content-length:") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
        // Body.
        let mut body = vec![0u8; content_length];
        if content_length > 0 {
            reader.read_exact(&mut body).ok();
        }

        if method == "POST" && path == "/oauth2/token" {
            counters.token_calls.fetch_add(1, Ordering::SeqCst);
            let n = counters.token_calls.load(Ordering::SeqCst);
            let body = format!(
                "{{\"access_token\":\"mock-token-{n}\",\"token_type\":\"Bearer\",\"expires_in\":86400}}"
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                body.len(),
                body
            );
            write_all(&mut reader, &resp);
            continue;
        }

        // Authenticated GETs.
        let path_lower = path.to_ascii_lowercase();
        let is_order_path = [
            "orders",
            "modify",
            "cancel",
            "buying-power",
            "sellable-quantity",
            "commissions",
            "transactions",
            "conditional-order",
        ]
        .iter()
        .any(|seg| path_lower.split('/').any(|s| s == *seg));

        if is_order_path {
            let body =
                "{\"error\":{\"requestId\":\"r1\",\"code\":\"forbidden-path\",\"message\":\"no\"}}";
            let resp = format!(
                "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                body.len(),
                body
            );
            write_all(&mut reader, &resp);
            continue;
        }

        // First N GETs (per config) fail with 401 token-revoked.
        if counters.fail_first_gets_with_revoked.load(Ordering::SeqCst) > 0 {
            let n = counters
                .fail_first_gets_with_revoked
                .fetch_sub(1, Ordering::SeqCst);
            if n > 0 {
                counters.revoked_calls.fetch_add(1, Ordering::SeqCst);
                let body = "{\"error\":{\"requestId\":\"r2\",\"code\":\"token-revoked\",\"message\":\"revoked\"}}";
                let resp = format!(
                    "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                    body.len(),
                    body
                );
                write_all(&mut reader, &resp);
                continue;
            }
        }

        // Every 3rd GET answers 429 with Retry-After.
        let gets = counters.get_calls.fetch_add(1, Ordering::SeqCst);
        if gets % 3 == 2 {
            counters.throttled_calls.fetch_add(1, Ordering::SeqCst);
            let retry_after = counters.retry_after.load(Ordering::SeqCst).max(1);
            let body = "{\"error\":{\"requestId\":\"r3\",\"code\":\"rate-limit-exceeded\",\"message\":\"slow down\"}}";
            let resp = format!(
                "HTTP/1.1 429 Too Many Requests\r\nRetry-After: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                retry_after,
                body.len(),
                body
            );
            write_all(&mut reader, &resp);
            continue;
        }

        let body = rest_body_for(&path, &path_q);
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
            body.len(),
            body
        );
        write_all(&mut reader, &resp);
    }
}

/// Writes a full response; takes the stream out of the reader.
fn write_all(reader: &mut BufReader<std::net::TcpStream>, resp: &str) {
    let stream = reader.get_mut();
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

/// Canned `{"result": ...}` bodies per endpoint.
fn rest_body_for(path: &str, _query: &str) -> String {
    match path {
        "/api/v1/prices" => {
            r#"{"result":[{"symbol":"005930","timestamp":"2026-11-27T09:30:00+09:00","lastPrice":"72000","currency":"KRW"}]}"#.into()
        }
        "/api/v1/market-data/quotes" => {
            r#"{"result":[{"symbol":"005930","timestamp":"2026-11-27T09:30:00+09:00","lastPrice":"72500","currency":"KRW"},{"symbol":"000660","timestamp":"2026-11-27T09:30:00+09:00","lastPrice":"179500","currency":"KRW"},{"symbol":"105560","timestamp":"2026-11-27T09:30:00+09:00","lastPrice":"75800","currency":"KRW"}]}"#.into()
        }
        "/api/v1/orderbook" => {
            r#"{"result":{"timestamp":"2026-11-27T09:30:00+09:00","currency":"KRW","asks":[{"price":"72100","volume":"100"}],"bids":[{"price":"72000","volume":"250"}]}}"#.into()
        }
        "/api/v1/trades" => {
            r#"{"result":[{"price":"72000","volume":"120","timestamp":"2026-11-27T09:30:42.000+09:00","currency":"KRW"}]}"#.into()
        }
        "/api/v1/candles" => {
            r#"{"result":{"candles":[{"timestamp":"2026-11-27T09:30:00+09:00","openPrice":"71000","highPrice":"72500","lowPrice":"70900","closePrice":"72000","volume":"100000","currency":"KRW"}],"nextBefore":null}}"#.into()
        }
        "/api/v1/price-limits" => {
            r#"{"result":{"timestamp":null,"upperLimitPrice":"93600","lowerLimitPrice":"50400","currency":"KRW"}}"#.into()
        }
        "/api/v1/stocks" => {
            r#"{"result":[{"symbol":"005930","name":"삼성전자","englishName":"Samsung Electronics","isinCode":"KR7005930003","market":"KRX","securityType":"EQ","isCommonShare":true,"status":"ACTIVE","currency":"KRW","listDate":null,"delistDate":null,"sharesOutstanding":"5969782550","leverageFactor":null}]}"#.into()
        }
        "/api/v1/rankings/investor-trading" => {
            r#"{"result":{"foreigner":{"rankedAt":null,"netBuyRankings":[{"rank":1,"symbol":"005930","currency":"KRW","netBuyAmount":"386487682000"}],"netSellRankings":[]},"institution":{"rankedAt":null,"netBuyRankings":[],"netSellRankings":[]},"individual":{"rankedAt":null,"netBuyRankings":[],"netSellRankings":[]}}}"#.into()
        }
        p if p.starts_with("/api/v1/stocks/") && p.ends_with("/warnings") => {
            r#"{"result":[{"warningType":"INVESTMENT_CAUTION","exchange":"KRX","startDate":"2026-11-01","endDate":null}]}"#.into()
        }
        p if p.ends_with("/investor-trading") => {
            r#"{"result":{"nextUntil":null,"records":[{"date":"2026-11-27","updatedAt":null,"individual":{"buyVolume":"1","sellVolume":"2","netBuyVolume":"-1"},"foreigner":{"buyVolume":"500","sellVolume":"100","netBuyVolume":"400"},"institution":{"buyVolume":"300","sellVolume":"50","netBuyVolume":"250"}}]}}"#.into()
        }
        p if p.ends_with("/program-trades") => {
            r#"{"result":{"nextUntil":null,"records":[{"date":"2026-11-27","arbitrage":{"buyVolume":"200","sellVolume":"50","netBuyVolume":"150"},"nonArbitrage":{"buyVolume":"10","sellVolume":"20","netBuyVolume":"-10"}}]}}"#.into()
        }
        p if p.ends_with("/short-selling") => {
            r#"{"result":{"nextUntil":null,"records":[{"date":"2026-11-27","updatedAt":null,"shortSellingVolume":"1000","shortSellingAmount":"72000000","shortSellingVolumeRate":"0.85","shortSellingAmountRate":"0.85"}]}}"#.into()
        }
        "/api/v1/rankings" => {
            r#"{"result":{"rankedAt":"2026-11-27T09:30:00+09:00","rankings":[{"rank":1,"symbol":"005930","price":{"lastPrice":"72000","changeRate":"2.5"},"tradingVolume":"12000000","tradingAmount":"864000000000"}]}}"#.into()
        }
        "/api/v1/market-calendar/KR" => {
            r#"{"result":{"today":{"date":"2026-11-27"},"previousBusinessDay":{"date":"2026-11-26"},"nextBusinessDay":{"date":"2026-11-30"}}}"#.into()
        }
        "/api/v1/exchange-rate" => {
            r#"{"result":{"baseCurrency":"USD","quoteCurrency":"KRW","rate":"1420.50","midRate":"1420.00","basisPoint":"50","rateChangeType":"UP","validFrom":"2026-11-27T00:00:00+09:00","validUntil":null}}"#.into()
        }
        "/api/v1/sectors" => {
            r#"{"result":{"sectors":[{"sectorId":"SEC-1","name":"반도체","depth":1,"parentSectorId":null}]}}"#.into()
        }
        "/api/v1/sectors/rankings" => {
            r#"{"result":{"rankings":[{"rank":1,"sectorId":"SEC-1","name":"반도체","changeRate":"3.2","tradingAmount":"1000000000","marketCapitalization":null,"currency":"KRW"}]}}"#.into()
        }
        "/api/v1/market-indicators/prices" => {
            r#"{"result":[{"symbol":"KOSPI","timestamp":"2026-11-27T09:30:00+09:00","lastPrice":"2812.45"}]}"#.into()
        }
        "/api/v1/accounts" => {
            r#"{"result":[{"accountNo":"12345678-01","accountSeq":1,"accountType":"WTS"}]}"#.into()
        }
        "/api/v1/holdings" => {
            r#"{"result":{"totalPurchaseAmount":"10000000","marketValue":"12000000","profitLoss":"2000000","dailyProfitLoss":"100000","items":[{"symbol":"005930","name":"삼성전자","marketCountry":"KR","currency":"KRW","quantity":"100","lastPrice":"72000","averagePurchasePrice":"70000","marketValue":{"krw":"7200000","usd":null},"profitLoss":{"krw":"200000","usd":null},"dailyProfitLoss":{"krw":"50000","usd":null},"cost":{"krw":"7000000","usd":null}}]}}"#.into()
        }
        _ => r#"{"result":null}"#.into(),
    }
}

// ---------------------------------------------------------------------------
// Mock WebSocket
// ---------------------------------------------------------------------------

/// A running mock WS server.
pub struct MockWs {
    /// Bound address (`ws://127.0.0.1:{port}/ws/v1`).
    pub url: String,
}

/// Spawns the mock WS server (single-connection toy handshake).
pub fn spawn_mock_ws() -> MockWs {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ws");
    let addr = listener.local_addr().expect("addr");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            std::thread::spawn(move || {
                if let Err(e) = handle_ws_conn(stream) {
                    eprintln!("mock ws error: {e:?}");
                }
            });
        }
    });
    MockWs {
        url: format!("ws://{addr}/ws/v1"),
    }
}

/// Does the RFC6455 handshake, then loops: declare -> ack, PING -> pong,
/// and pushes one synthetic trade message after the first ack.
fn handle_ws_conn(stream: std::net::TcpStream) -> std::io::Result<()> {
    // --- Handshake ---
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut key = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("sec-websocket-key:") {
            key = line
                .split_once(':')
                .map(|x| x.1)
                .unwrap_or("")
                .trim()
                .to_string();
        }
        if line.trim().is_empty() {
            break;
        }
    }
    let accept = ws_accept_key(&key);
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    let mut stream = stream;
    stream.write_all(resp.as_bytes())?;

    let mut first_trade_sent = false;
    loop {
        let (opcode, payload) = read_ws_frame(&mut reader)?;
        match opcode {
            0x8 => return Ok(()), // close
            0x9 => {
                // Ping -> Pong with same payload.
                write_ws_frame(&mut stream, 0xA, &payload)?;
            }
            0x1 => {
                let text = String::from_utf8_lossy(&payload).to_string();
                if text == "PING" {
                    write_ws_frame(&mut stream, 0x1, br#"{"type":"pong"}"#)?;
                    continue;
                }
                // Declaration array?
                if text.trim_start().starts_with('[') {
                    let (subscribed, rejected) = parse_declare(&text);
                    let ack = serde_json::json!({
                        "type": "subscriptions",
                        "subscribed": subscribed,
                        "rejected": rejected,
                    });
                    write_ws_frame(&mut stream, 0x1, ack.to_string().as_bytes())?;
                    if !first_trade_sent && !subscribed.is_empty() {
                        first_trade_sent = true;
                        let trade = serde_json::json!({
                            "type": "message",
                            "topic": subscribed[0],
                            "data": {
                                "price": "72000",
                                "volume": "120",
                                "timestamp": "2026-11-27T09:30:42.000+09:00",
                                "currency": "KRW"
                            }
                        });
                        write_ws_frame(&mut stream, 0x1, trade.to_string().as_bytes())?;
                    }
                }
            }
            _ => {}
        }
    }
}

/// Parses a declare array: accepts KR trade/orderbook topics, rejects others.
fn parse_declare(text: &str) -> (Vec<String>, Vec<serde_json::Value>) {
    let mut subscribed = Vec::new();
    let mut rejected = Vec::new();
    if let Ok(items) = serde_json::from_str::<Vec<serde_json::Value>>(text) {
        for item in items {
            let ty = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let codes: Vec<String> = item
                .get("codes")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|c| c.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            for code in codes {
                let full = format!("{ty}:{code}");
                if ty == "trade:kr" || ty == "orderbook:kr" {
                    subscribed.push(full);
                } else {
                    rejected.push(serde_json::json!({
                        "target": full,
                        "code": "invalid-type",
                        "message": "read-only channel"
                    }));
                }
            }
        }
    }
    (subscribed, rejected)
}

/// RFC6455 `Sec-WebSocket-Accept` (GUID + SHA1 + base64, done inline).
fn ws_accept_key(key: &str) -> String {
    // No external sha1/base64 crates: implement a tiny SHA-1 + base64 here.
    const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    let mut msg = key.as_bytes().to_vec();
    msg.extend_from_slice(GUID.as_bytes());
    let digest = sha1(&msg);
    base64(&digest)
}

/// Minimal SHA-1 implementation (RFC 3174).
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let ml = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&ml.to_be_bytes());

    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for (i, item) in w.iter_mut().enumerate().take(16) {
            *item = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Minimal standard base64.
fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | (b[2] as u32);
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Reads one full (masked or unmasked) WS frame from the server side.
fn read_ws_frame(reader: &mut BufReader<std::net::TcpStream>) -> std::io::Result<(u8, Vec<u8>)> {
    let mut hdr = [0u8; 2];
    reader.read_exact(&mut hdr)?;
    let opcode = hdr[0] & 0x0F;
    let masked = hdr[1] & 0x80 != 0;
    let mut len = (hdr[1] & 0x7F) as usize;
    if len == 126 {
        let mut ext = [0u8; 2];
        reader.read_exact(&mut ext)?;
        len = u16::from_be_bytes(ext) as usize;
    } else if len == 127 {
        let mut ext = [0u8; 8];
        reader.read_exact(&mut ext)?;
        len = u64::from_be_bytes(ext) as usize;
    }
    let mut mask = [0u8; 4];
    if masked {
        reader.read_exact(&mut mask)?;
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    if masked {
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[i % 4];
        }
    }
    Ok((opcode, payload))
}

/// Writes an unmasked WS frame (client frames must be masked; server frames
/// are not).
fn write_ws_frame(
    stream: &mut std::net::TcpStream,
    opcode: u8,
    payload: &[u8],
) -> std::io::Result<()> {
    let mut frame = Vec::with_capacity(payload.len() + 10);
    frame.push(0x80 | opcode); // FIN + opcode
    let len = payload.len();
    if len < 126 {
        frame.push(len as u8);
    } else if len <= u16::MAX as usize {
        frame.push(126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    stream.write_all(&frame)
}
