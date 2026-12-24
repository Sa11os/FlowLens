use crate::network::{self, Connection, Interface};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    net::SocketAddr,
    time::Duration,
};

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

#[derive(Serialize, Clone)]
pub struct Link {
    pub id: String,
    pub name: String,
    pub physical: bool,
    pub rate: Bytes,
    pub session: Bytes,
    #[serde(skip)]
    pub delta: Bytes,
    #[serde(skip)]
    pub reset: bool,
}

#[derive(Default)]
pub struct Meter {
    previous: HashMap<String, Bytes>,
    totals: HashMap<String, Bytes>,
}

impl Meter {
    pub fn reset_baseline(&mut self) {
        self.previous.clear();
    }
    // Difference each counter before aggregation. Hot-plugged adapters start
    // from a baseline; a reset in either direction contributes zero on that side.
    pub fn sample(&mut self, rows: Vec<Interface>, elapsed: Duration) -> (Bytes, Vec<Link>) {
        let mut previous = HashMap::new();
        let mut sum = Bytes::default();
        let physical = rows.iter().any(|i| i.physical);
        let mut links = Vec::with_capacity(rows.len());
        for row in rows {
            let current = Bytes {
                rx: row.rx,
                tx: row.tx,
            };
            let old = self.previous.get(&row.id).copied().unwrap_or(current);
            let delta = Bytes {
                rx: current.rx.saturating_sub(old.rx),
                tx: current.tx.saturating_sub(old.tx),
            };
            previous.insert(row.id.clone(), current);
            if row.physical || !physical {
                sum.add(delta);
            }
            let session = self.totals.entry(row.id.clone()).or_default();
            session.add(delta);
            links.push(Link {
                id: row.id,
                name: row.name,
                physical: row.physical,
                rate: delta.rate(elapsed),
                session: *session,
                delta,
                reset: current.rx < old.rx || current.tx < old.tx,
            });
        }
        self.previous = previous;
        (sum, links)
    }
}

pub fn external_socket(row: &Connection) -> bool {
    row.remote
        .parse::<SocketAddr>()
        .is_ok_and(|addr| !addr.ip().to_canonical().is_loopback())
}

#[derive(Serialize, Default)]
pub struct Application {
    pub name: String,
    pub count: usize,
    pub rate: Bytes,
    pub session: Bytes,
    #[serde(skip)]
    pub delta: Bytes,
}

#[derive(Default)]
pub struct Applications {
    totals: HashMap<String, Bytes>,
}

impl Applications {
    pub fn totals(&self) -> &HashMap<String, Bytes> {
        &self.totals
    }
    pub fn sample(
        &mut self,
        connections: &[Connection],
        counts: Vec<(u32, u64, u64)>,
        elapsed: Duration,
    ) -> Vec<Application> {
        let mut by_pid = BTreeMap::<u32, (usize, Bytes)>::new();
        for c in connections {
            by_pid.entry(c.pid).or_default().0 += 1;
        }
        for (pid, rx, tx) in counts {
            by_pid.entry(pid).or_default().1.add(Bytes { rx, tx });
        }
        let mut by_name = BTreeMap::<String, Application>::new();
        for (pid, (count, delta)) in by_pid {
            let (mut name, _) = network::process(pid);
            if name.starts_with("PID ") {
                name = "未知应用".into();
            }
            let app = by_name
                .entry(name.to_lowercase())
                .or_insert_with(|| Application {
                    name,
                    ..Default::default()
                });
            app.count += count;
            app.delta.add(delta);
        }
        for (key, app) in &mut by_name {
            let session = self.totals.entry(key.clone()).or_default();
            session.add(app.delta);
            app.session = *session;
            app.rate = app.delta.rate(elapsed);
        }
        by_name.into_values().collect()
    }
}

#[derive(Serialize, serde::Deserialize, Clone, Debug)]
pub struct Alert {
    pub at: i64,
    pub title: String,
    pub detail: String,
    pub warn: bool,
}

#[derive(Default)]
pub struct Watch {
    baseline: bool,
    seen: HashSet<String>,
    pub alerts: VecDeque<Alert>,
    pending: Vec<Alert>,
    pub limit: u32,
    streak: f64,
    cooldown: f64,
}

impl Watch {
    pub fn seed(&mut self, names: Vec<String>) {
        self.seen
            .extend(names.into_iter().map(|n| n.to_lowercase()));
        self.baseline = !self.seen.is_empty();
    }
    pub fn drain(&mut self) -> Vec<Alert> {
        std::mem::take(&mut self.pending)
    }
    pub fn note(&mut self, at: i64, title: &str, detail: String, warn: bool) {
        self.alerts.push_front(Alert {
            at,
            title: title.into(),
            detail,
            warn,
        });
        self.alerts.truncate(100);
        self.pending.push(self.alerts[0].clone());
    }

    pub fn observe(&mut self, at: i64, apps: &[Application]) {
        for a in apps {
            if a.name.starts_with("PID ") || a.name == "未知应用" {
                continue;
            }
            let fresh = self.seen.insert(a.name.to_lowercase());
            if self.baseline && fresh {
                self.note(at, "新应用联网", a.name.clone(), false);
            }
        }
        self.baseline = true;
    }

    pub fn set_limit(&mut self, limit: u32) {
        self.limit = limit;
        self.streak = 0.;
        self.cooldown = 0.;
    }

    pub fn upload(&mut self, at: i64, rate: u64, elapsed: Duration) {
        let s = elapsed.as_secs_f64();
        self.cooldown = (self.cooldown - s).max(0.);
        if self.limit == 0 || rate < self.limit as u64 * 1024 * 1024 || s > 3. || self.cooldown > 0.
        {
            self.streak = 0.;
            return;
        }
        self.streak += s;
        if self.streak >= 10. {
            self.note(
                at,
                "持续高上传",
                format!("上传速度连续 10 秒达到 {} MiB/s", self.limit),
                true,
            );
            self.streak = 0.;
            self.cooldown = 300.;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn nic(id: &str, physical: bool, rx: u64, tx: u64) -> Interface {
        Interface {
            id: id.into(),
            name: id.into(),
            physical,
            rx,
            tx,
        }
    }
    #[test]
    fn ignores_virtual_duplicate_and_measures_actual_elapsed() {
        let mut meter = Meter::default();
        let d = Duration::from_millis(1500);
        assert_eq!(
            meter
                .sample(
                    vec![nic("eth", true, 100, 90), nic("tun", false, 30, 40)],
                    d
                )
                .0,
            Bytes::default()
        );
        let (sum, links) = meter.sample(
            vec![nic("eth", true, 250, 120), nic("tun", false, 180, 70)],
            d,
        );
        assert_eq!(sum, Bytes { rx: 150, tx: 30 });
        assert_eq!(links[0].rate, Bytes { rx: 100, tx: 20 });
        assert_eq!(links[1].session, sum);
    }
    #[test]
    fn reset_disconnect_and_fallback() {
        let mut meter = Meter::default();
        let d = Duration::from_secs(1);
        meter.sample(
            vec![nic("a", true, 100, 200), nic("v", false, 1000, 1000)],
            d,
        );
        assert_eq!(
            meter
                .sample(vec![nic("a", true, 3, 220), nic("b", true, 8888, 99)], d)
                .0,
            Bytes { rx: 0, tx: 20 }
        );
        meter.sample(vec![nic("v", false, 2000, 2000)], d);
        assert_eq!(
            meter.sample(vec![nic("v", false, 2020, 2080)], d).0,
            Bytes { rx: 20, tx: 80 }
        );
        assert_eq!(
            meter
                .sample(vec![nic("a", true, 1_000_000, 1_000_000)], d)
                .0,
            Bytes::default()
        );
    }
    #[test]
    fn only_new_apps_after_first_snapshot() {
        let mut watch = Watch::default();
        for name in ["a.exe", "A.exe", "b.exe", "b.exe", "PID 123"] {
            watch.observe(
                1,
                &[Application {
                    name: name.into(),
                    ..Default::default()
                }],
            );
        }
        assert_eq!(watch.alerts.len(), 1);
        assert_eq!(watch.alerts[0].detail, "b.exe");
    }
    #[test]
    fn upload_requires_continuous_samples_and_respects_cooldown() {
        let mut watch = Watch::default();
        watch.set_limit(1);
        let tick = Duration::from_secs(1);
        for _ in 0..9 {
            watch.upload(1, 1 << 20, tick);
        }
        watch.upload(1, 0, tick);
        for _ in 0..9 {
            watch.upload(1, 1 << 20, tick);
        }
        assert!(watch.alerts.is_empty());
        for _ in 0..100 {
            watch.upload(1, 1 << 20, tick);
        }
        assert_eq!(watch.alerts.len(), 1);
        watch.set_limit(0);
        for _ in 0..12 {
            watch.upload(1, 1 << 20, tick);
        }
        assert_eq!(watch.alerts.len(), 1);
    }
    #[test]
    fn filters_loopback_including_v4_mapped() {
        for remote in ["127.0.0.3:80", "[::1]:80", "[::ffff:127.0.0.1]:443"] {
            assert!(!external_socket(&Connection {
                pid: 4,
                remote: remote.into(),
                local: String::new()
            }));
        }
        assert!(external_socket(&Connection {
            pid: 4,
            remote: "192.168.0.7:445".into(),
            local: String::new()
        }));
    }
}
