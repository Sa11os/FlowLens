//! Natural Earth 110m public-domain polygons from FlowLens, stored as
//! quantized longitude / latitude pairs in fifths of a degree.
use super::*;
use std::{cell::RefCell, sync::LazyLock};

type Rings = Vec<Vec<i16>>;
static WORLD: LazyLock<Vec<(&str, Rings)>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("world.json")).expect("embedded Natural Earth polygons")
});

// Only the bundled artwork is decoded. A GeoIP response selects a key and
// never supplies SVG markup, URLs, or file names to the image loader.
static FLAGS: LazyLock<BTreeMap<String, Arc<Image>>> = LazyLock::new(|| {
    let source: BTreeMap<String, String> =
        serde_json::from_str(include_str!("world-flags.json")).expect("embedded flag artwork");
    source
        .into_iter()
        .map(|(code, paths)| {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="32" viewBox="0 0 24 16">{paths}</svg>"#
            );
            let image = Image::from_bytes(ImageFormat::Svg, svg.into_bytes());
            (code, Arc::new(image))
        })
        .collect()
});

#[derive(Copy, Clone, PartialEq, Eq, Default)]
enum Metric {
    #[default]
    Total,
    Download,
    Upload,
    Hosts,
    Speed,
}

impl Metric {
    fn measure(self, item: &Value, live: bool) -> u64 {
        let size = if live { &item["session"] } else { item };
        match self {
            Self::Total => num(&size["rx"]).saturating_add(num(&size["tx"])),
            Self::Download => num(&size["rx"]),
            Self::Upload => num(&size["tx"]),
            Self::Hosts => 1,
            Self::Speed => num(&item["rate"]["rx"]).saturating_add(num(&item["rate"]["tx"])),
        }
    }
    fn label(self, value: u64, bits: bool) -> String {
        match self {
            Self::Hosts => format!("{value} IP"),
            Self::Speed => rate(value as f64, bits),
            _ => bytes(value),
        }
    }
}

#[derive(Default)]
struct Country {
    name: String,
    ips: Vec<Host>,
    amount: u64,
    special: bool,
}

struct Host {
    ip: String,
    detail: String,
    rx: u64,
    tx: u64,
    amount: u64,
}

struct Node {
    code: String,
    lon: f32,
    lat: f32,
    amount: u64,
    active: bool,
}

#[derive(Default)]
struct Traffic {
    groups: BTreeMap<String, Country>,
    nodes: Vec<Node>,
    public: usize,
    resolved: usize,
    special: usize,
    peak: u64,
}

fn location(info: &Value, en: bool) -> String {
    let code = txt(&info["code"]);
    let name = txt(&info[if en { "en" } else { "zh" }]);
    if name.is_empty() {
        code.into()
    } else {
        name.into()
    }
}

fn details(info: &Value) -> String {
    let region = txt(&info["region"]);
    let city = txt(&info["city"]);
    [
        region,
        if region.eq_ignore_ascii_case(city) {
            ""
        } else {
            city
        },
        txt(&info["isp"]),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" · ")
}

impl Traffic {
    fn collect(hosts: &[Value], geo: &Value, live: bool, metric: Metric, en: bool) -> Self {
        let mut scene = Self::default();
        let mut nodes = BTreeMap::new();
        for item in hosts {
            let ip = txt(&item[if live { "ip" } else { "name" }]);
            let info = &geo[ip];
            let code = txt(&info["code"]);
            let special = info["special"] == true;
            if special {
                scene.special += 1;
            } else {
                scene.public += 1;
            }
            if code.is_empty() {
                continue;
            }
            if !special {
                scene.resolved += 1;
            }
            let amount = metric.measure(item, live);
            let size = if live { &item["session"] } else { item };
            let mut detail = details(info);
            let apps = rows(&item["apps"])
                .iter()
                .take(3)
                .map(txt)
                .collect::<Vec<_>>()
                .join(", ");
            if !apps.is_empty() {
                if !detail.is_empty() {
                    detail.push_str(" · ");
                }
                detail.push_str(&apps);
            }
            let group = scene.groups.entry(code.into()).or_insert_with(|| Country {
                name: location(info, en),
                special,
                ..Default::default()
            });
            group.ips.push(Host {
                ip: ip.into(),
                detail,
                rx: num(&size["rx"]),
                tx: num(&size["tx"]),
                amount,
            });
            group.amount = group.amount.saturating_add(amount);
            if !special {
                scene.peak = scene.peak.max(group.amount);
                if let (Some(lon), Some(lat)) = (info["lon"].as_f64(), info["lat"].as_f64())
                    && (-180.0..=180.0).contains(&lon)
                    && (-90.0..=90.0).contains(&lat)
                {
                    let key = (code, (lon * 2.).round() as i32, (lat * 2.).round() as i32);
                    let node = nodes.entry(key).or_insert_with(|| Node {
                        code: code.to_owned(),
                        lon: lon as f32,
                        lat: lat as f32,
                        amount: 0,
                        active: false,
                    });
                    node.amount = node.amount.saturating_add(amount);
                    node.active |= live && Metric::Speed.measure(item, live) > 0;
                }
            }
        }
        scene.nodes = nodes.into_values().collect();
        scene.nodes.sort_by_key(|n| std::cmp::Reverse(n.amount));
        for country in scene.groups.values_mut() {
            country
                .ips
                .sort_by_key(|h| std::cmp::Reverse((h.amount, h.rx.saturating_add(h.tx))));
        }
        scene
    }

    fn country_at(&self, view: View, bounds: Bounds<Pixels>, pos: Point<Pixels>) -> String {
        let mut closest = 12.;
        let mut hit = "";
        for node in &self.nodes {
            let delta = view.project(bounds, node.lon, node.lat) - pos;
            let distance = f32::from(delta.x).hypot(f32::from(delta.y));
            if distance < closest {
                closest = distance;
                hit = &node.code;
            }
        }
        if !hit.is_empty() {
            return hit.to_owned();
        }
        let (x, y) = view.normalized(bounds, pos);
        let lon = (x * 360. - 180.) * 5.;
        let lat = (84. - y * 142.) * 5.;
        WORLD
            .iter()
            .find_map(|(code, rings)| {
                (self.groups.contains_key(*code) && rings.iter().any(|r| in_ring(r, lon, lat)))
                    .then(|| code.to_string())
            })
            .unwrap_or_default()
    }

    fn weight(&self, amount: u64) -> f32 {
        (amount as f32).ln_1p() / (self.peak.max(1) as f32).ln_1p()
    }
}

fn in_ring(ring: &[i16], x: f32, y: f32) -> bool {
    let mut inside = false;
    let mut prev = ring.len() - 2;
    for i in (0..ring.len()).step_by(2) {
        let (x1, y1) = (ring[i] as f32, ring[i + 1] as f32);
        let (x2, y2) = (ring[prev] as f32, ring[prev + 1] as f32);
        if (y1 > y) != (y2 > y) && x < (x2 - x1) * (y - y1) / (y2 - y1) + x1 {
            inside = !inside;
        }
        prev = i;
    }
    inside
}

#[derive(Copy, Clone, PartialEq)]
struct View {
    scale: f32,
    dx: f32,
    dy: f32,
}

impl Default for View {
    fn default() -> Self {
        Self {
            scale: 1.,
            dx: 0.,
            dy: 0.,
        }
    }
}

impl View {
    fn project(self, b: Bounds<Pixels>, lon: f32, lat: f32) -> Point<Pixels> {
        b.origin
            + point(
                b.size.width * ((lon + 180.) / 360. * self.scale + self.dx),
                b.size.height * ((84. - lat) / 142. * self.scale + self.dy),
            )
    }
    fn normalized(self, b: Bounds<Pixels>, pos: Point<Pixels>) -> (f32, f32) {
        let d = pos - b.origin;
        (
            (f32::from(d.x) / f32::from(b.size.width).max(1.) - self.dx) / self.scale,
            (f32::from(d.y) / f32::from(b.size.height).max(1.) - self.dy) / self.scale,
        )
    }
    fn pan(&mut self, dx: f32, dy: f32) {
        self.dx = (self.dx + dx).clamp(1. - self.scale, 0.);
        self.dy = (self.dy + dy).clamp(1. - self.scale, 0.);
    }
    fn zoom(&mut self, factor: f32, x: f32, y: f32) {
        let old = self.scale;
        self.scale = (old * factor).clamp(1., 8.);
        self.pan(x * (old - self.scale), y * (old - self.scale));
    }
}

/// Reuse tessellation when only measurements or the hovered region changed.
#[derive(Default)]
struct Land {
    key: Option<(View, Bounds<Pixels>)>,
    shapes: Vec<(&'static str, gpui::Path<Pixels>)>,
    borders: Option<gpui::Path<Pixels>>,
}

impl Land {
    fn update(&mut self, view: View, b: Bounds<Pixels>) {
        if self.key == Some((view, b)) {
            return;
        }
        self.key = Some((view, b));
        self.shapes.clear();
        let mut borders = PathBuilder::stroke(px(0.65));
        for (code, rings) in WORLD.iter() {
            let mut area = PathBuilder::fill();
            for ring in rings {
                let points = ring
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| view.project(b, p[0] as f32 / 5., p[1] as f32 / 5.))
                    .collect::<Vec<_>>();
                area.add_polygon(&points, true);
                borders.add_polygon(&points, true);
            }
            if let Ok(shape) = area.build() {
                self.shapes.push((code, shape));
            }
        }
        self.borders = borders.build().ok();
    }
}

#[derive(Default)]
pub(super) struct MapState {
    days: u32,
    metric: Metric,
    hide_arcs: bool,
    selected: String,
    hovered: String,
    view: View,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    land: Rc<RefCell<Land>>,
    drag: Option<(Point<Pixels>, View)>,
}

fn alpha(color: Rgba, a: f32) -> Rgba {
    Rgba { a, ..color }
}

struct Drawing {
    traffic: Rc<Traffic>,
    land: Rc<RefCell<Land>>,
    view: View,
    arcs: bool,
    selected: String,
    hovered: String,
    c: Colors,
}

impl Drawing {
    fn paint(self, b: Bounds<Pixels>, window: &mut Window) {
        let c = self.c;
        let scene = &self.traffic;
        let mut land = self.land.borrow_mut();
        land.update(self.view, b);
        let project = |x, y| self.view.project(b, x, y);
        let mut grid = PathBuilder::stroke(px(0.75));
        for lon in (-150..=150).step_by(30) {
            grid.move_to(project(lon as f32, -58.));
            grid.line_to(project(lon as f32, 84.));
        }
        for lat in (-30..=60).step_by(30) {
            grid.move_to(project(-180., lat as f32));
            grid.line_to(project(180., lat as f32));
        }
        if let Ok(path) = grid.build() {
            window.paint_path(path, alpha(c.muted, 0.10));
        }
        for (code, path) in &land.shapes {
            let color = if *code == self.selected || *code == self.hovered {
                c.accent
            } else if let Some(group) = scene.groups.get(*code) {
                c.card
                    .blend(alpha(c.accent, 0.23 + 0.57 * scene.weight(group.amount)))
            } else {
                c.bg.blend(alpha(c.muted, 0.23))
            };
            window.paint_path(path.clone(), color);
        }
        if let Some(path) = land.borders.clone() {
            window.paint_path(path, c.card);
        }
        // Illustrative arcs connect major traffic clusters. There is no lookup
        // of the user's public IP or location.
        if self.arcs
            && let Some(origin) = scene.nodes.first()
        {
            let a = project(origin.lon, origin.lat);
            for n in scene.nodes.iter().skip(1).take(36) {
                let z = project(n.lon, n.lat);
                let distance = f32::from(z.x - a.x).hypot(f32::from(z.y - a.y));
                if distance < 14. {
                    continue;
                }
                let mid = point(
                    (a.x + z.x) * 0.5,
                    (a.y + z.y) * 0.5 - px((distance * 0.24).min(90.)),
                );
                let mut arc = PathBuilder::stroke(px(0.75 + scene.weight(n.amount)));
                arc.move_to(a);
                arc.curve_to(z, mid);
                let strength = if self.selected.is_empty() || self.selected == n.code {
                    0.7
                } else {
                    0.12
                };
                if let Ok(path) = arc.build() {
                    window.paint_path(
                        path,
                        alpha(if n.active { c.orange } else { c.accent }, strength),
                    );
                }
            }
        }
        for n in scene.nodes.iter().rev() {
            let p = project(n.lon, n.lat);
            let core = if n.active { c.orange } else { c.accent };
            let radius = 2. + scene.weight(n.amount) * 3.5;
            let strength = if self.selected.is_empty() || self.selected == n.code {
                1.
            } else {
                0.4
            };
            for (r, color) in [
                (radius * 2., alpha(core, 0.2)),
                (radius + 1., c.card),
                (radius, core),
            ] {
                let rect = Bounds::new(p - point(px(r), px(r)), size(px(r * 2.), px(r * 2.)));
                window.paint_quad(fill(rect, alpha(color, color.a * strength)).corner_radii(px(r)));
            }
        }
    }
}

impl MapState {
    fn toggle(&mut self, code: &str) {
        self.selected = if self.selected == code {
            String::new()
        } else {
            code.into()
        };
    }
    fn zoom(&mut self, factor: f32) {
        let v = &mut self.view;
        v.zoom(factor, (0.5 - v.dx) / v.scale, (0.5 - v.dy) / v.scale);
    }
}

impl Desktop {
    fn country_mark(&self, code: &str) -> Div {
        if let Some(flag) = FLAGS.get(code) {
            div()
                .flex_shrink_0()
                .w(px(21.))
                .h(px(14.))
                .rounded_sm()
                .overflow_hidden()
                .child(img(flag.clone()).size_full())
        } else {
            div()
                .flex_shrink_0()
                .rounded_sm()
                .px_1()
                .bg(self.c.soft)
                .text_color(self.c.accent)
                .text_size(px(11.))
                .child(if code.is_empty() {
                    "IP".to_owned()
                } else {
                    code.chars().take(5).collect()
                })
        }
    }

    pub(in crate::desktop) fn geo_badge(&self, ip: &str) -> Div {
        self.country_mark(txt(&self.geo[ip]["code"]))
    }

    pub(in crate::desktop) fn open_country(
        &mut self,
        code: &str,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.analytics.map.days = 0;
        self.analytics.map.selected = code.into();
        self.go(Page::Map, win, cx);
    }

    pub(in crate::desktop) fn enter_map(&mut self) {
        let days = self.analytics.map.days;
        if days > 0 && self.connected {
            let mut q = period(days, self.analytics_time());
            q["kind"] = json!("hosts");
            self.query("map", q);
        }
    }

    fn world_map(&self, scene: Rc<Traffic>, cx: &mut Context<Self>) -> Div {
        let state = &self.analytics.map;
        let draw = Drawing {
            traffic: scene.clone(),
            land: state.land.clone(),
            view: state.view,
            arcs: !state.hide_arcs,
            selected: state.selected.clone(),
            hovered: state.hovered.clone(),
            c: self.c,
        };
        let bounds = state.bounds.clone();
        let live = scene.clone();
        let mut map = div()
            .id("world-map")
            .w_full()
            .h(px(335.))
            .overflow_hidden()
            .rounded_lg()
            .bg(self.c.bg)
            .on_scroll_wheel(cx.listener(|ui, e: &ScrollWheelEvent, _, cx| {
                let m = &mut ui.analytics.map;
                let delta = f32::from(e.delta.pixel_delta(px(16.)).y);
                let (x, y) = m.view.normalized(m.bounds.get(), e.position);
                m.view.zoom((delta / 160.).clamp(-0.35, 0.35).exp(), x, y);
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|ui, e: &MouseDownEvent, _, cx| {
                    let m = &mut ui.analytics.map;
                    m.drag = Some((e.position, m.view));
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |ui, e: &MouseMoveEvent, _, cx| {
                let m = &mut ui.analytics.map;
                let b = m.bounds.get();
                if let Some((p, v)) = m.drag {
                    let offset = e.position - p;
                    m.view = v;
                    m.view.pan(
                        f32::from(offset.x) / f32::from(b.size.width).max(1.),
                        f32::from(offset.y) / f32::from(b.size.height).max(1.),
                    );
                    m.hovered.clear();
                    cx.notify();
                } else {
                    let hit = live.country_at(m.view, b, e.position);
                    if hit != m.hovered {
                        m.hovered = hit;
                        cx.notify();
                    }
                }
            }))
            .on_hover(cx.listener(|ui, inside: &bool, _, cx| {
                if !inside && !ui.analytics.map.hovered.is_empty() {
                    ui.analytics.map.hovered.clear();
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |ui, e: &MouseUpEvent, _, cx| {
                    let m = &mut ui.analytics.map;
                    if let Some((pos, _)) = m.drag.take() {
                        let d = e.position - pos;
                        if f32::from(d.x).hypot(f32::from(d.y)) < 4. {
                            m.toggle(&scene.country_at(m.view, m.bounds.get(), e.position));
                        }
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|ui, _, _, cx| {
                    if ui.analytics.map.drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(
                canvas(
                    move |b, _, _| bounds.set(b),
                    move |b, _, win, _| draw.paint(b, win),
                )
                .size_full(),
            );
        map = if state.drag.is_some() {
            map.cursor_grabbing()
        } else if !state.hovered.is_empty() {
            map.cursor_pointer()
        } else {
            map.cursor_grab()
        };
        div().w_full().child(map)
    }

    fn map_ranking(
        &self,
        scene: &Traffic,
        ranked: &[(&String, &Country)],
        cx: &mut Context<Self>,
    ) -> Div {
        let m = &self.analytics.map;
        let c = self.c;
        let mut panel = self.card().w_full();
        let mut list = col()
            .gap_1()
            .id(SharedString::from(format!("country-{}", m.selected)))
            .h(px(355.))
            .overflow_y_scroll();
        if let Some(country) = scene.groups.get(&m.selected) {
            panel = panel.child(
                row()
                    .justify_between()
                    .child(
                        self.title(format!("{} ({})", country.name, country.ips.len()))
                            .truncate(),
                    )
                    .child(self.button(
                        "map-back",
                        self.t("返回", "Back"),
                        false,
                        cx,
                        |ui, _, _| ui.analytics.map.selected.clear(),
                    )),
            );
            for (i, h) in country.ips.iter().enumerate() {
                let ip = h.ip.clone();
                let days = m.days;
                let mut entry = col()
                    .gap_1()
                    .id(("country-ip", i))
                    .flex_shrink_0()
                    .p_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(move |s| s.bg(c.soft))
                    .on_click(cx.listener(move |ui, _, window, cx| {
                        if days == 0 {
                            ui.open_host(&ip, window, cx);
                        } else {
                            let mut q = period(days, ui.analytics_time());
                            q["kind"] = json!("hosts");
                            q["filter"] = json!(ip);
                            ui.open_usage(q, window, cx);
                        }
                    }))
                    .child(div().text_size(px(13.)).truncate().child(h.ip.clone()))
                    .child(
                        row()
                            .flex_wrap()
                            .text_size(px(12.))
                            .child(
                                div()
                                    .text_color(c.accent)
                                    .child(format!("↓ {}", bytes(h.rx))),
                            )
                            .child(
                                div()
                                    .text_color(c.green)
                                    .child(format!("↑ {}", bytes(h.tx))),
                            ),
                    );
                if !h.detail.is_empty() {
                    entry = entry.child(self.muted(h.detail.clone()).truncate());
                }
                list = list.child(entry);
            }
        } else {
            panel = panel.child(self.title(self.t("国家 / 地区排行", "Country / region ranking")));
            if ranked.is_empty() {
                list = list.child(self.muted(if m.days > 0 && self.pending("map") {
                    self.t("正在读取历史…", "Loading history…")
                } else {
                    self.t("等待公网 IP 归属地数据", "Waiting for public IP locations")
                }));
            }
            let total = ranked
                .iter()
                .map(|(_, g)| g.amount as f64)
                .sum::<f64>()
                .max(1.);
            for (i, (code, group)) in ranked.iter().copied().enumerate() {
                let key = code.clone();
                let share = group.amount as f64 * 100. / total;
                let width = group.amount as f32 / scene.peak.max(1) as f32;
                list = list.child(
                    col()
                        .gap_1()
                        .p_2()
                        .flex_shrink_0()
                        .rounded_md()
                        .id(("country", i))
                        .cursor_pointer()
                        .hover(move |s| s.bg(c.soft))
                        .on_click(cx.listener(move |ui, _, _, cx| {
                            ui.analytics.map.toggle(&key);
                            cx.notify();
                        }))
                        .child(
                            row()
                                .justify_between()
                                .text_size(px(13.))
                                .child(self.country_mark(code))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(group.name.clone()),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .child(m.metric.label(group.amount, self.prefs.bits)),
                                ),
                        )
                        .child(
                            div().w_full().h(px(4.)).rounded_full().bg(c.soft).child(
                                div()
                                    .w(relative(width))
                                    .h_full()
                                    .rounded_full()
                                    .bg(c.accent),
                            ),
                        )
                        .child(self.muted(format!("{} IP    ·    {share:.1}%", group.ips.len()))),
                );
            }
        }
        panel.child(list)
    }

    pub(in crate::desktop) fn map_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let m = &self.analytics.map;
        let c = self.c;
        let live = m.days == 0;
        let report = self.result("map");
        let input = if live {
            &self.data["hosts"]
        } else {
            &report["hosts"]
        };
        let scene = Rc::new(Traffic::collect(
            rows(input),
            &self.geo,
            live,
            m.metric,
            self.en,
        ));
        let mut ranked = scene
            .groups
            .iter()
            .filter(|(_, g)| !g.special)
            .collect::<Vec<_>>();
        ranked.sort_by_key(|(_, group)| std::cmp::Reverse((group.amount, group.ips.len())));
        let mut controls = self.segments();
        for (days, label) in [
            (0, self.t("实时会话", "Live Session")),
            (1, self.t("今天", "Today")),
            (7, self.t("近 7 天", "7d")),
            (30, self.t("近 30 天", "30d")),
        ] {
            controls = controls.child(self.seg_button(
                format!("period-{days}"),
                label,
                m.days == days,
                cx,
                move |ui, _, _| {
                    let m = &mut ui.analytics.map;
                    m.days = days;
                    m.selected.clear();
                    m.hovered.clear();
                    if days != 0 && m.metric == Metric::Speed {
                        m.metric = Metric::Total;
                    }
                    ui.enter_map();
                },
            ));
        }
        let mut metrics = self.segments();
        for (metric, label) in [
            (Metric::Total, self.t("总流量", "Total")),
            (Metric::Download, self.t("下载", "Download")),
            (Metric::Upload, self.t("上传", "Upload")),
            (Metric::Hosts, self.t("IP 数量", "IPs")),
            (Metric::Speed, self.t("实时速度", "Speed")),
        ] {
            if live || metric != Metric::Speed {
                metrics = metrics.child(self.seg_button(
                    format!("metric-{label}"),
                    label,
                    metric == m.metric,
                    cx,
                    move |ui, _, _| ui.analytics.map.metric = metric,
                ));
            }
        }
        let wide = window.viewport_size().width >= px(980.);
        let v1 = self.vital_card(
            c.accent,
            self.t("国家 / 地区", "Countries / Regions"),
            ranked.len().to_string(),
            c.text,
            self.t("已解析公网目的地", "Resolved public destinations"),
        );
        let v2 = self.vital_card(
            c.rx,
            self.t("已定位公网 IP", "Resolved Public IPs"),
            format!("{} / {}", scene.resolved, scene.public),
            c.rx,
            self.t("已定位 / 总公网 IP", "Located / total public IPs"),
        );
        let v3 = self.vital_card(
            c.tx,
            self.t("主要访问地区", "Top Destination"),
            ranked
                .first()
                .map(|(_, g)| g.name.clone())
                .unwrap_or_else(|| "—".into()),
            c.text,
            self.t("流量占比最高", "Highest traffic share"),
        );
        let v4 = self.vital_card(
            c.green,
            self.t("内网 / 代理 IP", "LAN / Proxy IPs"),
            scene.special.to_string(),
            c.text,
            self.t("本地与虚拟隧道地址", "Local & virtual tunnel addresses"),
        );
        let stats = if wide {
            row().gap_3().child(v1).child(v2).child(v3).child(v4)
        } else {
            col()
                .gap_2()
                .child(row().gap_2().child(v1).child(v2))
                .child(row().gap_2().child(v3).child(v4))
        };
        let toolbar = row()
            .flex_wrap()
            .child(self.button(
                "map-arcs",
                self.t("连接飞线", "Arcs"),
                !m.hide_arcs,
                cx,
                |ui, _, _| ui.analytics.map.hide_arcs ^= true,
            ))
            .child(self.button("map-minus", "−", false, cx, |ui, _, _| {
                ui.analytics.map.zoom(1. / 1.4)
            }))
            .child(self.muted(format!("{:.0}%", m.view.scale * 100.)))
            .child(self.button("map-plus", "+", false, cx, |ui, _, _| {
                ui.analytics.map.zoom(1.4)
            }))
            .child(self.button(
                "map-reset",
                self.t("重置", "Reset"),
                false,
                cx,
                |ui, _, _| ui.analytics.map.view = View::default(),
            ))
            .child(self.button(
                "map-geo",
                self.t("配置 GeoIP", "GeoIP settings"),
                false,
                cx,
                Self::open_geo_settings,
            ));
        let tip = if let Some(g) = scene.groups.get(&m.hovered) {
            format!(
                "{}   ·   {} IP   ·   {}",
                g.name,
                g.ips.len(),
                m.metric.label(g.amount, self.prefs.bits)
            )
        } else {
            self.t(
                "滚轮缩放，拖动平移，点击地区查看 IP",
                "Scroll to zoom, drag to pan, click a region to see IPs",
            )
            .to_owned()
        };
        let mut map = self
            .card()
            .min_w_0()
            .child(toolbar)
            .child(self.world_map(scene.clone(), cx))
            .child(
                row()
                    .flex_wrap()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c.orange)
                            .child(self.t("● 活跃传输", "● Active transfer")),
                    )
                    .child(self.muted(tip)),
            );
        if scene.special > 0 {
            let mut local = row().flex_wrap();
            for (code, group) in scene.groups.iter().filter(|(_, g)| g.special) {
                let key = code.clone();
                local = local.child(self.button(
                    format!("special-{code}"),
                    format!("{}  {}", group.name, group.ips.len()),
                    code == &m.selected,
                    cx,
                    move |ui, _, _| ui.analytics.map.toggle(&key),
                ));
            }
            map = map.child(local);
        }
        let side = self.map_ranking(&scene, &ranked, cx);
        let layout = if window.viewport_size().width >= px(980.) {
            row()
                .items_start()
                .gap_3()
                .child(map.flex_1())
                .child(div().w(px(300.)).flex_shrink_0().child(side))
        } else {
            col().gap_3().child(map).child(side)
        };
        let mut page = col()
            .gap_3()
            .child(
                row()
                    .flex_wrap()
                    .justify_between()
                    .child(self.page_title(self.t("访问地图", "World Map")))
                    .child(row().flex_wrap().gap_2().child(controls).child(metrics)),
            )
            .child(stats);
        if !live && report["more"] == true {
            page = page.child(self.muted(self.t(
                "地图展示该时段流量前 100 个远端 IP，完整列表见用量分析。",
                "Showing the 100 busiest IPs. See Usage for the complete list.",
            )));
        }
        page.child(layout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Bounds<Pixels> {
        Bounds::new(point(px(20.), px(60.)), size(px(680.), px(340.)))
    }

    #[test]
    fn map_assets_parse_and_hit_testing_survives_zoom_and_pan() {
        assert_eq!(WORLD.len(), 174);
        assert!(FLAGS.contains_key("US") && FLAGS.contains_key("CN"));
        assert!(
            WORLD
                .iter()
                .all(|(_, rings)| rings.iter().all(|r| r.len() >= 6 && r.len() % 2 == 0))
        );
        let mut scene = Traffic::default();
        scene.groups.insert("US".into(), Country::default());
        let mut view = View::default();
        let pos = view.project(frame(), -100., 39.);
        assert_eq!(scene.country_at(view, frame(), pos), "US");
        let (u, v) = view.normalized(frame(), pos);
        view.zoom(2., u, v);
        let p = view.project(frame(), -100., 39.);
        assert!((p.x - pos.x).abs() < px(0.1) && (p.y - pos.y).abs() < px(0.1));
        assert_eq!(scene.country_at(view, frame(), p), "US");
        view.pan(-500., 500.);
        assert_eq!((view.dx, view.dy), (-1., 0.));
        view.zoom(0.1, 0.5, 0.5);
        assert_eq!((view.scale, view.dx, view.dy), (1., 0., 0.));
        let mut land = Land::default();
        land.update(view, frame());
        assert_eq!(land.shapes.len(), WORLD.len());
        assert!(land.borders.is_some());
    }

    #[test]
    fn metric_separates_local_and_pending_hosts_and_groups_nearby_nodes() {
        let hosts = json!([
            {"ip":"1","session":{"rx":90,"tx":15},"rate":{"rx":10,"tx":3}},
            {"ip":"2","session":{"rx":10,"tx":2}},
            {"ip":"3","session":{"rx":1000}},
            {"ip":"4","session":{"rx":55}}
        ]);
        let info = json!({
            "1":{"code":"CN","zh":"中国","lat":31.1,"lon":121.2},
            "2":{"code":"CN","zh":"中国","lat":31.0,"lon":121.1},
            "3":{"code":"LAN","special":true}
        });
        let scene = Traffic::collect(rows(&hosts), &info, true, Metric::Total, false);
        assert_eq!((scene.public, scene.resolved, scene.special), (3, 2, 1));
        assert_eq!(scene.groups["CN"].amount, 117);
        assert_eq!(scene.peak, 117);
        assert_eq!(scene.nodes.len(), 1);
        assert!(scene.nodes[0].active);
        assert_eq!(Metric::Speed.measure(&hosts[0], true), 13);
        let historic = json!([{"name":"2","rx":13,"tx":8}]);
        let by_host = Traffic::collect(rows(&historic), &info, false, Metric::Upload, true);
        assert_eq!(by_host.groups["CN"].amount, 8);
        assert_eq!(by_host.nodes.len(), 1);
    }
}
