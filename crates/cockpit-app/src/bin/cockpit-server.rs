//! `cockpit-server` binary: binds `COCKPIT_BIND_ADDR` (default
//! `127.0.0.1:8787`), boots the service with the file DB
//! (`data/cockpit.db`) and serves the 13-endpoint contract + 4Hz WS ticks.

use cockpit_app::service::resolve_root;
use cockpit_app::{server, service::CockpitService};
use std::net::SocketAddr;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let root = resolve_root();
    let service = CockpitService::boot_with_file_db(root).expect("cockpit service boot");
    let (tick_tx, _) = tokio::sync::broadcast::channel(256);
    let state = server::AppState {
        service,
        tick_tx,
        tick_seq: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
    };
    let addr: SocketAddr = std::env::var("COCKPIT_BIND_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:8787".to_string())
        .parse()
        .expect("COCKPIT_BIND_ADDR parses");
    cockpit_app::background::spawn_collector_loop(state.clone());
    cockpit_app::background::spawn_toss_loop(state.clone());
    cockpit_app::background::spawn_openbot_loop(state.clone());
    cockpit_app::background::spawn_hourly_situation_loop(state.clone());
    server::serve(state, addr).await.expect("server run failed");
}
