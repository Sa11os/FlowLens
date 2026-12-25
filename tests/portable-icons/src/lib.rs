// Same production implementation; the Windows-only extraction is not part of
// this harness.
#![cfg(test)]
#![allow(dead_code, unused_imports)]
#[path = "../../../src/icons/pixels.rs"]
mod pixels;

#[path = "../../../src/traffic_types.rs"]
mod traffic_types;
mod traffic {
    pub use super::traffic_types::{Alert, Bytes};
}
mod archive {
    use anyhow::Result;
    use rusqlite::Connection;
    use std::{path::Path, time::Duration};

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct ArchiveConfig {
        pub enabled: bool,
    }

    pub fn has_any_shard_in_range(_: &ArchiveConfig, _: &Path, _: i64, _: i64) -> bool {
        false
    }

    pub fn months_in_range(_: i64, _: i64) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    pub fn month_bounds(_: &str) -> Result<(i64, i64)> {
        Ok((0, 0))
    }

    pub fn open_shard_readonly(
        _: &ArchiveConfig,
        _: &Path,
        _: &str,
        _: Duration,
    ) -> Result<Option<Connection>> {
        Ok(None)
    }
}
#[path = "../../../src/history.rs"]
mod history;
