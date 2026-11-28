//! Radial intelligence trading cockpit app: integration runtime + server.
//!
//! Wires `cockpit-core` (state/DB), `cockpit-collector` (40 connectors),
//! `cockpit-parsers` (payload parsing), `cockpit-engine` (Jev/recommender/
//! scoring) and `cockpit-toss` (read-only market adapter) into one axum
//! HTTP/WS process with the 13-endpoint JSON contract.
//!
//! **Zero order surface**: every `ANY /api/orders*` request is refused with
//! HTTP 403 `order_submission_disabled`; no order path exists anywhere in
//! this crate.

pub mod background;
pub mod cell_truth;
pub mod server;
pub mod service;

pub use server::{build_router, serve, AppState, TickMessage};
pub use service::{resolve_root, BootPaths, CockpitService};
