//! GPUI is only initialized in the ordinary desktop process. The collector,
//! command-line checks and elevated helper never open a graphics device.
mod analytics;
mod apps;
mod assistant;
mod events;
mod guard;
mod overview;
mod settings;
mod shell;
mod smoke;
mod widgets;

use crate::{
    ai,
    client::{self, Command, Endpoint, Preferences},
    geoip, startup, tray, update,
};
use gpui::{
    App, AppContext, Application, AssetSource, AsyncWindowContext, Bounds, ClipboardItem,
    CursorStyle, Div, Entity, FocusHandle, FontWeight, Image, ImageFormat, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, Point, Rgba,
    ScrollHandle, ScrollWheelEvent, SharedString, Stateful, Task, Timer, TitlebarOptions,
    WeakEntity, Window, WindowAppearance, WindowBounds, WindowControlArea, WindowOptions, canvas,
    div, fill, img, linear_color_stop, linear_gradient, point, prelude::*, px, relative, rgb, rgba,
    size, svg,
};
use gpui_component::{
    Root, Sizable,
    input::{Input, InputEvent, InputState},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use widgets::*;
use windows_sys::Win32::UI::WindowsAndMessaging as win;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Live,
    Apps,
    Map,
    Usage,
    Ai,
    Guard,
    Prefs,
}

pub(crate) enum Message {
    Frame(Value),
    Offline(String, String),
    Query(u64, Result<Value, String>),
    ResetHistory,
    Toast(String),
    Preferences(Preferences),
    Update(Box<update::UpdateState>),
    GeoStatus(Value),
    GeoUpdate(Value),
    AiConfig(Value),
    AiState(Value),
    AiTestResult(Value),
    AiModels(Value),
    Folder(String),
    Tray(tray::TrayAction),
}

struct Services {
    tx: mpsc::SyncSender<Command>,
    output: async_channel::Sender<Message>,
    geoip: Arc<geoip::GeoIpManager>,
    ai: Arc<ai::AiManager>,
    updater: update::UpdateManager,
    tray: Option<tray::TrayIcon>,
    smoke: bool,
}

struct Desktop {
    services: Services,
    hwnd: isize,
    pinned: bool,
    hidden: bool,
    focus: FocusHandle,
    scroll: ScrollHandle,
    page: Page,
    c: Colors,
    en: bool,
    prefs: Preferences,
    saved_prefs: Preferences,
    data: Value,
    samples: Vec<Value>,
    connected: bool,
    connection: String,
    offline: String,
    last_frame: Instant,
    geo: Value,
    geo_status: Value,
    ai_config: Value,
    ai_state: Value,
    ai_test: Value,
    ai_models: Value,
    startup: startup::State,
    update: Value,
    schedule: update::UpdateSchedule,
    update_notice: bool,
    notification: Option<(String, Instant)>,
    confirmation: Option<(String, String)>,
    queries: events::Queries,
    inputs: HashMap<&'static str, Field>,
    initial_values: HashMap<&'static str, String>,
    overview: overview::Overview,
    apps: apps::Apps,
    guard: guard::Guard,
    analytics: analytics::Analytics,
    settings_ui: settings::SettingsUi,
    assistant_ui: assistant::AssistantUi,
}

pub(crate) fn run(
    dir: PathBuf,
    endpoint: Endpoint,
    show_apps: bool,
    silent: bool,
    smoke: bool,
    reopening: bool,
) -> anyhow::Result<()> {
    let prefs = Preferences::load(&dir);
    let (output, inbox) = async_channel::unbounded();
    let (tx, rx) = mpsc::sync_channel(32);
    let channel = output.clone();
    let emit = Arc::new(move |message| {
        let _ = channel.try_send(message);
    });
    let geoip = geoip::GeoIpManager::new(&dir, smoke, emit.clone());
    let ai = ai::AiManager::new(&dir, endpoint.clone(), geoip.clone(), emit.clone());
    let sender = emit.clone();
    let updater = update::UpdateManager::new(
        &dir,
        Arc::new(move |state| sender(Message::Update(Box::new(state)))),
    );
    let tray = if smoke {
        None
    } else {
        tray::TrayIcon::spawn(move |action| emit(Message::Tray(action)))
    };
    let services = Services {
        tx: tx.clone(),
        output: output.clone(),
        geoip: geoip.clone(),
        ai,
        updater,
        tray,
        smoke,
    };
    let client_geo = geoip.clone();
    let client_prefs = prefs.clone();
    let worker = std::thread::Builder::new()
        .name("desktop-client".into())
        .spawn(move || {
            client::run(dir, endpoint, client_geo, client_prefs, rx, move |event| {
                output.try_send(event).is_ok()
            })
        })?;

    let outcome = Rc::new(RefCell::new(if smoke {
        Err(anyhow::anyhow!("GPUI 自检提前退出"))
    } else {
        Ok(())
    }));
    let result = outcome.clone();
    Application::new().with_assets(shell::Icons).run(move |cx| {
        gpui_component::init(cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1190.), px(790.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(830.), px(600.))),
            titlebar: Some(TitlebarOptions {
                title: Some("FlowLens".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            show: !smoke && !silent,
            focus: !smoke && !silent,
            ..Default::default()
        };
        let report = result.clone();
        if let Err(e) = cx.open_window(options, move |window, cx| {
            let view = cx.new(|cx| {
                let mut ui = Desktop::new(services, prefs, window, cx);
                ui.listen(inbox, window, cx);
                ui.apply_preferences(window, cx);
                if silent || smoke {
                    // GPUI defers Win32 placement of hidden windows until activation.
                    window.resize(size(px(1190.), px(790.)));
                }
                if silent {
                    ui.silent_start();
                }
                if show_apps {
                    ui.go(Page::Apps, window, cx);
                }
                if smoke {
                    ui.start_smoke(reopening, report, window, cx);
                }
                ui
            });
            cx.new(|cx| Root::new(view, window, cx))
        }) {
            *result.borrow_mut() = Err(e.context("GPUI 窗口初始化失败"));
            cx.quit();
        }
    });
    geoip.shutdown();
    let _ = tx.send(Command::Stop);
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("界面线程退出异常"))?;
    outcome.replace(Ok(()))
}

impl Desktop {
    fn new(
        services: Services,
        prefs: Preferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hwnd = match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
            _ => 0,
        };
        let icon = tray::create_tray_hicon();
        if !icon.is_null() && hwnd != 0 {
            unsafe {
                for size in [win::ICON_BIG, win::ICON_SMALL] {
                    win::SendMessageW(hwnd as _, win::WM_SETICON, size as usize, icon as isize);
                }
            }
        }
        let icon = icon as isize;
        cx.on_release(move |_, _| {
            if icon != 0 {
                unsafe {
                    win::DestroyIcon(icon as _);
                }
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus);
        let startup = if services.smoke {
            startup::State::default()
        } else {
            startup::state()
        };
        Self {
            services,
            hwnd,
            focus,
            startup,
            pinned: false,
            hidden: false,
            scroll: ScrollHandle::new(),
            page: Page::Live,
            c: Colors::new(false),
            en: false,
            saved_prefs: prefs.clone(),
            prefs,
            data: Value::Null,
            samples: vec![],
            connected: false,
            connection: "connecting".into(),
            offline: String::new(),
            last_frame: Instant::now(),
            geo: json!({}),
            geo_status: Value::Null,
            ai_config: Value::Null,
            ai_state: Value::Null,
            ai_test: Value::Null,
            ai_models: Value::Null,
            update: json!(update::UpdateState::default()),
            schedule: Default::default(),
            update_notice: false,
            notification: None,
            confirmation: None,
            queries: Default::default(),
            inputs: Default::default(),
            initial_values: Default::default(),
            overview: Default::default(),
            apps: Default::default(),
            guard: Default::default(),
            analytics: Default::default(),
            settings_ui: Default::default(),
            assistant_ui: Default::default(),
        }
    }

    fn listen(
        &mut self,
        inbox: async_channel::Receiver<Message>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            view.update(cx, |ui, _| {
                if ui.services.tray.is_some() && ui.prefs.close_to_tray {
                    ui.hidden = true;
                    ui.send("details:off");
                    unsafe {
                        win::ShowWindowAsync(ui.hwnd as _, win::SW_HIDE);
                    }
                    false
                } else {
                    true
                }
            })
            .unwrap_or(true)
        });
        cx.observe_window_appearance(window, |ui, window, cx| ui.apply_preferences(window, cx))
            .detach();
        cx.spawn_in(window, async move |view, cx| {
            while let Ok(event) = inbox.recv().await {
                if view
                    .update_in(cx, |ui, window, cx| ui.receive(event, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |view, cx| {
            loop {
                Timer::after(Duration::from_secs(1)).await;
                if view.update_in(cx, |ui, _, cx| ui.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        self.services.updater.emit_current();
        self.services.geoip.emit_status();
        self.services.ai.emit_config();
        self.services.ai.emit_state();
        self.send("ready");
    }

    fn silent_start(&mut self) {
        if self.prefs.close_to_tray && self.services.tray.is_some() {
            self.hidden = true;
        } else {
            unsafe {
                win::ShowWindowAsync(self.hwnd as _, win::SW_SHOWMINNOACTIVE);
            }
        }
    }
    fn toggle_pin(&mut self) {
        let z_order = if self.pinned {
            win::HWND_NOTOPMOST
        } else {
            win::HWND_TOPMOST
        };
        if unsafe {
            win::SetWindowPos(
                self.hwnd as _,
                z_order,
                0,
                0,
                0,
                0,
                win::SWP_NOACTIVATE | win::SWP_NOMOVE | win::SWP_NOSIZE,
            )
        } != 0
        {
            self.pinned = !self.pinned;
        }
    }
    fn go(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Apps && page != Page::Apps {
            self.apps.close_detail();
            self.send("details:off");
        }
        self.page = page;
        self.scroll.set_offset(Point::default());
        window.focus(&self.focus);
        match page {
            Page::Apps if !self.hidden => self.send("details:on"),
            Page::Usage => self.enter_usage(),
            Page::Map => self.enter_map(),
            Page::Guard => {
                self.send("refresh");
                self.enter_guard();
            }
            _ => {}
        }
        cx.notify();
    }

    fn open_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go(Page::Prefs, window, cx);
        self.show_update();
        self.update_notice = false;
    }
}
