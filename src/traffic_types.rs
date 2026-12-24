//! Platform-neutral aggregate payloads shared by collector and history.
use serde::Serialize;
use std::time::Duration;

#[derive(Debug, Default, Clone, Copy, Serialize, serde::Deserialize, PartialEq)]
pub struct Bytes {
    pub rx: u64,
    pub tx: u64,
}

impl Bytes {
    pub fn since(self, earlier: Self) -> Self {
        Self {
            rx: self.rx.saturating_sub(earlier.rx),
            tx: self.tx.saturating_sub(earlier.tx),
        }
    }
    pub fn add(&mut self, other: Self) {
        self.rx = self.rx.saturating_add(other.rx);
        self.tx = self.tx.saturating_add(other.tx);
    }

    pub fn rate(self, elapsed: Duration) -> Self {
        let seconds = elapsed.as_secs_f64();
        if seconds <= 0.0 {
            return Self::default();
        }
        Self {
            rx: (self.rx as f64 / seconds).round() as u64,
            tx: (self.tx as f64 / seconds).round() as u64,
        }
    }
}

#[derive(Serialize, serde::Deserialize, Clone, Debug)]
pub struct Alert {
    pub at: i64,
    pub title: String,
    pub detail: String,
    pub warn: bool,
}
