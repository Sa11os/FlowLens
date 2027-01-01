use super::*;

#[derive(Clone, Copy)]
pub(super) struct Colors {
    pub bg: Rgba,
    pub card: Rgba,
    pub card_solid: Rgba,
    pub layer: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub faint: Rgba,
    pub border: Rgba,
    pub border_strong: Rgba,
    pub rule: Rgba,
    pub control: Rgba,
    pub control_checked: Rgba,
    pub hover: Rgba,
    pub hover_strong: Rgba,
    pub accent: Rgba,
    pub on_accent: Rgba,
    pub soft: Rgba,
    pub rx: Rgba,
    pub tx: Rgba,
    pub green: Rgba,
    pub red: Rgba,
    pub orange: Rgba,
    pub alert_bg: Rgba,
    pub dark: bool,
}
impl Colors {
    pub(super) fn new(dark: bool) -> Self {
        let color = |light, night| rgb(if dark { night } else { light });
        let alpha = |light, night| rgba(if dark { night } else { light });
        Self {
            dark,
            bg: color(0xf3f3f3, 0x202020),
            card: alpha(0xffffffb8, 0xffffff0a),
            card_solid: color(0xffffff, 0x28292e),
            layer: alpha(0xffffffe6, 0xffffff11),
            text: color(0x1b1c22, 0xf1f2f6),
            muted: color(0x5b5f6d, 0xa9adbb),
            faint: color(0x8e92a0, 0x6f7384),
            border: alpha(0x00000016, 0xffffff13),
            border_strong: alpha(0x00000024, 0xffffff22),
            rule: alpha(0x0000000f, 0xffffff0e),
            control: alpha(0xffffffc7, 0xffffff0f),
            control_checked: alpha(0xffffffff, 0xffffff1f),
            hover: alpha(0x0000000a, 0xffffff0c),
            hover_strong: alpha(0x00000011, 0xffffff16),
            accent: color(0x0067c0, 0x4cc2ff),
            on_accent: color(0xffffff, 0x00213b),
            soft: alpha(0x0067c017, 0x4cc2ff1f),
            rx: color(0x0a8bbd, 0x46cff4),
            tx: color(0xcf4f26, 0xff8b66),
            green: color(0x1f9d55, 0x4fd18b),
            red: color(0xc42b1c, 0xff6a5c),
            orange: color(0x9a5b00, 0xf4b446),
            alert_bg: alpha(0xf0a01e24, 0xf4aa3c24),
        }
    }
}
pub(super) fn row() -> Div {
    div().flex().flex_row().items_center().gap_2()
}
pub(super) fn col() -> Div {
    div().flex().flex_col().gap_2()
}
pub(super) fn txt(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
pub(super) fn rows(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
pub(super) fn num(v: &Value) -> u64 {
    v.as_u64().unwrap_or_default()
}
pub(super) fn timestamp(at: i64) -> String {
    if at <= 0 {
        return "—".into();
    }
    chrono::DateTime::from_timestamp_millis(at)
        .map(|date| {
            date.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "—".into())
}
pub(super) fn bytes(n: u64) -> String {
    amount(n as f64, false, false)
}
pub(super) fn rate(n: f64, bits: bool) -> String {
    amount(n, true, bits)
}
fn amount(mut n: f64, speed: bool, bits: bool) -> String {
    if !n.is_finite() || n < 0. {
        return "—".into();
    }
    let (base, units) = if bits {
        n *= 8.;
        (1000., ["bps", "Kbps", "Mbps", "Gbps", "Tbps", "Pbps"])
    } else {
        (1024., ["B", "KiB", "MiB", "GiB", "TiB", "PiB"])
    };
    let mut i = 0;
    while n >= base && i + 1 < units.len() {
        n /= base;
        i += 1;
    }
    let decimals = if i == 0 || n >= 100. {
        0
    } else if n >= 10. {
        1
    } else {
        2
    };
    let suffix = if speed && !bits { "/s" } else { "" };
    format!("{n:.decimals$} {}{suffix}", units[i])
}

pub(super) struct Field {
    pub state: Entity<InputState>,
    placeholder: String,
    masked: bool,
}
impl Desktop {
    pub(super) fn t(&self, zh: &'static str, en: &'static str) -> &'static str {
        if self.en { en } else { zh }
    }
    pub(super) fn card(&self) -> Div {
        col()
            .gap_3()
            .p_4()
            .min_w_0()
            .rounded(px(8.))
            .bg(self.c.card)
            .border_1()
            .border_color(self.c.border)
    }
    pub(super) fn title(&self, label: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(label.into())
    }
    pub(super) fn page_title(&self, label: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(20.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(label.into())
    }
    pub(super) fn muted(&self, label: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(12.))
            .text_color(self.c.muted)
            .child(label.into())
    }
    pub(super) fn segments(&self) -> Div {
        row()
            .gap(px(2.))
            .p(px(2.))
            .bg(self.c.control)
            .border_1()
            .border_color(self.c.border)
            .rounded(px(6.))
            .flex_shrink_0()
    }
    pub(super) fn seg_button(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        active: bool,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let c = self.c;
        row()
            .id(id.into())
            .justify_center()
            .cursor_pointer()
            .flex_shrink_0()
            .h(px(25.))
            .px(px(10.))
            .rounded(px(4.))
            .text_size(px(12.))
            .whitespace_nowrap()
            .bg(if active {
                c.control_checked
            } else {
                rgba(0x00000000)
            })
            .text_color(if active { c.text } else { c.muted })
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .when(active, |d| d.shadow_sm())
            .when(!active, |d| {
                d.hover(move |s| s.bg(c.hover).text_color(c.text))
            })
            .child(label.into())
            .on_click(cx.listener(move |ui, _, window, cx| {
                f(ui, window, cx);
                cx.notify();
            }))
    }
    pub(super) fn link_button(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let c = self.c;
        row()
            .id(id.into())
            .justify_center()
            .cursor_pointer()
            .flex_shrink_0()
            .gap_1()
            .h(px(26.))
            .px(px(6.))
            .rounded(px(6.))
            .text_size(px(12.))
            .text_color(c.accent)
            .whitespace_nowrap()
            .hover(move |d| d.bg(c.soft).text_color(c.accent))
            .child(label.into())
            .on_click(cx.listener(move |ui, _, window, cx| {
                f(ui, window, cx);
                cx.notify();
            }))
    }
    pub(super) fn pill(&self, label: impl Into<SharedString>, fg: Rgba, bg: Rgba) -> Div {
        div()
            .px(px(7.))
            .py(px(2.))
            .rounded_full()
            .bg(bg)
            .text_color(fg)
            .text_size(px(11.))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .flex_shrink_0()
            .child(label.into())
    }
    pub(super) fn metric_box(
        &self,
        label: impl Into<SharedString>,
        value: impl Into<SharedString>,
        color: Rgba,
    ) -> Div {
        let c = self.c;
        col()
            .gap_1()
            .flex_1()
            .min_w(px(120.))
            .px(px(12.))
            .py(px(9.))
            .rounded(px(6.))
            .bg(c.bg)
            .border_1()
            .border_color(c.rule)
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(c.muted)
                    .truncate()
                    .child(label.into()),
            )
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color)
                    .truncate()
                    .child(value.into()),
            )
    }
    pub(super) fn vital_card(
        &self,
        dot_color: Rgba,
        label: impl Into<SharedString>,
        value: impl Into<SharedString>,
        value_color: Rgba,
        sub: impl Into<SharedString>,
    ) -> Div {
        let c = self.c;
        col()
            .gap(px(2.))
            .flex_1()
            .min_w(px(150.))
            .px(px(14.))
            .py(px(10.))
            .rounded(px(8.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .child(
                row()
                    .gap(px(6.))
                    .child(
                        div()
                            .size(px(7.))
                            .rounded_full()
                            .bg(dot_color)
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .truncate()
                            .child(label.into()),
                    ),
            )
            .child(
                div()
                    .text_size(px(21.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(value_color)
                    .truncate()
                    .child(value.into()),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(c.muted)
                    .truncate()
                    .child(sub.into()),
            )
    }
    pub(super) fn warning_banner(&self, text: impl Into<SharedString>) -> Div {
        let c = self.c;
        let mut border = c.orange;
        border.a = 0.25;
        row()
            .w_full()
            .flex_wrap()
            .px(px(14.))
            .py(px(9.))
            .rounded(px(7.))
            .bg(c.alert_bg)
            .border_1()
            .border_color(border)
            .text_color(c.orange)
            .text_size(px(12.5))
            .child(div().flex_1().min_w_0().child(text.into()))
    }
    pub(super) fn button(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        active: bool,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let c = self.c;
        row()
            .id(id.into())
            .justify_center()
            .cursor_pointer()
            .flex_shrink_0()
            .h(px(30.))
            .px(px(11.))
            .rounded(px(6.))
            .border_1()
            .text_size(px(12.5))
            .whitespace_nowrap()
            .bg(if active { c.accent } else { c.control })
            .border_color(if active { c.accent } else { c.border })
            .text_color(if active { c.on_accent } else { c.text })
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .when(active, |d| d.hover(move |s| s.opacity(0.92)))
            .when(!active, |d| {
                d.hover(move |s| s.bg(c.hover_strong).border_color(c.border_strong))
            })
            .active(move |d| d.bg(c.border))
            .child(label.into())
            .on_click(cx.listener(move |ui, _, window, cx| {
                f(ui, window, cx);
                cx.notify();
            }))
    }
    pub(super) fn ensure_input(
        &mut self,
        key: &'static str,
        initial: impl Into<String>,
        placeholder: &str,
        masked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let field = self.inputs.entry(key).or_insert_with(|| {
            let initial = self
                .initial_values
                .remove(key)
                .unwrap_or_else(|| initial.into());
            let state = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder.to_owned())
                    .masked(masked)
                    .default_value(initial)
            });
            cx.subscribe_in(
                &state,
                window,
                move |ui, field, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        if key == "quick-search" {
                            let q = field.read(cx).value().to_string();
                            ui.apps.close_detail();
                            ui.set_value("app-search", q.clone(), window, cx);
                            if !q.trim().is_empty() && ui.page != Page::Apps {
                                ui.go(Page::Apps, window, cx);
                                field.update(cx, |state, cx| state.focus(window, cx));
                            }
                        }
                        cx.notify();
                    }
                },
            )
            .detach();
            Field {
                state,
                placeholder: placeholder.to_owned(),
                masked,
            }
        });
        if field.placeholder != placeholder || field.masked != masked {
            field.placeholder = placeholder.to_owned();
            field.masked = masked;
            field.state.update(cx, |field, cx| {
                field.set_masked(masked, window, cx);
                field.set_placeholder(placeholder.to_owned(), window, cx);
            });
        }
        field.state.clone()
    }
    pub(super) fn input(
        &mut self,
        key: &'static str,
        initial: impl Into<String>,
        placeholder: &str,
        masked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = self.ensure_input(key, initial, placeholder, masked, window, cx);
        div().min_w_0().flex_1().child(Input::new(&state).small())
    }
    pub(super) fn value(&self, key: &str, cx: &App) -> String {
        self.inputs
            .get(key)
            .map(|f| f.state.read(cx).value().to_string())
            .or_else(|| self.initial_values.get(key).cloned())
            .unwrap_or_default()
    }
    pub(super) fn set_value(
        &mut self,
        key: &'static str,
        v: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let v = v.into();
        if let Some(field) = self.inputs.get(key) {
            if field.state.read(cx).value().as_ref() != v {
                field
                    .state
                    .update(cx, |field, cx| field.set_value(v, window, cx));
            }
        } else {
            self.initial_values.insert(key, v);
        }
    }
    pub(super) fn toast(&mut self, text: impl Into<String>) {
        self.notification = Some((text.into(), Instant::now() + Duration::from_secs(5)));
    }
    pub(super) fn confirm(&mut self, text: impl Into<String>, cmd: impl Into<String>) {
        self.confirmation = Some((text.into(), cmd.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rates_and_totals_keep_distinct_units() {
        assert_eq!(bytes(1024), "1.00 KiB");
        assert_eq!(rate(1024., false), "1.00 KiB/s");
        assert_eq!(rate(125000., true), "1.00 Mbps");
        assert_eq!(rate(f64::NAN, true), "—");
    }
}
