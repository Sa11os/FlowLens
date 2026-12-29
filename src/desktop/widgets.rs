use super::*;

#[derive(Clone, Copy)]
pub(super) struct Colors {
    pub bg: Rgba,
    pub card: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub border: Rgba,
    pub accent: Rgba,
    pub soft: Rgba,
    pub green: Rgba,
    pub red: Rgba,
    pub orange: Rgba,
    pub dark: bool,
}
impl Colors {
    pub(super) fn new(dark: bool) -> Self {
        let color = |light, night| rgb(if dark { night } else { light });
        Self {
            dark,
            bg: color(0xf4f6fa, 0x10141c),
            card: color(0xffffff, 0x191f2a),
            text: color(0x17243b, 0xe9effb),
            muted: color(0x596b83, 0xa0aec3),
            border: color(0xdde4ee, 0x303949),
            accent: color(0x1e60dc, 0x80afff),
            soft: color(0xe8f0ff, 0x223655),
            green: color(0x00836e, 0x44d9b0),
            red: color(0xc63349, 0xff8694),
            orange: color(0xb35e12, 0xffbc77),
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
            .rounded_xl()
            .bg(self.c.card)
            .border_1()
            .border_color(self.c.border)
    }
    pub(super) fn title(&self, label: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(16.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(label.into())
    }
    pub(super) fn muted(&self, label: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(12.))
            .text_color(self.c.muted)
            .child(label.into())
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
            .h(px(31.))
            .px(px(11.))
            .rounded_md()
            .border_1()
            .text_size(px(13.))
            .whitespace_nowrap()
            .bg(if active { c.accent } else { c.card })
            .border_color(if active { c.accent } else { c.border })
            .text_color(if active {
                if c.dark { rgb(0x102140) } else { rgb(0xffffff) }
            } else {
                c.text
            })
            .hover(move |d| d.bg(c.soft).text_color(c.accent).border_color(c.accent))
            .active(move |d| d.bg(c.border))
            .child(label.into())
            .on_click(cx.listener(move |ui, _, window, cx| {
                f(ui, window, cx);
                cx.notify();
            }))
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
        div().min_w_0().flex_1().child(Input::new(&field.state))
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
