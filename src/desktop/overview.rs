//! GPUI traffic charts. Keep collector timestamps (and missing intervals) intact.
use super::analytics::{period, timed_range};
use super::*;
use std::cell::Cell;

pub(super) struct Overview {
    pub(super) period: i64,
    pub(super) seconds: i64,
    pub(super) adapter: String,
    snapshot: Option<(Value, Vec<Value>)>,
    rank: Rank,
    cursor: Option<usize>,
    loaded: Option<(i64, Value)>,
    ranked: Value,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rank {
    Live,
    Chart,
    Away,
}

impl Default for Overview {
    fn default() -> Self {
        Self {
            period: 0,
            seconds: 900,
            adapter: String::new(),
            snapshot: None,
            cursor: None,
            loaded: None,
            ranked: Value::Null,
            rank: Rank::Live,
        }
    }
}

impl Overview {
    pub(super) fn reset(&mut self) {
        self.snapshot = None;
        self.cursor = None;
        self.loaded = None;
        self.ranked = Value::Null;
        self.rank = Rank::Live;
    }
    pub(super) fn frozen(&self) -> bool {
        self.snapshot.is_some()
    }
}

fn clock(ts: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ts)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

fn duration(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

fn total(v: &Value) -> u64 {
    num(&v["rx"]).saturating_add(num(&v["tx"]))
}

fn reading(sample: &Value, adapter: &str) -> Option<(f64, f64)> {
    if sample["gap"] == true {
        return None;
    }
    let record = if adapter.is_empty() {
        sample
    } else {
        rows(&sample["links"])
            .iter()
            .find(|link| link["id"] == adapter)?
    };
    Some((
        record["rate"]["rx"].as_f64()?,
        record["rate"]["tx"].as_f64()?,
    ))
}

#[derive(Clone, Copy)]
struct Reading {
    x: f32,
    at: i64,
    value: Option<(f64, f64)>,
    gap: bool,
}

fn series(samples: &[Value], adapter: &str, start: i64, end: i64) -> Vec<Reading> {
    let mut line = Vec::new();
    let mut previous: Option<(i64, u64, bool)> = None;
    for sample in samples {
        let at = num(&sample["at"]) as i64;
        if at < start || at > end {
            continue;
        }
        let seq = num(&sample["seq"]);
        let value = reading(sample, adapter);
        let gap = previous.is_some_and(|(prev, n, missing)| {
            at - prev > 2400 || seq != n.saturating_add(1) || value.is_none() || missing
        });
        previous = Some((at, seq, value.is_none()));
        line.push(Reading {
            x: (at - start) as f32 / (end - start).max(1) as f32,
            at,
            value,
            gap,
        });
    }
    line
}

fn ceiling(line: &[Reading]) -> f64 {
    let peak = line
        .iter()
        .filter_map(|r| r.value)
        .map(|(rx, tx)| rx.max(tx))
        .fold(0., f64::max);
    if peak <= 0. {
        return 1024.;
    }
    let step = 10f64.powf(peak.log10().floor()) / 2.;
    ((peak * 1.06 / step).ceil() * step).max(4.)
}

fn shade(mut c: Rgba, opacity: f32) -> Rgba {
    c.a *= opacity;
    c
}

fn paint_lines(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    line: &[Reading],
    top: f64,
    c: Colors,
    small: bool,
) {
    let x = |f: f32| bounds.left() + bounds.size.width * f;
    let y = |v: f64| bounds.bottom() - bounds.size.height * (v / top).clamp(0., 1.) as f32;
    for (tx, color) in [(false, c.rx), (true, c.tx)] {
        let mut stroke = PathBuilder::stroke(px(if small { 1.3 } else { 1.9 }));
        let mut fill_path = PathBuilder::fill();
        let mut last = None;
        let mut has_path = false;
        for r in line {
            if (r.gap || r.value.is_none())
                && let Some(prev) = last.take()
            {
                fill_path.line_to(point(prev, bounds.bottom()));
                fill_path.close();
            }
            let Some((down, up)) = r.value else {
                continue;
            };
            let p = point(x(r.x), y(if tx { up } else { down }));
            if last.is_none() {
                stroke.move_to(p);
                fill_path.move_to(point(p.x, bounds.bottom()));
            } else {
                stroke.line_to(p);
                has_path = true;
            }
            fill_path.line_to(p);
            last = Some(p.x);
        }
        if let Some(prev) = last {
            fill_path.line_to(point(prev, bounds.bottom()));
            fill_path.close();
        }
        if has_path {
            if let Ok(path) = fill_path.build() {
                let gradient = linear_gradient(
                    180.,
                    linear_color_stop(shade(color, 0.24), 0.),
                    linear_color_stop(shade(color, 0.025), 1.),
                );
                window.paint_path(path, gradient);
            }
            if let Ok(path) = stroke.build() {
                window.paint_path(path, color);
            }
        }
    }
}

fn grid(window: &mut Window, bounds: Bounds<Pixels>, color: Rgba) {
    for index in 0..=4 {
        let origin = point(
            bounds.left(),
            bounds.top() + bounds.size.height * (index as f32 / 4.),
        );
        window.paint_quad(fill(
            Bounds::new(origin, size(bounds.size.width, px(1.))),
            color,
        ));
    }
    for index in 0..=6 {
        let origin = point(
            bounds.left() + bounds.size.width * (index as f32 / 6.),
            bounds.top(),
        );
        window.paint_quad(fill(
            Bounds::new(origin, size(px(1.), bounds.size.height)),
            shade(color, 0.6),
        ));
    }
}

pub(super) fn trend(points: Vec<Option<(f64, f64)>>, c: Colors, height: f32) -> Div {
    let count = points.len().saturating_sub(1).max(1) as f32;
    let line = points
        .into_iter()
        .enumerate()
        .map(|(i, value)| Reading {
            x: i as f32 / count,
            at: 0,
            value,
            gap: false,
        })
        .collect::<Vec<_>>();
    let top = ceiling(&line);
    div().w_full().h(px(height)).child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                if height > 48. {
                    grid(window, bounds, c.border);
                }
                paint_lines(window, bounds, &line, top, c, height <= 48.);
            },
        )
        .size_full(),
    )
}

fn closest(line: &[Reading], pos: f32) -> Option<usize> {
    let index = line.partition_point(|p| p.x < pos);
    if line.is_empty() {
        return None;
    }
    if index == 0 {
        return Some(0);
    }
    if index == line.len() || pos - line[index - 1].x <= line[index].x - pos {
        Some(index - 1)
    } else {
        Some(index)
    }
}

impl Desktop {
    pub(super) fn toggle_freeze(&mut self) {
        if self.overview.frozen() {
            self.overview.snapshot = None;
        } else if self.connected && self.overview.period == 0 {
            self.overview.snapshot = Some((self.data.clone(), self.samples.clone()));
        }
        self.overview.cursor = None;
    }

    fn live_frame(&self) -> (&Value, &[Value]) {
        self.overview
            .snapshot
            .as_ref()
            .map(|(frame, samples)| (frame, samples.as_slice()))
            .unwrap_or((&self.data, &self.samples))
    }

    fn update_home_queries(&mut self) {
        let home = &mut self.overview;
        if home.period != 0 {
            home.snapshot = None;
        } else if !home.adapter.is_empty() {
            let frame = home.snapshot.as_ref().map_or(&self.data, |(d, _)| d);
            if !rows(&frame["links"])
                .iter()
                .any(|l| l["id"] == home.adapter)
            {
                home.adapter.clear();
            }
        }
        if self.data["away"].is_null() && home.rank == Rank::Away {
            home.rank = Rank::Live;
        }
        if !self.connected {
            return;
        }
        let at = num(&self.data["at"]) as i64;
        let saved = num(&self.data["saved"]) as i64;
        let minute = (if saved > 0 { saved } else { at }) / 60_000;
        let end = minute * 60_000;
        if home.period != 0 {
            let mut q = if home.period > 0 {
                period(home.period as u32, at)
            } else if let Some(range) = timed_range(end + home.period * 60_000, end) {
                range
            } else {
                return;
            };
            q["kind"] = json!("usage");
            q["adapter"] = json!(home.adapter);
            if !home
                .loaded
                .as_ref()
                .is_some_and(|(when, prev)| *when == minute && *prev == q)
            {
                home.loaded = Some((minute, q.clone()));
                self.query("home", q);
            }
        } else if home.rank == Rank::Chart
            && saved > 0
            && let Some(mut q) = timed_range(end - home.seconds * 1000, end)
        {
            q["kind"] = json!("usage");
            if q != home.ranked {
                home.ranked = q.clone();
                self.query("rank", q);
            }
        }
    }

    // A chart and its labels must come from the same query, even during a rapid
    // adapter/period change. Never attach a previous answer to a new time scale.
    fn home_report(&self, key: &str) -> &Value {
        if self.pending(key) {
            &Value::Null
        } else {
            self.result(key)
        }
    }

    fn live_plot(&self, cx: &mut Context<Self>) -> Div {
        let (frame, samples) = self.live_frame();
        let end = num(&frame["at"]) as i64;
        let start = end - self.overview.seconds * 1000;
        let line = Rc::new(series(samples, &self.overview.adapter, start, end));
        let top = ceiling(&line);
        let c = self.c;
        let bits = self.prefs.bits;
        let cursor = self.overview.cursor.filter(|&i| i < line.len());
        let gap = line.iter().any(|r| r.gap);
        let away = &frame["away"];
        let span = |key: &str| {
            ((num(&away[key]) as i64 - start) as f32 / (end - start) as f32).clamp(0., 1.)
        };
        let from = span("from");
        let to = span("to");
        let tip = if let Some(i) = cursor {
            let p = line[i];
            let label = p.value.map_or_else(
                || self.t("采集缺口", "Missing sample").to_owned(),
                |(rx, tx)| format!("↓ {}   ↑ {}", rate(rx, bits), rate(tx, bits)),
            );
            format!("{}   ·   {label}", clock(p.at))
        } else if gap {
            self.t("橙色区域为采集缺口", "Orange highlights missing samples")
                .to_owned()
        } else if to > from {
            self.t(
                "蓝色区域为关窗期间",
                "Blue marks time with the window closed",
            )
            .to_owned()
        } else {
            self.t(
                "悬停或使用左右键查看采样",
                "Hover or use the arrow keys to inspect samples",
            )
            .to_owned()
        };
        let plot_bounds = Rc::new(Cell::<Bounds<Pixels>>::default());
        let bounds = plot_bounds.clone();
        let hover = line.clone();
        let count = line.len();
        let chart = div()
            .id("live-plot")
            .tab_index(0)
            .focusable()
            .w_full()
            .h(px(176.))
            .cursor(CursorStyle::Crosshair)
            .on_mouse_move(cx.listener(move |ui, event: &MouseMoveEvent, _, cx| {
                let b = bounds.get();
                let position =
                    f32::from(event.position.x - b.left()) / f32::from(b.size.width).max(1.);
                let target = closest(&hover, position);
                if ui.overview.cursor != target {
                    ui.overview.cursor = target;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|ui, inside: &bool, _, cx| {
                if !inside && ui.overview.cursor.take().is_some() {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(move |ui, event: &KeyDownEvent, _, cx| {
                if count == 0 {
                    return;
                }
                let i = cursor.unwrap_or(count - 1);
                ui.overview.cursor = match event.keystroke.key.as_str() {
                    "left" => Some(i.saturating_sub(1)),
                    "right" => Some((i + 1).min(count - 1)),
                    "home" => Some(0),
                    "end" => Some(count - 1),
                    "escape" => None,
                    _ => return,
                };
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                canvas(
                    move |b, _, _| plot_bounds.set(b),
                    move |b, _, window, _| {
                        let band = |window: &mut Window, a: f32, z: f32, color: Rgba| {
                            let origin = point(b.left() + b.size.width * a, b.top());
                            let width = (b.size.width * (z - a)).max(px(1.));
                            window.paint_quad(fill(
                                Bounds::new(origin, size(width, b.size.height)),
                                color,
                            ));
                        };
                        if to > from {
                            band(window, from, to, shade(c.accent, 0.08));
                        }
                        grid(window, b, c.border);
                        for pair in line.windows(2) {
                            if pair[1].gap {
                                band(window, pair[0].x, pair[1].x, shade(c.orange, 0.22));
                            }
                        }
                        paint_lines(window, b, &line, top, c, false);
                        if let Some(i) = cursor {
                            let x = line[i].x;
                            band(window, x, x, shade(c.text, 0.6));
                            if let Some((rx, tx)) = line[i].value {
                                for (value, color) in [(rx, c.rx), (tx, c.tx)] {
                                    let origin = point(
                                        b.left() + b.size.width * x - px(3.),
                                        b.bottom() - b.size.height * (value / top) as f32 - px(3.),
                                    );
                                    window.paint_quad(fill(
                                        Bounds::new(origin, size(px(6.), px(6.))),
                                        color,
                                    ));
                                }
                            }
                        }
                    },
                )
                .size_full(),
            );
        let axis = col()
            .flex_shrink_0()
            .w(px(84.))
            .h(px(192.))
            .justify_between()
            .items_end()
            .children((0..=4).rev().map(|i| {
                self.muted(if i == 0 {
                    "0".into()
                } else {
                    rate(top * i as f64 / 4., bits)
                })
                .text_size(px(11.))
            }));
        let ticks = row()
            .justify_between()
            .pl(px(92.))
            .children((0..=4).map(|i| {
                self.muted(clock(start + (end - start) * i / 4))
                    .text_size(px(11.))
            }));
        col()
            .gap(px(6.))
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
                    .child(div().flex_1().min_w_0().child(chart)),
            )
            .child(ticks)
    }
}

impl Desktop {
    fn adapter_name(&self, frame: &Value, id: &str) -> String {
        let links = rows(&frame["links"]);
        if id.is_empty() {
            return if links.iter().any(|l| l["physical"] == true) {
                self.t("物理网卡汇总", "Physical adapters")
            } else if links.is_empty() {
                self.t("自动汇总", "Automatic")
            } else {
                self.t("虚拟网卡汇总", "Virtual adapters")
            }
            .to_string();
        }
        links.iter().find(|l| l["id"] == id).map_or_else(
            || id.to_owned(),
            |link| {
                let mut label = txt(&link["name"]).to_owned();
                if link["physical"] != true {
                    label.push_str(self.t(" · 虚拟", " · Virtual"));
                }
                label
            },
        )
    }

    fn adapters(&self, rail: bool, cx: &mut Context<Self>) -> Div {
        let (frame, samples) = self.live_frame();
        let mut targets = vec![""];
        targets.extend(rows(&frame["links"]).iter().map(|l| txt(&l["id"])));
        let historic = self.overview.period != 0;
        if historic {
            for id in rows(&self.result("home")["adapters"])
                .iter()
                .map(txt)
                .chain(std::iter::once(self.overview.adapter.as_str()))
            {
                if !targets.contains(&id) {
                    targets.push(id);
                }
            }
        }
        let c = self.c;
        let count_text = if self.en {
            format!("{}", targets.len())
        } else {
            format!("{} 个", targets.len())
        };
        let mut list = if rail {
            col().id("adapter-rail").gap(px(5.)).min_w_0()
        } else {
            row()
                .id("adapter-list")
                .flex_wrap()
                .gap(px(6.))
                .max_h(px(124.))
                .overflow_y_scroll()
        };
        for (i, id) in targets.into_iter().enumerate() {
            let current = self.overview.adapter == id;
            let label = self.adapter_name(frame, id);
            let key = id.to_string();
            let mut item = row()
                .id(("adapter", i))
                .relative()
                .when(rail, |d| d.w_full().justify_between())
                .px(px(10.))
                .py(px(8.))
                .gap(px(8.))
                .rounded(px(7.))
                .border_1()
                .bg(if current { c.layer } else { c.card })
                .border_color(if current { c.border_strong } else { c.border })
                .cursor_pointer()
                .when(!current, |d| d.hover(move |s| s.bg(c.hover_strong)))
                .when(current && rail, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px(9.))
                            .bottom(px(9.))
                            .w(px(3.))
                            .rounded_full()
                            .bg(c.accent),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.overview.adapter = key.clone();
                    this.overview.cursor = None;
                    cx.notify();
                }));
            let mut details = col().gap(px(1.)).min_w_0().flex_1().child(
                div()
                    .when(!rail, |d| d.max_w(px(210.)))
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(if current { c.text } else { c.muted })
                    .font_weight(if current {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .child(label),
            );
            if !historic {
                let latest = &samples[samples.len().saturating_sub(32)..];
                let points: Vec<_> = latest.iter().map(|p| reading(p, id)).collect();
                let bits = self.prefs.bits;
                let value = if (self.connected || self.overview.frozen())
                    && frame["network_error"].is_null()
                    && !rows(&frame["links"]).is_empty()
                {
                    points.last().copied().flatten()
                } else {
                    None
                };
                let summary = value.map_or_else(
                    || "—".into(),
                    |(rx, tx)| format!("↓ {}  ↑ {}", rate(rx, bits), rate(tx, bits)),
                );
                details = details.child(self.muted(summary).text_size(px(11.)).truncate());
                item = item.child(details).child(
                    div()
                        .w(px(54.))
                        .h(px(30.))
                        .flex_shrink_0()
                        .rounded(px(4.))
                        .bg(c.bg)
                        .border_1()
                        .border_color(c.border)
                        .overflow_hidden()
                        .child(trend(points, c, 28.)),
                );
            } else {
                item = item.child(details);
            }
            list = list.child(item);
        }
        if rail {
            col()
                .w(px(228.))
                .flex_shrink_0()
                .gap(px(6.))
                .child(
                    row()
                        .justify_between()
                        .px(px(4.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c.muted)
                                .child(self.t("网络接口", "Interfaces")),
                        )
                        .child(self.muted(count_text).text_size(px(11.5))),
                )
                .child(list)
        } else {
            div().child(list)
        }
    }

    fn home_metrics(&self) -> Div {
        let (frame, samples) = self.live_frame();
        let c = self.c;
        let line = row().flex_wrap().gap(px(8.));
        if self.overview.period != 0 {
            let result = self.home_report("home");
            let value = |s: String| if result.is_null() { "—".into() } else { s };
            let pair = &result["total"];
            return line
                .child(self.metric_box(
                    self.t("↓ 期间下载", "↓ Downloaded"),
                    value(bytes(num(&pair["rx"]))),
                    c.rx,
                ))
                .child(self.metric_box(
                    self.t("↑ 期间上传", "↑ Uploaded"),
                    value(bytes(num(&pair["tx"]))),
                    c.tx,
                ))
                .child(self.metric_box(
                    self.t("期间合计", "Total"),
                    value(bytes(total(pair))),
                    c.text,
                ))
                .child(self.metric_box(
                    self.t("采集时长", "Coverage"),
                    value(duration(num(&result["covered_ms"]))),
                    c.text,
                ));
        }
        let latest = samples
            .last()
            .and_then(|s| reading(s, &self.overview.adapter));
        let valid = (self.connected || self.overview.frozen())
            && !rows(&frame["links"]).is_empty()
            && frame["network_error"].is_null();
        let speed = |tx: bool| {
            latest.filter(|_| valid).map_or_else(
                || "—".into(),
                |(rx, up)| rate(if tx { up } else { rx }, self.prefs.bits),
            )
        };
        let away = !frame["away"].is_null();
        let value = |key: &str| {
            if frame[key].is_null() {
                "—".into()
            } else {
                bytes(total(&frame[key]))
            }
        };
        line.child(self.metric_box(self.t("↓ 下载速度", "↓ Download"), speed(false), c.rx))
            .child(self.metric_box(self.t("↑ 上传速度", "↑ Upload"), speed(true), c.tx))
            .child(self.metric_box(
                self.t("今日累计 · 整机", "Today · Machine"),
                value("today"),
                c.text,
            ))
            .child(self.metric_box(
                if away {
                    self.t("关窗期间 · 整机", "While Closed")
                } else {
                    self.t("服务启动以来", "Since Start")
                },
                value(if away { "away" } else { "session" }),
                c.text,
            ))
    }

    fn home_controls(&self, frame: &Value, cx: &mut Context<Self>) -> Div {
        let mut head_left = col().gap(px(2.)).min_w_0().child(
            row()
                .flex_wrap()
                .gap(px(10.))
                .child(self.page_title(self.adapter_name(frame, &self.overview.adapter)))
                .child(self.muted(if num(&frame["saved"]) > 0 {
                    format!(
                        "{} {}",
                        self.t("已保存至", "Saved"),
                        clock(num(&frame["saved"]) as i64)
                    )
                } else {
                    self.t("正在获取采集状态", "Waiting for collector")
                        .to_string()
                })),
        );
        if self.overview.period == 0 && frame["away"]["partial"] == true {
            head_left = head_left.child(self.pill(
                self.t("关窗期间存在缺口", "Gaps while closed"),
                self.c.orange,
                self.c.alert_bg,
            ));
        }

        let mut right = row().gap(px(6.)).flex_wrap();
        if self.overview.period == 0 {
            let mut spans = self.segments();
            for secs in [60, 300, 900] {
                spans = spans.child(self.seg_button(
                    format!("seconds-{secs}"),
                    if self.en {
                        format!("{}m", secs / 60)
                    } else {
                        format!("{} 分钟", secs / 60)
                    },
                    self.overview.seconds == secs,
                    cx,
                    move |this, _, _| {
                        this.overview.seconds = secs;
                        this.overview.cursor = None;
                    },
                ));
            }
            let frozen = self.overview.frozen();
            right = right
                .child(spans)
                .child(self.button(
                    "switch-unit",
                    if self.prefs.bits { "Mbps" } else { "MiB/s" },
                    false,
                    cx,
                    |this, _, _| {
                        this.prefs.bits = !this.prefs.bits;
                        this.save_prefs();
                    },
                ))
                .child(self.button(
                    "freeze",
                    if frozen {
                        self.t("恢复", "Resume")
                    } else {
                        self.t("冻结", "Pause")
                    },
                    frozen,
                    cx,
                    |this, _, _| this.toggle_freeze(),
                ));
        } else if let Some((_, q)) = &self.overview.loaded {
            let query = q.clone();
            right = right.child(self.link_button(
                "view-home-usage",
                self.t("查看详细用量 ›", "Detailed Usage ›"),
                cx,
                move |this, window, cx| this.open_usage(query.clone(), window, cx),
            ));
        }

        let mut periods = self.segments();
        for (span, label) in [
            (0, self.t("实时", "Live")),
            (-60, self.t("1 小时", "1h")),
            (-1440, self.t("24 小时", "24h")),
            (1, self.t("今天", "Today")),
            (7, self.t("7 天", "7d")),
            (30, self.t("30 天", "30d")),
            (90, self.t("90 天", "90d")),
            (365, self.t("1 年", "1y")),
        ] {
            periods = periods.child(self.seg_button(
                format!("period-{span}"),
                label,
                self.overview.period == span,
                cx,
                move |this, _, _| {
                    this.overview.period = span;
                    this.overview.cursor = None;
                    this.overview.loaded = None;
                },
            ));
        }
        col()
            .gap(px(8.))
            .child(
                row()
                    .flex_wrap()
                    .justify_between()
                    .child(head_left)
                    .child(right),
            )
            .child(row().flex_wrap().justify_between().child(periods))
    }

    fn ranking(&self, cx: &mut Context<Self>) -> Div {
        let home = &self.overview;
        let historic = home.period != 0;
        let mut card = self.card().flex_1().min_w(px(300.)).gap_2().child(
            row()
                .justify_between()
                .child(self.title(self.t("应用排行", "Top Apps")))
                .child(self.link_button(
                    "all-apps",
                    self.t("全部应用 ›", "All Apps ›"),
                    cx,
                    |this, window, cx| {
                        this.set_apps_mode("apps");
                        this.set_value("app-search", "", window, cx);
                        this.go(Page::Apps, window, cx);
                    },
                )),
        );
        if historic && !home.adapter.is_empty() {
            return card.child(self.muted(self.t(
                "切回整机汇总可查看应用归因。",
                "Select all adapters to see usage by app.",
            )));
        }
        if !historic {
            let mut choices = self.segments();
            for (index, (view, label)) in [
                (Rank::Live, self.t("实时速度", "Live Rate").to_string()),
                (
                    Rank::Chart,
                    if self.en {
                        format!("Last {}m", home.seconds / 60)
                    } else {
                        format!("近 {} 分钟", home.seconds / 60)
                    },
                ),
                (Rank::Away, self.t("关窗期间", "While Closed").to_string()),
            ]
            .into_iter()
            .enumerate()
            {
                if view == Rank::Away && self.data["away"].is_null() {
                    continue;
                }
                choices = choices.child(self.seg_button(
                    format!("rank-{index}"),
                    label,
                    home.rank == view,
                    cx,
                    move |this, _, _| this.overview.rank = view,
                ));
            }
            card = card.child(row().child(choices));
        }
        let live = !historic && home.rank == Rank::Live;
        let source = if historic {
            self.home_report("home")
        } else {
            match home.rank {
                Rank::Live => &self.data,
                Rank::Chart => self.home_report("rank"),
                Rank::Away => &self.data["away"],
            }
        };
        let limited = live && source["app_error"].is_string();
        let mut leaders = rows(&source["apps"]).iter().collect::<Vec<_>>();
        if live {
            leaders.sort_by_key(|app| {
                std::cmp::Reverse(if limited {
                    num(&app["count"])
                } else {
                    total(&app["rate"])
                })
            });
        }
        let bytes_sum = leaders
            .iter()
            .fold(0u64, |sum, app| sum.saturating_add(total(app)))
            .max(1);
        let c = self.c;
        if leaders.is_empty() {
            let waiting = self.pending(if historic { "home" } else { "rank" });
            return card.child(self.muted(if !live && waiting {
                self.t("正在查询…", "Loading…")
            } else {
                self.t("暂无应用记录", "No app activity")
            }));
        }
        for (i, entry) in leaders.iter().take(5).enumerate() {
            let name = txt(&entry["name"]).to_owned();
            let mut line = row()
                .id(("top-app", i))
                .py(px(6.))
                .px(px(4.))
                .border_t_1()
                .border_color(c.rule)
                .cursor_pointer()
                .hover(move |s| s.bg(c.hover))
                .child(div().min_w_0().flex_1().child(self.app_label(&name)));
            if !limited {
                let value = |k: &str| {
                    if live {
                        rate(num(&entry["rate"][k]) as f64, self.prefs.bits)
                    } else {
                        bytes(num(&entry[k]))
                    }
                };
                line = line
                    .child(self.muted(format!("↓ {}", value("rx"))).text_color(c.rx))
                    .child(self.muted(format!("↑ {}", value("tx"))).text_color(c.tx));
            }
            let extra = if live {
                format!("{} TCP", num(&entry["count"]))
            } else {
                format!("{:.1}%", 100. * total(entry) as f64 / bytes_sum as f64)
            };
            card = card.child(line.child(self.muted(extra)).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.open_app(&name, window, cx);
                },
            )));
        }
        let note = if limited {
            self.t(
                "应用计量受限，按连接数排序。",
                "App counters unavailable. Ranked by connection count.",
            )
        } else if live {
            self.t(
                "按整机实时速度排序",
                "Ranked by current speed across all adapters",
            )
        } else if source["more"] == true {
            self.t("占比以用量前 100 项计算", "Shares use the top 100 apps")
        } else if !historic && home.rank == Rank::Chart {
            self.t("按已保存的完整分钟汇总", "Includes complete saved minutes")
        } else {
            self.t(
                "按已记录的整机用量排序",
                "Ranked by recorded usage across all adapters",
            )
        };
        card.child(self.muted(note))
    }

    fn timeline(&self, cx: &mut Context<Self>) -> Div {
        let data = &self.data;
        let c = self.c;
        let mut card = self.card().flex_1().min_w(px(270.)).gap_2().child(
            row()
                .justify_between()
                .child(self.title(self.t("最近采集事件", "Recent Events")))
                .child(self.link_button(
                    "all-events",
                    self.t("全部事件 ›", "All Events ›"),
                    cx,
                    |this, window, cx| this.go(Page::Guard, window, cx),
                )),
        );
        let mut events: Vec<_> = rows(&data["alerts"]).iter().take(4).cloned().collect();
        let away = &data["away"];
        if !away.is_null() {
            let elapsed = duration(num(&away["to"]).saturating_sub(num(&away["from"])));
            events.push(
                json!({"at":away["to"],"title":self.t("界面重新连接","Reconnected"),
                "detail":format!("{elapsed}  ·  {}",bytes(total(away))),"warn":away["partial"]}),
            );
            events.push(
                json!({"at":away["from"],"title":self.t("界面已关闭","Window closed"),
                "detail":self.t("后台继续采集","Collection continued in background")}),
            );
        }
        if num(&data["started"]) > 0 && !events.iter().any(|e| e["at"] == data["started"]) {
            events.push(json!({"at":data["started"],"title":self.t("采集已启动","Collection started"),"detail":data["mode"]}));
        }
        events.sort_by_key(|e| std::cmp::Reverse(num(&e["at"])));
        let list_len = events.len().min(4);
        for (i, e) in events.into_iter().take(4).enumerate() {
            let is_warn = e["warn"] == true;
            let dot_color = if is_warn { c.orange } else { c.accent };
            let title_color = if is_warn { c.orange } else { c.text };
            card = card.child(
                row()
                    .relative()
                    .items_start()
                    .gap(px(10.))
                    .py(px(4.))
                    .child(
                        col()
                            .items_center()
                            .gap_0()
                            .pt(px(5.))
                            .flex_shrink_0()
                            .child(div().size(px(7.)).rounded_full().bg(dot_color))
                            .when(i + 1 < list_len, |d| {
                                d.child(div().w(px(1.)).h(px(24.)).mt(px(3.)).bg(c.rule))
                            }),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                row()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(title_color)
                                            .truncate()
                                            .child(txt(&e["title"]).to_owned()),
                                    )
                                    .child(
                                        self.muted(clock(num(&e["at"]) as i64))
                                            .text_size(px(11.))
                                            .flex_shrink_0(),
                                    ),
                            )
                            .child(
                                self.muted(txt(&e["detail"]).to_owned())
                                    .text_size(px(11.5))
                                    .truncate(),
                            ),
                    ),
            );
        }
        card
    }

    pub(super) fn overview_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.update_home_queries();
        let wide = window.viewport_size().width >= px(980.);
        let (frame, _) = self.live_frame();
        let c = self.c;
        let id = &self.overview.adapter;
        let mut chart = self
            .card()
            .child(self.home_controls(frame, cx))
            .child(self.home_metrics());
        let mut footer = row()
            .flex_wrap()
            .justify_between()
            .pt(px(4.))
            .border_t_1()
            .border_color(c.rule);
        let plot_frame = |inner: Div| {
            div()
                .w_full()
                .p(px(10.))
                .rounded(px(6.))
                .bg(c.bg)
                .border_1()
                .border_color(c.border)
                .child(inner)
        };
        if self.overview.period == 0 {
            chart = chart.child(plot_frame(self.live_plot(cx)));
            let link = rows(&frame["links"])
                .iter()
                .find(|link| link["id"] == *id)
                .unwrap_or(frame);
            if !link.is_null() {
                let session = &link["session"];
                footer = footer.child(self.muted(format!(
                    "{}  ·  {}   ↓ {}   ↑ {}",
                    self.adapter_name(frame, id),
                    self.t("会话累计", "Session"),
                    bytes(num(&session["rx"])),
                    bytes(num(&session["tx"]))
                )));
            }
            if self.overview.frozen() {
                footer = footer.child(
                    self.muted(format!(
                        "{}  {}",
                        self.t("冻结于", "Paused at"),
                        clock(num(&frame["at"]) as i64)
                    ))
                    .text_color(c.orange),
                );
            } else if frame["away"]["partial"] == true {
                footer = footer.child(
                    self.muted(self.t("关窗期间存在采集缺口", "Coverage gaps while closed"))
                        .text_color(c.orange),
                );
            }
        } else {
            let result = self.home_report("home");
            if let Some((_, q)) = &self.overview.loaded {
                chart = chart.child(plot_frame(self.usage_chart(result, q, Some(id), cx)));
                let range = if self.overview.period < 0 {
                    format!(
                        "{} – {}",
                        timestamp(num(&q["start_ms"]) as i64),
                        timestamp(num(&q["end_ms"]) as i64)
                    )
                } else {
                    format!("{} – {}", txt(&q["from"]), txt(&q["to"]))
                };
                footer = footer.child(self.muted(range));
                if result["cold"] == true {
                    footer = footer.child(self.muted(format!(
                        "{}  {}",
                        self.t("冷归档分片", "Archive shards"),
                        num(&result["cold_shards"])
                    )));
                }
            } else {
                chart =
                    chart.child(self.muted(self.t("等待采集服务", "Waiting for the collector")));
            }
        }
        let split = if wide {
            row()
                .items_start()
                .gap_3()
                .child(self.ranking(cx))
                .child(self.timeline(cx))
        } else {
            col()
                .gap_3()
                .child(self.ranking(cx))
                .child(self.timeline(cx))
        };
        let main = col()
            .flex_1()
            .min_w_0()
            .gap_3()
            .child(chart.child(footer))
            .child(split);
        if wide {
            row()
                .items_start()
                .gap_3()
                .child(self.adapters(true, cx))
                .child(main)
        } else {
            col().gap_3().child(self.adapters(false, cx)).child(main)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chart_preserves_gaps_and_interface_absence() {
        let samples = vec![
            json!({"at":1000,"seq":1,"rate":{"rx":10,"tx":2},"links":[{"id":"wifi","rate":{"rx":1,"tx":8}}]}),
            json!({"at":2000,"seq":2,"rate":{"rx":9,"tx":4}}),
            json!({"at":3000,"seq":3,"gap":true}),
            json!({"at":5000,"seq":5,"rate":{"rx":8,"tx":4}}),
            json!({"at":9000,"seq":6,"rate":{"rx":6,"tx":1}}),
        ];
        let line = series(&samples, "", 0, 10_000);
        assert_eq!(line[0].value, Some((10., 2.)));
        assert!(!line[1].gap);
        assert!(line[2..].iter().all(|r| r.gap));
        assert_eq!(closest(&line, 0.48), Some(3));
        let wifi = series(&samples, "wifi", 0, 10_000);
        assert_eq!(wifi[0].value, Some((1., 8.)));
        assert_eq!(wifi[1].value, None);
        assert!(wifi[1].gap);
        assert!(closest(&[], 0.).is_none());
    }
}
