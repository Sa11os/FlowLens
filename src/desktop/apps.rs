//! Live applications, remote hosts and established TCP connections.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

const PAGE_SIZE: usize = 14;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum View {
    #[default]
    Apps,
    Hosts,
    Sockets,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Name,
    Download,
    Upload,
    Received,
    Sent,
    Count,
    Pid,
    Local,
    Remote,
}

impl Field {
    fn is_metric(self) -> bool {
        matches!(
            self,
            Self::Download | Self::Upload | Self::Received | Self::Sent
        )
    }
    fn value(self, record: &Value) -> u64 {
        num(match self {
            Self::Download => &record["rate"]["rx"],
            Self::Upload => &record["rate"]["tx"],
            Self::Received => &record["session"]["rx"],
            Self::Sent => &record["session"]["tx"],
            Self::Count => &record["count"],
            Self::Pid => &record["pid"],
            _ => &Value::Null,
        })
    }
}

#[derive(Clone, Copy)]
struct Sort {
    field: Field,
    desc: bool,
}

impl Sort {
    fn new(field: Field) -> Self {
        Self {
            field,
            desc: field.is_metric() || field == Field::Count,
        }
    }
    fn next(self, field: Field) -> Self {
        if self.field == field {
            Self {
                field,
                desc: !self.desc,
            }
        } else {
            Self::new(field)
        }
    }
}

struct Item<'a> {
    record: &'a Value,
    name: String,
}

fn remote_ip(conn: &Value) -> String {
    txt(&conn["remote"])
        .parse::<SocketAddr>()
        .map(|addr| addr.ip().to_canonical().to_string())
        .unwrap_or_default()
}

fn search_geo(geo: &Value, term: &str) -> bool {
    ["zh", "en", "code", "region", "city", "isp"]
        .iter()
        .any(|&field| txt(&geo[field]).to_lowercase().contains(term))
}

fn matching<'a>(
    data: &'a Value,
    geo: &Value,
    view: View,
    search: &str,
    sort: Sort,
) -> Vec<Item<'a>> {
    let term = search.trim().to_lowercase();
    let contains = |v: &Value| txt(v).to_lowercase().contains(&term);
    let apps = rows(&data["apps"]);
    let sockets = rows(&data["connections"]);
    let socket_matches = |s: &Value| {
        term.is_empty()
            || contains(&s["local"])
            || contains(&s["remote"])
            || search_geo(&geo[remote_ip(s)], &term)
    };
    let mut items: Vec<Item<'_>> = match view {
        View::Apps => {
            let pids: HashSet<_> = sockets
                .iter()
                .filter(|s| !term.is_empty() && socket_matches(s))
                .map(|s| num(&s["pid"]))
                .collect();
            apps.iter()
                .filter(|a| {
                    term.is_empty()
                        || contains(&a["name"])
                        || rows(&a["paths"]).iter().any(contains)
                        || rows(&a["pids"])
                            .iter()
                            .any(|p| pids.contains(&num(p)) || p.to_string().contains(&term))
                })
                .map(|record| Item {
                    record,
                    name: txt(&record["name"]).to_owned(),
                })
                .collect()
        }
        View::Hosts => rows(&data["hosts"])
            .iter()
            .filter(|h| {
                term.is_empty()
                    || contains(&h["ip"])
                    || rows(&h["apps"]).iter().any(contains)
                    || search_geo(&geo[txt(&h["ip"])], &term)
            })
            .map(|record| Item {
                record,
                name: txt(&record["ip"]).to_owned(),
            })
            .collect(),
        View::Sockets => {
            let names: HashMap<_, _> = apps
                .iter()
                .flat_map(|app| {
                    rows(&app["pids"])
                        .iter()
                        .map(move |pid| (num(pid), txt(&app["name"])))
                })
                .collect();
            sockets
                .iter()
                .filter_map(|record| {
                    let pid = num(&record["pid"]);
                    let name = names
                        .get(&pid)
                        .map_or_else(|| format!("PID {pid}"), |s| (*s).to_owned());
                    (socket_matches(record)
                        || name.to_lowercase().contains(&term)
                        || pid.to_string().contains(&term))
                    .then_some(Item { record, name })
                })
                .collect()
        }
    };
    let ordered = |item: &Item<'_>| {
        let r = item.record;
        match sort.field {
            Field::Local | Field::Remote => {
                let endpoint = if sort.field == Field::Local {
                    "local"
                } else {
                    "remote"
                };
                (txt(&r[endpoint]).parse::<SocketAddr>().ok(), None, 0, 0, 0)
            }
            Field::Name if view == View::Hosts => (None, item.name.parse::<IpAddr>().ok(), 0, 0, 0),
            field => {
                let secondary = match field {
                    Field::Download => Field::Upload.value(r),
                    Field::Upload => Field::Download.value(r),
                    Field::Sent => Field::Received.value(r),
                    Field::Received => Field::Sent.value(r),
                    Field::Count => Field::Download
                        .value(r)
                        .saturating_add(Field::Upload.value(r)),
                    _ => 0,
                };
                (
                    None,
                    None,
                    field.value(r),
                    secondary,
                    if field.is_metric() {
                        num(&r["count"])
                    } else {
                        0
                    },
                )
            }
        }
    };
    if sort.field == Field::Name && view != View::Hosts {
        items.sort_by_cached_key(|item| item.name.to_lowercase());
    } else {
        items.sort_by_cached_key(ordered);
    }
    if sort.desc {
        items.reverse();
    }
    items
}

pub(super) struct Apps {
    mode: View,
    sort: [Sort; 3],
    page: usize,
    search: String,
    detail: Option<(View, String)>,
    icons: HashMap<String, Arc<Image>>,
}

impl Default for Apps {
    fn default() -> Self {
        Self {
            mode: View::Apps,
            sort: [
                Sort::new(Field::Download),
                Sort::new(Field::Download),
                Sort::new(Field::Name),
            ],
            page: 0,
            search: String::new(),
            detail: None,
            icons: HashMap::new(),
        }
    }
}

impl Apps {
    pub(super) fn update_icons(&mut self, delta: &Value) {
        // Only the local extractor's bounded PNG payloads can reach GPUI's decoder.
        if let Some(data) = delta.as_object() {
            self.icons = data
                .iter()
                .take(128)
                .filter_map(|(name, value)| {
                    let encoded = txt(value).strip_prefix("data:image/png;base64,")?;
                    if encoded.len() > 5464 {
                        return None;
                    }
                    let png = STANDARD.decode(encoded).ok()?;
                    if png.len() > 4096 || !png.starts_with(b"\x89PNG\r\n\x1a\n") {
                        return None;
                    }
                    Some((
                        name.clone(),
                        Arc::new(Image::from_bytes(ImageFormat::Png, png)),
                    ))
                })
                .collect();
        }
    }
}

impl Apps {
    pub(super) fn close_detail(&mut self) {
        self.detail = None;
    }
}

impl Desktop {
    pub(super) fn app_label(&self, name: &str) -> Div {
        let mut icon = div().size(px(23.)).flex_shrink_0();
        if let Some(image) = self.apps.icons.get(&name.to_lowercase()) {
            icon = icon.child(img(image.clone()).size_full());
        } else {
            let colors = [0x2463cc, 0x087e70, 0xab571d, 0x7654c5, 0x246f8f];
            let index = name.bytes().fold(0usize, |sum, byte| sum + byte as usize);
            icon = icon
                .rounded_md()
                .bg(rgb(colors[index % colors.len()]))
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(0xffffff))
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(
                    name.chars()
                        .next()
                        .unwrap_or('?')
                        .to_uppercase()
                        .to_string(),
                );
        }
        row()
            .min_w_0()
            .child(icon)
            .child(div().flex_1().min_w_0().truncate().child(name.to_owned()))
    }

    pub(super) fn set_apps_mode(&mut self, mode: &str) {
        self.apps.mode = match mode {
            "hosts" => View::Hosts,
            "sockets" => View::Sockets,
            _ => View::Apps,
        };
        self.apps.page = 0;
        self.apps.close_detail();
    }

    pub(super) fn open_app(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.go(Page::Apps, window, cx);
        self.apps.detail = Some((View::Apps, name.to_string()));
    }

    pub(super) fn open_host(&mut self, ip: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Apps {
            self.set_apps_mode("hosts");
        }
        self.go(Page::Apps, window, cx);
        self.apps.detail = Some((View::Hosts, ip.to_string()));
    }

    pub(super) fn location(&self, ip: &str) -> String {
        let info = &self.geo[ip];
        let mut parts = vec![];
        for field in [self.t("zh", "en"), "region", "city", "isp"] {
            let label = txt(&info[field]);
            if !label.is_empty() && !parts.contains(&label) {
                parts.push(label);
            }
        }
        parts.join(" · ")
    }

    pub(super) fn rule_line(
        &self,
        index: usize,
        path: &str,
        blocked: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let action = if blocked {
            self.t("解除阻止", "Unblock")
        } else {
            self.t("阻止出站", "Block outbound")
        };
        let label = format!("{action} · {path}");
        let cmd = format!("rule:{}", json!([path, !blocked]));
        let mut line = row()
            .w_full()
            .child(div().flex_1().min_w_0().child(path.to_owned()));
        if self.connected {
            line = line.child(
                self.button(
                    format!("rule-{index}"),
                    action,
                    false,
                    cx,
                    move |this, _, _| {
                        this.confirm(label.clone(), cmd.clone());
                    },
                )
                .text_color(if blocked { self.c.accent } else { self.c.red }),
            );
        }
        line
    }

    fn app_detail(&self, view: View, name: &str, cx: &mut Context<Self>) -> Div {
        let host = view == View::Hosts;
        let (list, key) = if host {
            ("hosts", "ip")
        } else {
            ("apps", "name")
        };
        let data = &self.data;
        let entry = rows(&data[list])
            .iter()
            .find(|a| a[key] == name)
            .unwrap_or(&Value::Null);
        let mut card = self.card().child(
            row()
                .justify_between()
                .child(self.title(name.to_owned()))
                .child(self.button(
                    "detail-back",
                    self.t("返回列表", "Back to list"),
                    false,
                    cx,
                    |this, _, _| this.apps.close_detail(),
                )),
        );
        let target = name.to_owned();
        let query = super::analytics::period(30, num(&data["at"]) as i64);
        let mut actions = row().flex_wrap().child(self.button(
            "detail-history",
            self.t("近 30 天用量", "30-day usage"),
            false,
            cx,
            move |this, window, cx| {
                let mut q = query.clone();
                q["filter"] = json!(target);
                q["kind"] = json!(if host { "hosts" } else { "usage" });
                this.open_usage(q, window, cx);
            },
        ));
        let target = name.to_owned();
        actions = actions.child(self.button(
            "detail-sockets",
            self.t("筛选 TCP 连接", "Filter connections"),
            false,
            cx,
            move |this, window, cx| {
                this.set_apps_mode("sockets");
                this.set_value("app-search", target.clone(), window, cx);
            },
        ));
        if host {
            let geo = &self.geo[name];
            if let Some(code) = geo["code"].as_str().filter(|_| geo["special"] != true) {
                let code = code.to_owned();
                actions = actions.child(self.button(
                    "detail-country",
                    self.t("在地图查看", "Show on map"),
                    false,
                    cx,
                    move |this, window, cx| this.open_country(&code, window, cx),
                ));
            }
            let mut loc = self.location(name);
            if let (Some(lat), Some(lon)) = (geo["lat"].as_f64(), geo["lon"].as_f64()) {
                loc.push_str(&format!("   {lat:.3}, {lon:.3}"));
            }
            if !loc.is_empty() {
                card = card.child(loc);
            }
        }
        card = card.child(actions);
        if entry.is_null() {
            return card.child(self.muted(self.t(
                "当前采样中暂无该记录，可查询历史用量。",
                "No current record. Historical usage remains available.",
            )));
        }
        let pids = rows(&entry["pids"]);
        if self.data["app_error"].is_null() {
            let metric = |key: &str| {
                format!(
                    "{}   /   {}",
                    rate(num(&entry["rate"][key]) as f64, self.prefs.bits),
                    bytes(num(&entry["session"][key]))
                )
            };
            card = card.child(
                row()
                    .flex_wrap()
                    .child(self.muted(self.t("速度 / 会话累计", "Rate / session total")))
                    .child(
                        div()
                            .text_color(self.c.rx)
                            .child(format!("↓ {}", metric("rx"))),
                    )
                    .child(
                        div()
                            .text_color(self.c.tx)
                            .child(format!("↑ {}", metric("tx"))),
                    ),
            );
        }
        if host {
            let mut related = row()
                .flex_wrap()
                .child(self.muted(self.t("关联应用", "Applications")));
            for (idx, app) in rows(&entry["apps"]).iter().enumerate() {
                let app = txt(app).to_owned();
                related = related.child(self.button(
                    format!("related-{idx}"),
                    app.clone(),
                    false,
                    cx,
                    move |this, window, cx| this.open_app(&app, window, cx),
                ));
            }
            card = card
                .child(self.muted(format!(
                    "{}   {}",
                    self.t("最近活跃", "Last active"),
                    timestamp(num(&entry["last_at"]) as i64)
                )))
                .child(related);
        } else {
            let pid_list = pids
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            if !pid_list.is_empty() {
                card = card.child(self.muted(format!("PID  {pid_list}")));
            }
            let paths = rows(&entry["paths"]);
            if paths.is_empty() {
                card = card.child(self.muted(self.t(
                    "等待可读取的进程路径",
                    "Waiting for an accessible process path",
                )));
            } else if let Some(err) = data["rule_error"].as_str() {
                card = card.child(self.muted(err.to_owned()));
            } else {
                for (index, path) in paths.iter().map(txt).enumerate() {
                    let blocked = rows(&data["blocked"])
                        .iter()
                        .map(txt)
                        .find(|p| p.eq_ignore_ascii_case(path));
                    card = card.child(self.rule_line(
                        index,
                        blocked.unwrap_or(path),
                        blocked.is_some(),
                        cx,
                    ));
                }
                card = card.child(self.muted(self.t("防火墙更改需要管理员权限，持久规则可在事件与防护页解除。",
                    "Firewall changes require elevation. Remove persistent rules in Events & protection.")));
            }
        }
        let connections: Vec<_> = rows(&data["connections"])
            .iter()
            .filter(|s| {
                if host {
                    remote_ip(s) == name
                } else {
                    pids.contains(&s["pid"])
                }
            })
            .collect();
        card = card.child(self.title(format!("TCP  ·  {}", connections.len())));
        for s in connections.iter().take(12) {
            card = card.child(
                row()
                    .flex_wrap()
                    .child(self.muted(format!("PID {}", s["pid"])))
                    .child(txt(&s["local"]).to_owned())
                    .child(self.muted("↔"))
                    .child(txt(&s["remote"]).to_owned()),
            );
        }
        card
    }

    fn traffic_line(&self, item: &Item<'_>, mode: View, cx: &mut Context<Self>) -> Stateful<Div> {
        let r = item.record;
        let c = self.c;
        let name = item.name.clone();
        let id = if mode == View::Sockets {
            format!(
                "tcp-{}-{}-{}",
                num(&r["pid"]),
                txt(&r["local"]),
                txt(&r["remote"])
            )
        } else {
            format!("item-{name}")
        };
        let mut line = row()
            .id(SharedString::from(id))
            .gap_0()
            .py_2()
            .border_t_1()
            .border_color(c.border)
            .cursor_pointer()
            .hover(move |s| s.bg(c.soft))
            .on_click(cx.listener(move |this, _, window, cx| {
                if mode == View::Hosts {
                    this.open_host(&name, window, cx);
                } else {
                    this.open_app(&name, window, cx);
                }
                cx.notify();
            }));
        let column = |width: f32| div().w(relative(width)).min_w_0().px_1().truncate();
        if mode == View::Sockets {
            let location = self.location(&remote_ip(r));
            let mut remote = col()
                .gap_0()
                .w(relative(0.35))
                .min_w_0()
                .px_1()
                .child(div().truncate().child(txt(&r["remote"]).to_owned()));
            if !location.is_empty() {
                remote = remote.child(self.muted(location).truncate());
            }
            return line
                .child(column(0.23).child(self.app_label(&item.name)))
                .child(column(0.1).child(r["pid"].to_string()))
                .child(column(0.32).child(txt(&r["local"]).to_owned()))
                .child(remote);
        }
        line = if mode == View::Hosts {
            let location = self.location(&item.name);
            let apps = rows(&r["apps"])
                .iter()
                .map(txt)
                .collect::<Vec<_>>()
                .join(", ");
            let sub = [location, apps]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            line.child(
                col()
                    .gap_0()
                    .w(relative(0.31))
                    .min_w_0()
                    .px_1()
                    .child(div().truncate().child(item.name.clone()))
                    .child(self.muted(sub).truncate()),
            )
        } else {
            line.child(column(0.31).child(self.app_label(&item.name)))
        };
        for (idx, field) in [Field::Download, Field::Upload, Field::Received, Field::Sent]
            .into_iter()
            .enumerate()
        {
            let n = field.value(r);
            let color = if idx % 2 == 0 { c.rx } else { c.tx };
            let mut cell = column(0.145).text_right().text_color(color);
            let label = if self.data["app_error"].is_string() {
                "—".to_owned()
            } else if idx < 2 {
                if n >= 16384 {
                    let mut heat = color;
                    heat.a = 0.08 + ((n as f32 / 16384.).log10() * 0.08).min(0.24);
                    cell = cell.bg(heat).rounded_sm();
                }
                rate(n as f64, self.prefs.bits)
            } else {
                bytes(n)
            };
            line = line.child(cell.child(label));
        }
        line.child(
            column(0.11)
                .text_right()
                .child(num(&r["count"]).to_string()),
        )
    }

    pub(super) fn apps_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if let Some((view, name)) = &self.apps.detail {
            return self.app_detail(*view, name, cx);
        }
        let search = self.input(
            "app-search",
            "",
            self.t(
                "应用、路径、PID、IP 或地区",
                "Name, path, PID, IP or country",
            ),
            false,
            window,
            cx,
        );
        let term = self.value("app-search", cx);
        if self.apps.search != term {
            self.apps.search = term;
            self.apps.page = 0;
        }
        let view = self.apps.mode;
        let data = &self.data;
        let mut sort = self.apps.sort[view as usize];
        let limited = data["app_error"].is_string();
        if limited && sort.field.is_metric() {
            sort.field = Field::Count;
        }
        let items = matching(data, &self.geo, view, &self.apps.search, sort);
        let pages = items.len().div_ceil(PAGE_SIZE).max(1);
        self.apps.page = self.apps.page.min(pages - 1);
        let page = self.apps.page;
        let mut tabs = self.segments();
        for (mode, key, title, list) in [
            (View::Apps, "apps", self.t("活跃应用", "Apps"), "apps"),
            (View::Hosts, "hosts", self.t("远端 IP", "Hosts"), "hosts"),
            (
                View::Sockets,
                "sockets",
                self.t("TCP 连接", "TCP"),
                "connections",
            ),
        ] {
            let label = format!("{title} {}", rows(&data[list]).len());
            tabs = tabs.child(self.seg_button(
                format!("tab-{key}"),
                label,
                view == mode,
                cx,
                move |this, _, _| this.set_apps_mode(key),
            ));
        }
        let mut table = self.card().gap_0().p_0().overflow_hidden().child(
            row()
                .flex_wrap()
                .justify_between()
                .px(px(16.))
                .py(px(10.))
                .gap_3()
                .child(tabs)
                .child(div().flex_1().min_w(px(180.)).max_w(px(340.)).child(search))
                .child(self.button(
                    "resmon",
                    self.t("资源监视器", "Resource Monitor"),
                    false,
                    cx,
                    |this, _, _| this.send("monitor"),
                )),
        );
        for err in [data["tcp_error"].as_str(), data["app_error"].as_str()]
            .into_iter()
            .flatten()
        {
            table = table.child(
                div()
                    .px(px(16.))
                    .py(px(6.))
                    .text_size(px(12.))
                    .text_color(self.c.orange)
                    .child(err.to_owned()),
            );
        }
        let mut header = row()
            .gap_0()
            .h(px(32.))
            .px(px(12.))
            .bg(self.c.layer)
            .border_y_1()
            .border_color(self.c.border)
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(self.c.muted);
        let columns = if view == View::Sockets {
            vec![
                (Field::Name, self.t("应用", "App"), 0.23),
                (Field::Pid, "PID", 0.1),
                (Field::Local, self.t("本地地址", "Local"), 0.32),
                (Field::Remote, self.t("远端地址", "Remote"), 0.35),
            ]
        } else {
            vec![
                (
                    Field::Name,
                    if view == View::Apps {
                        self.t("应用", "App")
                    } else {
                        self.t("远端 IP", "Remote IP")
                    },
                    0.31,
                ),
                (Field::Download, self.t("下载速度", "Down"), 0.145),
                (Field::Upload, self.t("上传速度", "Up"), 0.145),
                (Field::Received, self.t("累计下载", "Received"), 0.145),
                (Field::Sent, self.t("累计上传", "Sent"), 0.145),
                (Field::Count, self.t("连接", "TCP"), 0.11),
            ]
        };
        for (i, (field, label, width)) in columns.into_iter().enumerate() {
            let mut cell = div().id(("sort", i)).w(relative(width)).px_1().truncate();
            if view != View::Sockets && field != Field::Name {
                cell = cell.text_right();
            }
            let mut label = label.to_owned();
            if field == sort.field {
                label.push_str(if sort.desc { " ↓" } else { " ↑" });
                cell = cell
                    .text_color(self.c.accent)
                    .font_weight(FontWeight::SEMIBOLD);
            }
            if !limited || !field.is_metric() {
                let accent = self.c.accent;
                cell = cell
                    .cursor_pointer()
                    .hover(move |s| s.text_color(accent))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apps.sort[view as usize] = sort.next(field);
                        this.apps.page = 0;
                        cx.notify();
                    }));
            }
            header = header.child(cell.child(label));
        }
        table = table.child(header);
        let mut body = col().gap_0().px(px(12.)).text_size(px(12.5));
        if items.is_empty() {
            body = body.child(row().justify_center().min_h(px(92.)).child(self.muted(
                if self.apps.search.trim().is_empty() {
                    self.t("等待网络活动", "Waiting for network activity")
                } else {
                    self.t("暂无匹配结果", "No matches")
                },
            )));
        }
        for item in items.iter().skip(page * PAGE_SIZE).take(PAGE_SIZE) {
            body = body.child(self.traffic_line(item, view, cx));
        }
        let mut pager_btns = row().gap(px(6.));
        if page > 0 {
            pager_btns = pager_btns.child(self.button(
                "apps-prev",
                self.t("上一页", "Prev"),
                false,
                cx,
                |this, _, _| this.apps.page = this.apps.page.saturating_sub(1),
            ));
        }
        if page + 1 < pages {
            pager_btns = pager_btns.child(self.button(
                "apps-next",
                self.t("下一页", "Next"),
                false,
                cx,
                |this, _, _| this.apps.page += 1,
            ));
        }
        let pager = row()
            .justify_between()
            .px(px(16.))
            .py(px(8.))
            .border_t_1()
            .border_color(self.c.rule)
            .child(self.muted(format!("{}  ·  {} / {}", items.len(), page + 1, pages)))
            .child(pager_btns);
        let speed = |key: &str| {
            if self.connected && data["network_error"].is_null() && !rows(&data["links"]).is_empty()
            {
                rate(num(&data["rate"][key]) as f64, self.prefs.bits)
            } else {
                "—".into()
            }
        };
        let wide = window.viewport_size().width >= px(980.);
        let v_rx = self.vital_card(
            self.c.rx,
            self.t("实时下载", "Download"),
            speed("rx"),
            self.c.rx,
            self.t("整机下载速度", "Machine download rate"),
        );
        let v_tx = self.vital_card(
            self.c.tx,
            self.t("实时上传", "Upload"),
            speed("tx"),
            self.c.tx,
            self.t("整机上传速度", "Machine upload rate"),
        );
        let v_apps = self.vital_card(
            self.c.accent,
            self.t("活跃应用", "Active Apps"),
            rows(&data["apps"]).len().to_string(),
            self.c.text,
            self.t("按程序名聚合", "Grouped by executable"),
        );
        let v_hosts = self.vital_card(
            self.c.green,
            self.t("远端 IP · 连接", "Remote IPs"),
            rows(&data["hosts"]).len().to_string(),
            self.c.text,
            if self.en {
                format!("{} established TCP", rows(&data["connections"]).len())
            } else {
                format!("TCP 已建立 {} 条", rows(&data["connections"]).len())
            },
        );
        let vitals = if wide {
            row()
                .gap_3()
                .child(v_rx)
                .child(v_tx)
                .child(v_apps)
                .child(v_hosts)
        } else {
            col()
                .gap_2()
                .child(row().gap_2().child(v_rx).child(v_tx))
                .child(row().gap_2().child(v_apps).child(v_hosts))
        };
        col()
            .gap_3()
            .child(vitals)
            .child(table.child(body).child(pager))
            .child(self.muted(self.t(
                "显示已建立的 IPv4 / IPv6 TCP 连接及按远端 IP 聚合的下载/上传流量，已过滤本机回环。应用与远端 IP 累计值均从服务启动时算起，含 TCP 与 UDP 收发量。",
                "Shows established IPv4/IPv6 TCP connections and per-remote-IP traffic (loopback excluded). Session totals include TCP and UDP since collector startup.",
            )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_sorts_numeric_addresses_and_toggles_direction() {
        let data = json!({"hosts":[{"ip":"10.0.0.19","count":2},{"ip":"10.0.0.5","count":1}]});
        let order = Sort::new(Field::Name);
        assert_eq!(
            matching(&data, &Value::Null, View::Hosts, "", order)[0].name,
            "10.0.0.5"
        );
        assert_eq!(
            matching(
                &data,
                &Value::Null,
                View::Hosts,
                "",
                order.next(Field::Name)
            )[0]
            .name,
            "10.0.0.19"
        );
        let by_count = order.next(Field::Count);
        assert!(by_count.desc);
        assert!(!by_count.next(Field::Count).desc);
    }
    #[test]
    fn socket_search_links_ipv4_mapped_ipv6_geo_and_process() {
        let data = json!({"apps":[{"name":"Browser.exe","pids":[17]}],"connections":[
            {"pid":17,"remote":"[::ffff:203.0.113.2]:443"},{"pid":23,"remote":"[2001:db8::1]:80"}]});
        let geo = json!({"203.0.113.2":{"city":"Vienna"}});
        for mode in [View::Apps, View::Sockets] {
            let list = matching(&data, &geo, mode, "vienna", Sort::new(Field::Name));
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].name, "Browser.exe");
        }
    }
}
