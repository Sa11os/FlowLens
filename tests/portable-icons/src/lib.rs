// Same production implementation; the Windows-only extraction is not part of
// this harness.
#![cfg(test)]
#[path = "../../../src/icons/pixels.rs"]
mod pixels;

#[path = "../../../src/traffic_types.rs"]
mod traffic_types;
mod traffic {
    pub use super::traffic_types::{Alert, Bytes};
}
#[path = "../../../src/history.rs"]
mod history;
