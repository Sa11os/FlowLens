//! Query controls, history charts shared with the overview, and traffic geography.
use super::*;
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike};
use std::{cell::Cell, collections::BTreeMap, rc::Rc};

#[path = "world.rs"]
mod world;

#[derive(Default)]
pub(super) struct Analytics {
    usage: Usage,
    map: world::MapState,
    cursor: Option<usize>,
    drag: Option<usize>,
    typing: Option<Task<()>>,
    adapter_menu: bool,
    chart: RefCell<ChartCache>,
    sort: Sort,
}

#[derive(Copy, Clone, Default, PartialEq)]
enum Column {
    Name,
    Rx,
    Tx,
    #[default]
    Total,
}

#[derive(Copy, Clone, Default)]
struct Sort {
    column: Column,
    ascending: bool,
}

fn amount(row: &Value) -> u64 {
    num(&row["rx"]).saturating_add(num(&row["tx"]))
}

impl Sort {
    fn change(&mut self, column: Column) {
        self.ascending = if self.column == column {
            !self.ascending
        } else {
            column == Column::Name
        };
        self.column = column;
    }

    // The collector paginates by total usage. Alternate sort orders apply
    // to the current page and leave the backing query and CSV scope intact.
    fn order(self, rows: &[Value], hosts: bool) -> Vec<&Value> {
        let mut list = rows.iter().collect::<Vec<_>>();
        let value = |row: &Value| match self.column {
            Column::Name => 0,
            Column::Rx => num(&row["rx"]),
            Column::Tx => num(&row["tx"]),
            Column::Total => amount(row),
        };
        list.sort_by(|a, b| {
            let compare_names = || {
                let (a, b) = (txt(&a["name"]), txt(&b["name"]));
                if hosts
                    && let (Ok(a), Ok(b)) =
                        (a.parse::<std::net::IpAddr>(), b.parse::<std::net::IpAddr>())
                {
                    a.cmp(&b)
                } else {
                    a.to_lowercase().cmp(&b.to_lowercase())
                }
            };
            if self.column == Column::Name {
                return if self.ascending {
                    compare_names()
                } else {
                    compare_names().reverse()
                };
            }
            let order = if self.ascending {
                value(a).cmp(&value(b))
            } else {
                value(b)
                    .cmp(&value(a))
                    .then_with(|| amount(b).cmp(&amount(a)))
            };
            order.then_with(compare_names)
        });
        list
    }
}

struct Usage {
    days: u32,
    custom: Value,
    zoom: Option<Value>,
    legacy: bool,
    hosts: bool,
    adapter: String,
    filter: String,
    page: usize,
    query: Value,
}

impl Default for Usage {
    fn default() -> Self {
        Self {
            days: 1,
            custom: Value::Null,
            zoom: None,
            legacy: false,
            hosts: false,
            adapter: String::new(),
            filter: String::new(),
            page: 0,
            query: Value::Null,
        }
    }
}

fn instant(ms: i64) -> Option<chrono::DateTime<Local>> {
    Local.timestamp_millis_opt(ms).single()
}

fn day_start(date: NaiveDate) -> Option<i64> {
    Some(
        Local
            .from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
            .earliest()?
            .timestamp_millis(),
    )
}

fn parse_time(input: &str) -> Option<i64> {
    let input = input.trim();
    if let Ok(day) = NaiveDate::parse_from_str(input, "%Y-%m-%d") {
        return day_start(day);
    }
    let date = NaiveDateTime::parse_from_str(&input.replace('T', " "), "%Y-%m-%d %H:%M").ok()?;
    Some(
        Local
            .from_local_datetime(&date)
            .earliest()?
            .timestamp_millis(),
    )
}

pub(super) fn period(days: u32, ms: i64) -> Value {
    let to = instant(ms)
        .filter(|_| ms > 0)
        .unwrap_or_else(Local::now)
        .date_naive();
    let from = to - chrono::Days::new(u64::from(days.max(1) - 1));
    json!({"from":from.to_string(),"to":to.to_string()})
}

pub(super) fn timed_range(start: i64, end: i64) -> Option<Value> {
    if start <= 0 || start >= end {
        return None;
    }
    let from = instant(start)?.date_naive();
    let to = instant(end - 1)?.date_naive();
    if (to - from).num_days() >= i64::from(crate::history::MAX_RETENTION_DAYS) {
        return None;
    }
    Some(json!({"from":from.to_string(),"to":to.to_string(),"start_ms":start,"end_ms":end}))
}

fn bounds_ms(query: &Value) -> Option<(i64, i64)> {
    let date = |k: &str| NaiveDate::parse_from_str(query[k].as_str()?, "%Y-%m-%d").ok();
    let start = query["start_ms"]
        .as_i64()
        .filter(|n| *n > 0)
        .or_else(|| day_start(date("from")?))?;
    let end = query["end_ms"]
        .as_i64()
        .filter(|n| *n > 0)
        .or_else(|| day_start(date("to")?.succ_opt()?))?;
    (end > start).then_some((start, end))
}

fn time_text(ms: i64) -> String {
    instant(ms)
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

fn range_text(q: &Value) -> String {
    if q["start_ms"].as_i64().is_some_and(|n| n > 0)
        && let Some((start, end)) = bounds_ms(q)
    {
        return format!("{} – {}", time_text(start), time_text(end));
    }
    let from = q["from"].as_str().unwrap_or_default();
    let to = q["to"].as_str().unwrap_or_default();
    if from == to {
        from.into()
    } else {
        format!("{from} – {to}")
    }
}

impl Usage {
    fn request(&self, now: i64) -> Value {
        let mut q = match &self.zoom {
            Some(z) => z.clone(),
            None if self.days == 0 && self.custom.is_object() => self.custom.clone(),
            None => period(self.days, now),
        };
        q["legacy"] = json!(self.legacy);
        q["kind"] = json!(if self.hosts && !self.legacy {
            "hosts"
        } else {
            "usage"
        });
        q["offset"] = json!(self.page * 100);
        q["adapter"] = json!(if self.legacy {
            ""
        } else {
            self.adapter.as_str()
        });
        q["filter"] = json!(if self.adapter.is_empty() || self.legacy {
            self.filter.trim()
        } else {
            ""
        });
        q
    }
}

struct Slot {
    label: String,
    at: i64,
    end: i64,
    rx: u64,
    tx: u64,
    covered: Option<u64>,
}

/// The pointer can update much faster than the collector. Avoid rebuilding
/// up to a full day of localized minute labels on every hover event.
#[derive(Default)]
struct ChartCache {
    query: Value,
    unit: String,
    buckets: Value,
    bins: Rc<Vec<Slot>>,
}

impl ChartCache {
    fn get(&mut self, report: &Value, query: &Value) -> Rc<Vec<Slot>> {
        let unit = txt(&report["granularity"]);
        if &self.query != query || self.unit != unit || self.buckets != report["buckets"] {
            self.query = query.clone();
            self.unit = unit.to_owned();
            self.buckets = report["buckets"].clone();
            self.bins = Rc::new(slots(report, query));
        }
        self.bins.clone()
    }
}

impl Slot {
    fn from_row(row: &Value) -> Self {
        Self {
            at: row["at"].as_i64().unwrap_or_default(),
            end: row["end"].as_i64().unwrap_or_default(),
            label: row["label"].as_str().unwrap_or_default().into(),
            rx: row["rx"].as_u64().unwrap_or_default(),
            tx: row["tx"].as_u64().unwrap_or_default(),
            covered: Some(row["covered_ms"].as_u64().unwrap_or_default()),
        }
    }
    fn total(&self) -> u64 {
        self.rx.saturating_add(self.tx)
    }
}

/// Calendar totals follow the saved local date. Smaller intervals use UTC
/// timestamps, so changing the clock back one hour preserves both samples.
fn slots(report: &Value, query: &Value) -> Vec<Slot> {
    let Some((start, end)) = bounds_ms(query) else {
        return vec![];
    };
    let Some(first) = instant(start) else {
        return vec![];
    };
    let unit = report["granularity"].as_str().unwrap_or_default();
    let calendar = matches!(unit, "day" | "month");
    let monthly = unit == "month";
    let mut rows = BTreeMap::new();
    if let Some(buckets) = report["buckets"].as_array() {
        for item in buckets {
            let b = Slot::from_row(item);
            let key = if calendar {
                b.label.clone()
            } else {
                b.at.to_string()
            };
            rows.insert(key, b);
        }
    }
    let mut date = first.date_naive();
    if monthly {
        date = date.with_day(1).unwrap_or(date);
    }
    let mut at = if calendar {
        day_start(date).unwrap_or(start)
    } else {
        start
            - i64::from(first.second()) * 1000
            - i64::from(first.timestamp_subsec_millis())
            - if unit == "hour" {
                i64::from(first.minute()) * 60_000
            } else {
                0
            }
    };
    let mut bins = Vec::new();
    // Bound synthesized blanks, keeping actual saved buckets even when
    // a legacy database returns a longer series.
    while at < end && bins.len() < 1600 {
        let (label, next) = if calendar {
            let label = if monthly {
                date.format("%Y-%m").to_string()
            } else {
                date.to_string()
            };
            let Some(next) = (if monthly {
                date.checked_add_months(chrono::Months::new(1))
            } else {
                date.succ_opt()
            }) else {
                break;
            };
            date = next;
            (label, day_start(date).unwrap_or(at + 86_400_000))
        } else {
            let Some(t) = instant(at) else {
                break;
            };
            (
                t.format("%H:%M").to_string(),
                at + if unit == "minute" { 60_000 } else { 3_600_000 },
            )
        };
        if next <= at {
            break;
        }
        let key = if calendar {
            label.clone()
        } else {
            at.to_string()
        };
        if let Some(b) = rows.remove(&key) {
            bins.push(b);
        } else if monthly || at >= start && next <= end {
            bins.push(Slot {
                label,
                at,
                end: next,
                rx: 0,
                tx: 0,
                covered: None,
            });
        }
        at = next;
    }
    bins.extend(rows.into_values());
    bins.sort_by_key(|b| b.at);
    bins
}

fn selection(a: &Slot, b: &Slot, unit: &str) -> Option<Value> {
    match unit {
        "month" => {
            let end = NaiveDate::parse_from_str(&format!("{}-01", b.label), "%Y-%m-%d")
                .ok()?
                .checked_add_months(chrono::Months::new(1))?
                .pred_opt()?;
            Some(json!({"from":format!("{}-01",a.label),"to":end.to_string()}))
        }
        "day" => Some(json!({"from":a.label,"to":b.label})),
        _ => timed_range(a.at, b.end),
    }
}

fn elapsed(ms: u64) -> String {
    let secs = ms / 1000;
    format!("{}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60)
}

fn position(bounds: Bounds<Pixels>, x: Pixels, count: usize) -> usize {
    let width = f32::from(bounds.size.width).max(1.);
    ((f32::from(x - bounds.left()) / width * count as f32) as usize).min(count.saturating_sub(1))
}

fn bars(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    bins: &[Slot],
    peak: u64,
    selection: Option<(usize, usize)>,
    c: Colors,
) {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let dx = w / bins.len().max(1) as f32;
    let width = (dx * 0.72).clamp(1., 44.);
    let mut rect = |x: f32, y: f32, width: f32, height: f32, color: Rgba| {
        window.paint_quad(fill(
            Bounds::new(
                bounds.origin + point(px(x), px(y)),
                size(px(width), px(height)),
            ),
            color,
        ));
    };
    for i in 0..=4 {
        rect(0., h * (i as f32) / 4., w, 1., c.border);
    }
    if let Some((l, r)) = selection {
        rect(
            l as f32 * dx,
            0.,
            ((r - l + 1) as f32 * dx).max(1.),
            h,
            Rgba {
                a: 0.15,
                ..c.accent
            },
        );
    }
    for (i, b) in bins.iter().enumerate() {
        if b.covered.is_none() {
            continue;
        }
        let x = (i as f32 + 0.5) * dx - width / 2.;
        let rx = b.rx as f32 / peak as f32 * h;
        let tx = b.tx as f32 / peak as f32 * h;
        if b.rx > 0 {
            rect(x, h - rx.max(1.), width, rx.max(1.), c.rx);
        }
        if b.tx > 0 {
            rect(x, h - rx - tx.max(1.), width, tx.max(1.), c.tx);
        }
        if b.total() == 0 {
            rect(x, h - 2., width, 2., c.muted);
        }
    }
}

impl Desktop {
    fn analytics_time(&self) -> i64 {
        self.data["at"]
            .as_i64()
            .filter(|x| *x > 0)
            .unwrap_or_else(|| Local::now().timestamp_millis())
    }

    pub(super) fn enter_usage(&mut self) {
        if !self.connected {
            return;
        }
        let q = self.analytics.usage.request(self.analytics_time());
        if self.analytics.usage.query != q {
            self.analytics.cursor = None;
            self.analytics.drag = None;
        }
        self.analytics.usage.query = q.clone();
        self.query("usage", q);
    }

    fn reset_usage_page(&mut self) {
        self.analytics.usage.page = 0;
        self.enter_usage();
    }

    fn usage_fields(&mut self, q: &Value, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((a, b)) = bounds_ms(q) {
            self.set_value("usage-from", time_text(a), window, cx);
            self.set_value("usage-to", time_text(b), window, cx);
        }
    }

    pub(super) fn open_usage(&mut self, q: Value, window: &mut Window, cx: &mut Context<Self>) {
        self.analytics.typing = None;
        self.analytics.adapter_menu = false;
        let custom = bounds_ms(&q).is_some();
        let filter = txt(&q["filter"]).to_owned();
        self.set_value("usage-filter", filter.clone(), window, cx);
        self.usage_fields(&q, window, cx);
        self.analytics.usage = Usage {
            days: if custom { 0 } else { 1 },
            hosts: q["kind"] == "hosts",
            legacy: q["legacy"] == true,
            adapter: txt(&q["adapter"]).to_owned(),
            filter,
            custom: q,
            ..Default::default()
        };
        self.go(Page::Usage, window, cx);
    }

    fn drill_down(
        &mut self,
        mut q: Value,
        adapter: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.analytics.drag = None;
        self.analytics.cursor = None;
        if let Some(id) = adapter {
            q["adapter"] = json!(id);
            self.open_usage(q, window, cx);
        } else if !self.pending("usage") {
            self.analytics.usage.zoom = Some(q);
            self.reset_usage_page();
        }
        cx.notify();
    }

    fn reset_zoom(&mut self) {
        self.analytics.usage.zoom = None;
        self.reset_usage_page();
    }

    pub(super) fn usage_chart(
        &self,
        report: &Value,
        query: &Value,
        home_adapter: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Div {
        if rows(&report["buckets"]).is_empty() {
            return div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(145.))
                .child(self.muted(if report.is_null() {
                    self.t("正在读取用量…", "Loading usage…")
                } else {
                    self.t("此时段暂无记录", "No records in this period")
                }));
        }
        let bins = self.analytics.chart.borrow_mut().get(report, query);
        let count = bins.len();
        if count == 0 {
            return self.muted(self.t("时间范围无效", "Invalid time span"));
        }
        let c = self.c;
        let peak = bins.iter().map(Slot::total).max().unwrap_or(0).max(1);
        let cursor = self.analytics.cursor.filter(|i| *i < count);
        let selected = cursor.map(|i| {
            let start = self.analytics.drag.unwrap_or(i).min(count - 1);
            (start.min(i), start.max(i))
        });
        let unit = txt(&report["granularity"]).to_owned();
        let tip = if let Some(i) = cursor {
            let b = &bins[i];
            let name = if matches!(unit.as_str(), "month" | "day") {
                b.label.clone()
            } else {
                time_text(b.at)
            };
            if let Some(ms) = b.covered {
                let coverage = if report["legacy"] == true {
                    String::new()
                } else {
                    format!("  ·  {} {}", self.t("采集", "Covered"), elapsed(ms))
                };
                format!(
                    "{}   ↓ {}   ↑ {}{}",
                    name,
                    bytes(b.rx),
                    bytes(b.tx),
                    coverage
                )
            } else {
                format!("{}   ·   {}", name, self.t("无记录", "No data"))
            }
        } else {
            self.t(
                "点击或拖选柱状图查看明细",
                "Click or drag to inspect a time range",
            )
            .into()
        };
        let chart_bounds = Rc::new(Cell::<Bounds<Pixels>>::default());
        let choose = {
            let bins = Rc::clone(&bins);
            let home = home_adapter.map(str::to_owned);
            move |ui: &mut Self,
                  first: usize,
                  last: usize,
                  window: &mut Window,
                  cx: &mut Context<Self>| {
                if let (Some(a), Some(b)) = (bins.get(first.min(last)), bins.get(first.max(last)))
                    && let Some(q) = selection(a, b, &unit)
                {
                    ui.drill_down(q, home.as_deref(), window, cx);
                }
            }
        };
        let on_key_select = choose.clone();
        let b1 = chart_bounds.clone();
        let b2 = chart_bounds.clone();
        let b3 = chart_bounds.clone();
        let chart = div()
            .id("usage-chart")
            .tab_index(0)
            .focusable()
            .h(px(146.))
            .w_full()
            .cursor_crosshair()
            .on_mouse_move(cx.listener(move |ui, e: &MouseMoveEvent, _, cx| {
                let i = position(b1.get(), e.position.x, count);
                if ui.analytics.cursor != Some(i) {
                    ui.analytics.cursor = Some(i);
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ui, e: &MouseDownEvent, _, cx| {
                    let i = position(b2.get(), e.position.x, count);
                    ui.analytics.cursor = Some(i);
                    ui.analytics.drag = Some(i);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |ui, e: &MouseUpEvent, win, cx| {
                    if let Some(i) = ui.analytics.drag.take() {
                        choose(ui, i, position(b3.get(), e.position.x, count), win, cx);
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|ui, _, _, cx| {
                    if ui.analytics.drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_hover(cx.listener(|ui, inside: &bool, _, cx| {
                if !inside && ui.analytics.cursor.take().is_some() {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(move |ui, e: &KeyDownEvent, win, cx| {
                let i = ui.analytics.cursor.unwrap_or(count - 1).min(count - 1);
                match e.keystroke.key.as_str() {
                    "home" => ui.analytics.cursor = Some(0),
                    "end" => ui.analytics.cursor = Some(count - 1),
                    "left" => ui.analytics.cursor = Some(i.saturating_sub(1)),
                    "right" => ui.analytics.cursor = Some((i + 1).min(count - 1)),
                    "enter" => on_key_select(ui, i, i, win, cx),
                    "escape" => {
                        ui.analytics.cursor = None;
                        ui.analytics.drag = None;
                        if ui.page == Page::Usage && ui.analytics.usage.zoom.is_some() {
                            ui.reset_zoom();
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                canvas(move |bounds, _, _| chart_bounds.set(bounds), {
                    let bins = Rc::clone(&bins);
                    move |bounds, _, win, _| bars(win, bounds, &bins, peak, selected, c)
                })
                .size_full(),
            );
        let ticks = count.min(5);
        let axis = col()
            .flex_shrink_0()
            .w(px(78.))
            .h(px(146.))
            .justify_between()
            .items_end()
            .children((0..=4).rev().map(|i| {
                self.muted(bytes((peak as f64 * i as f64 / 4.) as u64))
                    .text_size(px(11.))
            }));
        col()
            .gap_1()
            .child(
                row()
                    .justify_between()
                    .flex_wrap()
                    .child(
                        row()
                            .gap_3()
                            .child(
                                row()
                                    .gap(px(5.))
                                    .child(div().size(px(7.)).rounded_full().bg(c.rx))
                                    .child(self.muted(self.t("下载", "Download"))),
                            )
                            .child(
                                row()
                                    .gap(px(5.))
                                    .child(div().size(px(7.)).rounded_full().bg(c.tx))
                                    .child(self.muted(self.t("上传", "Upload"))),
                            ),
                    )
                    .child(self.muted(tip)),
            )
            .child(
                row()
                    .child(axis)
                    .child(div().min_w_0().flex_1().child(chart)),
            )
            .child(
                row()
                    .pl(px(86.))
                    .justify_between()
                    .children((0..ticks).map(|i| {
                        let b = &bins[i * (count - 1) / (ticks - 1).max(1)];
                        self.muted(b.label.clone()).text_size(px(11.))
                    })),
            )
    }
}

impl Desktop {
    fn usage_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut periods = self.segments();
        for (days, label) in [
            (1, self.t("今天", "Today")),
            (7, self.t("近 7 天", "7 Days")),
            (30, self.t("近 30 天", "30 Days")),
            (365, self.t("近一年", "1 Year")),
            (0, self.t("自定义", "Custom")),
        ] {
            periods = periods.child(self.seg_button(
                format!("usage-period-{days}"),
                label,
                self.analytics.usage.days == days,
                cx,
                move |ui, window, cx| {
                    if days == 0 {
                        let q = ui.analytics.usage.request(ui.analytics_time());
                        ui.usage_fields(&q, window, cx);
                        ui.analytics.usage.custom = q;
                    }
                    ui.analytics.usage.days = days;
                    ui.reset_zoom();
                },
            ));
        }
        let u = &self.analytics.usage;
        let q = u.query.clone();
        let mut actions = row().flex_wrap().gap_2().child(periods);
        if !u.legacy
            && let Some((start, end)) = bounds_ms(&q)
        {
            actions = actions.child(self.button(
                "usage-ai",
                self.t("AI 分析", "AI Analyze"),
                false,
                cx,
                move |ui, window, cx| {
                    ui.open_ai(
                        start,
                        end.min(ui.analytics_time()).max(start + 60_000),
                        window,
                        cx,
                    )
                },
            ));
        }
        if !self.pending("usage")
            && self.connected
            && (u.filter == txt(&q["filter"]) || !u.adapter.is_empty())
            && !rows(&self.result("usage")["buckets"]).is_empty()
        {
            actions = actions.child(self.button(
                "usage-export",
                self.t("导出 CSV", "Export CSV"),
                false,
                cx,
                move |ui, _, _| ui.send(format!("export:{q}")),
            ));
        }
        let mut controls = col().gap_2().child(
            row()
                .flex_wrap()
                .justify_between()
                .child(self.page_title(self.t("用量分析", "Usage Analysis")))
                .child(actions),
        );
        if u.days == 0 {
            let from = self.input("usage-from", "", "YYYY-MM-DD HH:mm", false, window, cx);
            let to = self.input("usage-to", "", "YYYY-MM-DD HH:mm", false, window, cx);
            controls = controls.child(row().child(from).child("–").child(to).child(self.button(
                "usage-query",
                self.t("查询", "Apply"),
                true,
                cx,
                |ui, _, cx| {
                    let start = parse_time(&ui.value("usage-from", cx));
                    let end = parse_time(&ui.value("usage-to", cx));
                    if let Some(q) = start.zip(end).and_then(|(a, b)| timed_range(a, b)) {
                        ui.analytics.usage.custom = q;
                        ui.reset_zoom();
                    } else {
                        ui.toast(ui.t(
                            "请检查起止时间，格式为 YYYY-MM-DD HH:mm，最多 36500 天",
                            "Check the time range (YYYY-MM-DD HH:mm, up to 36500 days)",
                        ));
                    }
                },
            )));
        }
        controls
    }

    fn usage_sources(&self, report: &Value, cx: &mut Context<Self>) -> Div {
        let u = &self.analytics.usage;
        let mut line = row().flex_wrap();
        for (legacy, label) in [
            (false, self.t("整机记录", "Current")),
            (true, self.t("旧版记录", "Legacy")),
        ] {
            if legacy && self.data["legacy"] != true && !u.legacy {
                continue;
            }
            line = line.child(self.button(
                format!("usage-legacy-{legacy}"),
                label,
                legacy == u.legacy,
                cx,
                move |ui, window, cx| {
                    let u = &mut ui.analytics.usage;
                    u.legacy = legacy;
                    u.adapter.clear();
                    u.hosts = false;
                    u.filter.clear();
                    ui.analytics.adapter_menu = false;
                    ui.set_value("usage-filter", "", window, cx);
                    ui.reset_usage_page();
                },
            ));
        }
        let mut adapters = BTreeMap::new();
        adapters.insert("", self.t("整机自动汇总", "All adapters"));
        if !u.adapter.is_empty() {
            adapters.insert(u.adapter.as_str(), u.adapter.as_str());
        }
        for id in rows(&report["adapters"]).iter().filter_map(Value::as_str) {
            adapters.insert(id, id);
        }
        for link in rows(&self.data["links"]) {
            let id = txt(&link["id"]);
            if !id.is_empty() {
                adapters.insert(id, txt(&link["name"]));
            }
        }
        if !u.legacy {
            let label = adapters
                .get(u.adapter.as_str())
                .copied()
                .unwrap_or_default();
            line = line.child(
                self.button(
                    "usage-adapter",
                    format!("{label}  ▾"),
                    self.analytics.adapter_menu,
                    cx,
                    |ui, _, _| ui.analytics.adapter_menu ^= true,
                )
                .max_w(px(270.))
                .truncate(),
            );
        }
        line = line.child(self.muted(range_text(&u.query)));
        if u.zoom.is_some() {
            line = line.child(self.button(
                "usage-zoom-reset",
                self.t("返回原范围", "Reset range"),
                false,
                cx,
                |ui, _, _| ui.reset_zoom(),
            ));
        }
        let mut controls = col().child(line);
        if !u.legacy && self.analytics.adapter_menu {
            let mut menu = row().flex_wrap();
            for (i, (id, label)) in adapters.iter().enumerate() {
                let key = id.to_string();
                menu = menu.child(self.button(
                    format!("usage-adapter-{i}"),
                    label.to_string(),
                    key == u.adapter,
                    cx,
                    move |ui, _, _| {
                        ui.analytics.usage.adapter = key.clone();
                        ui.analytics.adapter_menu = false;
                        ui.reset_usage_page();
                    },
                ));
            }
            controls = controls.child(menu);
        }
        controls
    }

    fn usage_totals(&self, report: &Value, cx: &mut Context<Self>) -> Div {
        let c = self.c;
        let u = &self.analytics.usage;
        let rx = num(&report["total"]["rx"]);
        let tx = num(&report["total"]["tx"]);
        let fmt = |value| {
            if report.is_null() {
                "—".into()
            } else {
                bytes(value)
            }
        };
        let coverage = if u.legacy || report.is_null() {
            "—".into()
        } else {
            elapsed(num(&report["covered_ms"]))
        };
        let stats = row()
            .flex_wrap()
            .gap(px(8.))
            .child(self.metric_box(
                self.t("总用量", "Total"),
                fmt(rx.saturating_add(tx)),
                c.text,
            ))
            .child(self.metric_box(self.t("↓ 下载", "↓ Download"), fmt(rx), c.rx))
            .child(self.metric_box(self.t("↑ 上传", "↑ Upload"), fmt(tx), c.tx))
            .child(self.metric_box(self.t("采集时长", "Captured"), coverage, c.text));
        let mut foot = match txt(&report["granularity"]) {
            "minute" => self.t("按分钟汇总", "By minute"),
            "hour" => self.t("按小时汇总", "By hour"),
            "day" => self.t("按日汇总", "By day"),
            "month" => self.t("按月汇总", "By month"),
            _ => "",
        }
        .to_owned();
        if report["cold"] == true {
            foot.push_str(&format!(
                "  ·  {} {}",
                self.t("冷归档分片", "Archive shards"),
                num(&report["cold_shards"])
            ));
        }
        if !report.is_null() && !u.legacy && u.adapter.is_empty() {
            foot.push_str(&format!(
                "  ·  {} {}",
                self.t("应用计量", "App coverage"),
                elapsed(num(&report["app_ms"]))
            ));
            if num(&report["lost"]) > 0 {
                foot.push_str(&format!(
                    "  ·  {} {}",
                    self.t("丢失事件", "Events lost"),
                    num(&report["lost"])
                ));
            }
        }
        let mut card = self
            .card()
            .child(self.usage_sources(report, cx))
            .child(stats);
        if report.is_null() && !self.pending("usage") {
            card = card.child(
                row()
                    .child(self.muted(self.t("历史查询暂无结果", "History unavailable")))
                    .child(self.button(
                        "usage-retry",
                        self.t("重试", "Retry"),
                        false,
                        cx,
                        |ui, _, _| ui.enter_usage(),
                    )),
            );
        } else {
            card = card.child(
                div()
                    .w_full()
                    .p(px(10.))
                    .rounded(px(6.))
                    .bg(c.bg)
                    .border_1()
                    .border_color(c.border)
                    .child(self.usage_chart(report, &u.query, None, cx)),
            );
        }
        if !foot.is_empty() {
            card = card.child(self.muted(foot));
        }
        card
    }

    fn usage_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let hosts = self.analytics.usage.hosts;
        let placeholder = if hosts {
            self.t("筛选远端 IP", "Filter IPs")
        } else {
            self.t("筛选应用", "Filter apps")
        };
        let input = self.input(
            "usage-filter",
            self.analytics.usage.filter.clone(),
            placeholder,
            false,
            window,
            cx,
        );
        let value = self.value("usage-filter", cx).trim().to_owned();
        if self.analytics.usage.filter != value {
            self.analytics.usage.filter = value;
            self.analytics.usage.page = 0;
            self.analytics.typing = Some(cx.spawn(async move |weak, cx| {
                Timer::after(Duration::from_millis(260)).await;
                let _ = weak.update(cx, |ui, cx| {
                    if ui.page == Page::Usage {
                        ui.reset_usage_page();
                        cx.notify();
                    }
                });
            }));
        }
        input
    }

    fn usage_table(&self, report: &Value, search: Div, cx: &mut Context<Self>) -> Div {
        let u = &self.analytics.usage;
        let c = self.c;
        let mut line = self.segments();
        for (hosts, label) in [
            (false, self.t("应用排行", "Apps")),
            (true, self.t("远端 IP", "Remote IPs")),
        ] {
            if hosts && u.legacy {
                continue;
            }
            line = line.child(self.seg_button(
                format!("usage-hosts-{hosts}"),
                label,
                u.hosts == hosts,
                cx,
                move |ui, window, cx| {
                    ui.analytics.usage.hosts = hosts;
                    ui.analytics.usage.filter.clear();
                    ui.set_value("usage-filter", "", window, cx);
                    ui.reset_usage_page();
                },
            ));
        }
        let waiting =
            (self.pending("usage") && report.is_null()) || u.filter != txt(&u.query["filter"]);
        let list = rows(&report[if u.hosts { "hosts" } else { "apps" }]);
        let mut pager = row().child(self.muted(format!("{} {}", self.t("页", "Page"), u.page + 1)));
        if !waiting && u.page > 0 {
            pager = pager.child(self.button(
                "usage-prev",
                self.t("上一页", "Prev"),
                false,
                cx,
                |ui, _, _| {
                    ui.analytics.usage.page = ui.analytics.usage.page.saturating_sub(1);
                    ui.enter_usage();
                },
            ));
        }
        if !waiting && report["more"] == true && u.page < 1000 {
            pager = pager.child(self.button(
                "usage-next",
                self.t("下一页", "Next"),
                false,
                cx,
                |ui, _, _| {
                    ui.analytics.usage.page += 1;
                    ui.enter_usage();
                },
            ));
        }
        let table = self.card().child(line.child(search).child(pager));
        if waiting {
            return table.child(self.muted(self.t("正在读取历史…", "Reading history…")));
        }
        if list.is_empty() {
            return table.child(self.muted(if u.legacy && num(&u.query["start_ms"]) > 0 {
                self.t(
                    "旧版应用用量按自然日保存，请选择整日范围",
                    "Legacy app usage requires full calendar days",
                )
            } else {
                self.t("此时段暂无匹配记录", "No matches in this period")
            }));
        }
        let peak = list.iter().map(amount).max().unwrap_or_default().max(1);
        let sort = self.analytics.sort;
        let mut body = col().gap_0().text_size(px(13.));
        let pair = |v: String, color| {
            div()
                .w(px(86.))
                .flex_shrink_0()
                .text_right()
                .text_color(color)
                .child(v)
        };
        let name = if u.hosts {
            self.t("远端 IP", "Remote IP")
        } else {
            self.t("应用", "Application")
        };
        let mut header = row()
            .h(px(32.))
            .px(px(8.))
            .bg(c.layer)
            .border_y_1()
            .border_color(c.border)
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(c.muted);
        for (field, label) in [
            (Column::Name, name),
            (Column::Rx, self.t("下载", "Download")),
            (Column::Tx, self.t("上传", "Upload")),
            (Column::Total, self.t("总计", "Total")),
        ] {
            let arrow = if field != sort.column {
                ""
            } else if sort.ascending {
                " ↑"
            } else {
                " ↓"
            };
            let node = if field == Column::Name {
                div().flex_1()
            } else {
                div().w(px(86.)).flex_shrink_0().text_right()
            };
            header = header.child(
                node.id(("usage-sort", field as usize))
                    .cursor_pointer()
                    .text_color(if sort.column == field {
                        c.accent
                    } else {
                        c.muted
                    })
                    .hover(move |s| s.text_color(c.accent))
                    .child(format!("{label}{arrow}"))
                    .on_click(cx.listener(move |ui, _, _, cx| {
                        ui.analytics.sort.change(field);
                        cx.notify();
                    })),
            );
        }
        body = body.child(header);
        for (i, item) in sort.order(list, u.hosts).into_iter().enumerate() {
            let name = txt(&item["name"]).to_owned();
            let hosts = u.hosts;
            let mut label = col().gap_1().flex_1().min_w_0().child(if hosts {
                row()
                    .child(self.geo_badge(&name))
                    .child(div().truncate().child(name.clone()))
            } else {
                self.app_label(&name)
            });
            if hosts {
                let loc = self.location(&name);
                if !loc.is_empty() {
                    label = label.child(self.muted(loc).truncate());
                }
            }
            let v = amount(item);
            let ratio = (v as f32 / peak as f32).clamp(0., 1.);
            let bar = div().w_full().bg(c.soft).h(px(3.)).rounded_full().child(
                div()
                    .bg(c.accent)
                    .h_full()
                    .w(relative(ratio))
                    .rounded_full(),
            );
            body = body.child(
                row()
                    .id(("usage-row", i))
                    .gap_2()
                    .py_2()
                    .border_t_1()
                    .border_color(c.border)
                    .hover(move |s| s.bg(c.soft))
                    .cursor_pointer()
                    .child(
                        self.muted(format!("{:02}", u.page * 100 + i + 1))
                            .w(px(38.)),
                    )
                    .child(label.child(bar))
                    .child(pair(bytes(num(&item["rx"])), c.rx))
                    .child(pair(bytes(num(&item["tx"])), c.tx))
                    .child(pair(bytes(v), c.text))
                    .on_click(cx.listener(move |ui, _, window, cx| {
                        if hosts {
                            ui.open_host(&name, window, cx);
                        } else {
                            ui.open_app(&name, window, cx);
                        }
                    })),
            );
        }
        table.child(body)
    }

    pub(super) fn usage_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.connected && self.analytics.usage.query.is_null() && !self.pending("usage") {
            self.enter_usage();
        }
        let controls = self.usage_controls(window, cx);
        let search = self.usage_search(window, cx);
        let report = self.result("usage");
        let attribution = if self.analytics.usage.adapter.is_empty() {
            self.usage_table(report, search, cx)
        } else {
            self.card().child(self.muted(self.t(
                "应用与远端 IP 用量基于整机事件，请切回整机自动汇总查看。",
                "Select all adapters to see application and remote IP usage.",
            )))
        };
        col()
            .child(controls)
            .child(self.usage_totals(report, cx))
            .child(attribution)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_sort_header_toggles_and_addresses_are_numeric() {
        let input = json!([
            {"name":"10.0.0.103","rx":8,"tx":4},
            {"name":"10.0.0.5","rx":1,"tx":9}
        ]);
        let first = |sort: Sort| txt(&sort.order(rows(&input), true)[0]["name"]).to_owned();
        let mut sort = Sort::default();
        assert_eq!(first(sort), "10.0.0.103");
        sort.change(Column::Tx);
        assert_eq!(first(sort), "10.0.0.5");
        sort.change(Column::Tx);
        assert_eq!(first(sort), "10.0.0.103");
        sort.change(Column::Name);
        assert_eq!(first(sort), "10.0.0.5");
    }

    #[test]
    fn calendar_spans_and_minute_selection_keep_exclusive_end() {
        let now = parse_time("2024-03-01 12:00").unwrap();
        let q = period(2, now);
        assert_eq!(q, json!({"from":"2024-02-29","to":"2024-03-01"}));
        let start = parse_time("2024-02-29 23:55").unwrap();
        let end = start + 5 * 60_000;
        let q = timed_range(start, end).unwrap();
        assert_eq!(q["to"], "2024-02-29");
        assert_eq!(bounds_ms(&q), Some((start, end)));
        assert!(timed_range(end, start).is_none());
        assert!(parse_time("2025-02-29 08:00").is_none());
        assert!(timed_range(start, start + 36_502 * 86_400_000).is_none());
    }

    #[test]
    fn gaps_are_distinct_from_recorded_zero_and_drill_down_preserves_time() {
        let start = parse_time("2026-03-01 12:00").unwrap();
        let end = start + 180_000;
        let q = timed_range(start, end).unwrap();
        let data = json!({"granularity":"minute","buckets":[
            {"at":start,"end":start+60_000,"label":"12:00","rx":0,"tx":0,"covered_ms":58000},
            {"at":end-60_000,"end":end,"label":"12:02","rx":1,"tx":2,"covered_ms":59000}
        ]});
        let bins = slots(&data, &q);
        assert_eq!(bins.len(), 3);
        assert_eq!(bins[0].covered, Some(58000));
        assert_eq!(bins[1].covered, None);
        assert_eq!(bins[2].total(), 3);
        assert_eq!(selection(&bins[0], &bins[2], "minute").unwrap(), q);
    }

    #[test]
    fn month_drill_down_uses_captured_calendar_labels() {
        let q = json!({"from":"2024-01-31","to":"2024-02-29"});
        let data = json!({"granularity":"month","buckets":[]});
        let bins = slots(&data, &q);
        assert_eq!(bins.len(), 2);
        assert_eq!(
            selection(&bins[0], &bins[1], "month").unwrap(),
            json!({"from":"2024-01-01","to":"2024-02-29"})
        );
    }

    #[test]
    fn adapter_and_legacy_queries_use_matching_attribution() {
        let mut u = Usage {
            hosts: true,
            filter: "  1.2.3.4 ".into(),
            page: 2,
            ..Default::default()
        };
        let ms = parse_time("2026-03-01").unwrap();
        let q = u.request(ms);
        assert_eq!(q["kind"], "hosts");
        assert_eq!(q["offset"], 200);
        assert_eq!(q["filter"], "1.2.3.4");
        u.adapter = "Adapter 1".into();
        assert_eq!(u.request(ms)["filter"], "");
        u.legacy = true;
        assert_eq!(u.request(ms)["adapter"], "");
        assert_eq!(u.request(ms)["kind"], "usage");
    }
}
