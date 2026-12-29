#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod admin;
mod ai;
mod app_stats;
mod archive;
mod client;
mod geoip;
mod history;
mod host;
mod icons;
mod monitor;
mod network;
mod pipe;
mod probe;
mod protection;
mod reports;
mod rules;
mod startup;
mod traffic;
mod traffic_types;
mod tray;
mod update;
mod writer;
use anyhow::{Context, Result, bail, ensure};
use client::{Command, Endpoint};
use std::{
    fs,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::{
        run_return::EventLoopExtRunReturn,
        windows::{WindowBuilderExtWindows, WindowExtWindows},
    },
    window::{Icon, WindowBuilder},
};
use wry::{WebContext, WebViewBuilder, WebViewBuilderExtWindows};

enum Message {
    Ipc(String),
    Frame(String),
    Script(String),
    Preferences(client::Preferences),
    Update(Box<update::UpdateState>),
    Tray(tray::TrayAction),
}

fn app_icon() -> Option<Icon> {
    let mut pixels = Vec::new();
    for y in 0..64 {
        for x in 0..64 {
            let x = (x as f32 - 31.5) / 32.;
            let y = (y as f32 - 31.5) / 32.;
            let d = x.hypot(y);
            let line = (y + 0.19 * (x * 5.).sin()).abs();
            let color = if d < 0.94 && line < 0.083 {
                [255, 255, 255, 255]
            } else if d < 0.93 {
                [35, (115. - 32. * y) as u8, 241, 255]
            } else {
                [0, 0, 0, 0]
            };
            pixels.extend(color);
        }
    }
    Icon::from_rgba(pixels, 64, 64).ok()
}

fn apply_titlebar_theme(hwnd: isize, dark: bool) {
    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: isize,
            attribute: u32,
            value: *const std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWA_CAPTION_COLOR: u32 = 35;
    const DWMWCP_ROUND: u32 = 2;
    let use_dark: u32 = u32::from(dark);
    let corner: u32 = DWMWCP_ROUND;
    // COLORREF is 0x00BBGGRR: dark #202020 / border #383838, light #f3f3f3 / border #d0d0d0.
    let caption: u32 = if dark { 0x0020_2020 } else { 0x00F3_F3F3 };
    let border: u32 = if dark { 0x0038_3838 } else { 0x00D0_D0D0 };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const use_dark).cast(),
            size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corner).cast(),
            size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&raw const border).cast(),
            size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            (&raw const caption).cast(),
            size_of::<u32>() as u32,
        );
    }
}

fn user_dir() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("缺少 LOCALAPPDATA")?)
            .join("FlowLens"),
    )
}

fn pick_archive_folder() -> Result<Option<String>> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
        SIGDN_FILESYSPATH,
    };
    use windows::core::w;

    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let need_uninit = init.is_ok();
        let result = (|| -> Result<Option<String>> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let opts = dialog.GetOptions()?;
            dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)?;
            dialog.SetTitle(w!("选择长期冷归档目录（建议选择机械盘子目录）"))?;
            if dialog.Show(None).is_err() {
                return Ok(None);
            }
            let item = dialog.GetResult()?;
            let raw = item.GetDisplayName(SIGDN_FILESYSPATH)?;
            let text = raw.to_string()?;
            CoTaskMemFree(Some(raw.0.cast()));
            Ok(Some(text))
        })();
        if need_uninit {
            CoUninitialize();
        }
        result
    }
}

fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    match args.first().map(String::as_str) {
        Some("--service") => host::run(monitor::service),
        Some("--admin") => {
            let result = admin::run(
                args.get(1).context("缺少管理模式")?,
                args.get(2).context("缺少管理参数")?,
            );
            if let Err(e) = &result
                && e.to_string() != "操作已取消"
            {
                admin::dialog(&format!("{e:#}"), false);
            }
            result
        }
        Some("--background") => monitor::portable(user_dir()?.join("portable"), false),
        Some("--probe") => probe::run(7),
        Some("--cycle") => probe::cycle(),
        Some("--probe-ui") => probe::hidden(args.get(1).context("缺少自检编号")?),
        Some("--soak") => probe::run(600),
        Some("--probe-worker") => probe::worker(args.get(1).context("缺少自检编号")?),
        Some("--smoke") => probe::smoke(),
        Some("--stop-background") => {
            let dev = Endpoint::Portable(user_dir()?.join("portable"));
            dev.request(monitor::Call::Stop)?;
            Ok(())
        }
        None | Some("--apps") | Some("--dev") | Some("--startup") => {
            if args.first().is_some_and(|s| s == "--startup") {
                ensure!(
                    args.len() == 1 || args.len() == 2 && args[1] == "--silent",
                    "启动参数有误"
                );
            }
            let silent = args.first().is_some_and(|s| s == "--startup")
                && args.get(1).is_some_and(|s| s == "--silent");
            let dir = user_dir()?;
            let endpoint = if host::status() == "missing"
                && (cfg!(debug_assertions) || args.iter().any(|s| s == "--dev"))
            {
                let endpoint = Endpoint::Portable(dir.join("portable"));
                endpoint.spawn_worker()?;
                endpoint
            } else {
                Endpoint::Service
            };
            let result =
                window_with_startup(dir, endpoint, args.iter().any(|s| s == "--apps"), silent);
            if let Err(e) = &result {
                admin::dialog(&format!("{e:#}"), false);
            }
            result
        }
        _ => bail!("启动参数有误"),
    }
}

fn window(dir: PathBuf, endpoint: Endpoint, show_apps: bool) -> Result<()> {
    window_with_startup(dir, endpoint, show_apps, false)
}

fn window_with_startup(
    dir: PathBuf,
    endpoint: Endpoint,
    show_apps: bool,
    silent: bool,
) -> Result<()> {
    let smoke = matches!(endpoint, Endpoint::Smoke(_));
    let reopening = smoke && dir.join("last-smoke.json").is_file();
    fs::create_dir_all(&dir)?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("instance.lock"))?;
    lock.try_lock_shared()
        .context("旧版采集进程仍在运行，请退出旧版后重试")?;
    let old = dir.join("usage.sqlite3");
    if old.is_file()
        && !dir.join("legacy-backup.sqlite3").exists()
        && let Err(error) = history::snapshot_legacy(&old, &dir.join("legacy-backup.sqlite3"))
    {
        eprintln!("旧库快照失败，原始数据仍保留 · {error:#}");
    }
    let mut events = EventLoopBuilder::<Message>::with_user_event().build();
    let icon = app_icon();
    let window = WindowBuilder::new()
        .with_title("FlowLens")
        .with_decorations(false)
        .with_undecorated_shadow(true)
        .with_window_icon(icon.clone())
        .with_taskbar_icon(icon)
        .with_inner_size(LogicalSize::new(1190., 790.))
        .with_min_inner_size(LogicalSize::new(830., 600.))
        .with_focused(!silent)
        .with_visible(!smoke && !silent)
        .build(&events)?;
    let proxy = events.create_proxy();
    let mut context = WebContext::new(Some(dir.join("WebView2")));
    let html = include_str!("../ui/index.html")
        .replace("/*STYLE*/", include_str!("../ui/style.css"))
        .replace(
            "/*SCRIPT*/",
            concat!(
                include_str!("../ui/i18n.js"),
                "\n",
                include_str!("../ui/world-map-data.js"),
                "\n",
                include_str!("../ui/app.js"),
                "\n",
                include_str!("../ui/charts.js"),
                "\n",
                include_str!("../ui/map.js"),
                "\n",
                include_str!("../ui/ai.js"),
                "\n",
                include_str!("../ui/reports.js")
            ),
        );
    let initial_page = std::cell::Cell::new(true);
    let web = WebViewBuilder::new_with_web_context(&mut context)
        .with_html(html)
        .with_navigation_handler(move |url| {
            if smoke {
                println!(
                    "WebView navigation: {}",
                    url.chars().take(28).collect::<String>()
                );
            }
            // NavigateToString can present the embedded document as a data URI.
            // Permit only the initial document, then deny navigation.
            initial_page.replace(false)
                && (url == "about:blank" || url.starts_with("data:text/html"))
        })
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_drag_drop_handler(|_| true)
        .with_devtools(false)
        .with_browser_accelerator_keys(false)
        .with_default_context_menus(false)
        .with_ipc_handler(move |req| {
            let _ = proxy.send_event(Message::Ipc(req.into_body()));
        })
        .build(&window)
        .context("WebView2 初始化失败，请检查 WebView2 Runtime")?;

    let mut prefs = client::Preferences::load(&dir);
    let mut schedule = update::UpdateSchedule::default();
    let _tray = if !smoke {
        let tray_proxy = events.create_proxy();
        tray::TrayIcon::spawn(move |action| {
            let _ = tray_proxy.send_event(Message::Tray(action));
        })
    } else {
        None
    };

    if silent && !smoke && !prefs.close_to_tray {
        // Visible on the taskbar but do not activate the desktop or hide it
        // from its owner. Clicking the icon restores the normal window.
        use windows_sys::Win32::UI::WindowsAndMessaging::{SW_SHOWMINNOACTIVE, ShowWindow};
        unsafe {
            ShowWindow(window.hwnd() as _, SW_SHOWMINNOACTIVE);
        }
    }

    let updater = {
        let update_proxy = events.create_proxy();
        update::UpdateManager::new(
            &dir,
            std::sync::Arc::new(move |state| {
                let _ = update_proxy.send_event(Message::Update(Box::new(state)));
            }),
        )
    };
    let geoip = {
        let geo_proxy = events.create_proxy();
        geoip::GeoIpManager::new(
            &dir,
            smoke,
            std::sync::Arc::new(move |script| {
                let _ = geo_proxy.send_event(Message::Script(script));
            }),
        )
    };
    let ai = {
        let ai_proxy = events.create_proxy();
        ai::AiManager::new(
            &dir,
            endpoint.clone(),
            std::sync::Arc::clone(&geoip),
            std::sync::Arc::new(move |script| {
                let _ = ai_proxy.send_event(Message::Script(script));
            }),
        )
    };
    let (tx, rx) = mpsc::sync_channel(32);
    let pick_proxy_base = events.create_proxy();
    let geo_pick_proxy_base = events.create_proxy();
    let geo_client = std::sync::Arc::clone(&geoip);
    let proxy = events.create_proxy();
    let client_prefs = prefs.clone();
    let worker = std::thread::Builder::new()
        .name("desktop-client".into())
        .spawn(move || {
            client::run(dir, endpoint, geo_client, client_prefs, rx, move |event| {
                proxy.send_event(event).is_ok()
            })
        })?;
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut ready = false;
    let mut pinned = false;
    let mut frames = 0;
    let mut passed = false;
    events.run_return(|event, _, control| {
        *control = if smoke {
            ControlFlow::WaitUntil(deadline)
        } else {
            ControlFlow::Wait
        };
        if smoke && Instant::now() >= deadline {
            *control = ControlFlow::Exit;
            return;
        }
        match event {
            Event::WindowEvent {
                event: WindowEvent::Resized(_),
                ..
            } if ready => {
                let _ = web.evaluate_script(&format!(
                    "window.windowState&&window.windowState({{maximized:{},pinned:{}}})",
                    window.is_maximized(),
                    pinned
                ));
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if !smoke && prefs.close_to_tray && _tray.is_some() {
                    window.set_visible(false);
                    let _ = tx.try_send(Command::Ui("details:off".into()));
                } else {
                    *control = ControlFlow::Exit;
                }
            }
            Event::UserEvent(Message::Tray(action)) => match action {
                tray::TrayAction::Show | tray::TrayAction::ShowUpdate => {
                    window.set_visible(true);
                    window.set_minimized(false);
                    use windows_sys::Win32::UI::WindowsAndMessaging::{
                        IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
                    };
                    unsafe {
                        let hwnd = window.hwnd() as _;
                        if IsIconic(hwnd) != 0 {
                            ShowWindow(hwnd, SW_RESTORE);
                        }
                        SetForegroundWindow(hwnd);
                    }
                    if matches!(action, tray::TrayAction::ShowUpdate) {
                        let _ = web.evaluate_script("showUpdates()");
                    }
                }
                tray::TrayAction::Quit => *control = ControlFlow::Exit,
            },
            Event::UserEvent(Message::Ipc(msg)) => {
                if msg.len() > 16384 {
                    return;
                }
                let result = match msg.as_str() {
                    "ready" => {
                        if show_apps && !ready {
                            let _ = web.evaluate_script("go('apps')");
                        }
                        ready = true;
                        let _ = web.evaluate_script(&prefs.load_script());
                        schedule.set_enabled(!smoke && prefs.auto_update, Instant::now());
                        updater.emit_current();
                        geoip.emit_status();
                        ai.emit_config();
                        ai.emit_state();
                        tx.try_send(Command::Ui("ready".into()))
                            .map_err(|e| e.to_string())
                    }
                    "geoip:status" => {
                        geoip.emit_status();
                        Ok(())
                    }
                    "ai:config" => {
                        ai.emit_config();
                        Ok(())
                    }
                    "ai:state" => {
                        ai.emit_state();
                        Ok(())
                    }
                    "ai:cancel" => {
                        ai.cancel();
                        Ok(())
                    }
                    s if !smoke && s.starts_with("ai:save:") => ai
                        .save(&s["ai:save:".len()..])
                        .map_err(|e| format!("{e:#}")),
                    s if !smoke && s.starts_with("ai:test:") => ai
                        .test(&s["ai:test:".len()..])
                        .map_err(|e| format!("{e:#}")),
                    s if !smoke && s.starts_with("ai:models:") => ai
                        .models(&s["ai:models:".len()..])
                        .map_err(|e| format!("{e:#}")),
                    s if !smoke && s.starts_with("ai:run:") => {
                        ai.run(&s["ai:run:".len()..]).map_err(|e| format!("{e:#}"))
                    }
                    "geoip:download:city" if !smoke => {
                        geoip.download_db("city").map_err(|e| e.to_string())
                    }
                    "geoip:download:country" if !smoke => {
                        geoip.download_db("country").map_err(|e| e.to_string())
                    }
                    "geoip:cancel" if !smoke => {
                        geoip.cancel_download();
                        Ok(())
                    }
                    "geoip:clear-db" if !smoke => geoip
                        .clear_db()
                        .map(|()| {
                            let _ = web.evaluate_script("toast('已移除离线 GeoIP 数据库')");
                        })
                        .map_err(|e| e.to_string()),
                    "geoip:clear-cache" if !smoke => geoip
                        .clear_cache()
                        .map(|()| {
                            let _ = web.evaluate_script("toast('已清空 GeoIP 本地缓存')");
                        })
                        .map_err(|e| e.to_string()),
                    "geoip:online:true" | "geoip:online:false" if !smoke => geoip
                        .set_online(msg == "geoip:online:true")
                        .map_err(|e| e.to_string()),
                    "geoip:pick" if !smoke => {
                        let pick_proxy = geo_pick_proxy_base.clone();
                        let mgr = std::sync::Arc::clone(&geoip);
                        std::thread::spawn(move || {
                            if let Ok(Some(path)) = geoip::pick_mmdb_file() {
                                let msg = match mgr.select_db(path) {
                                    Ok(()) => "已加载离线 GeoIP 数据库".to_owned(),
                                    Err(err) => format!("加载 MMDB 失败 · {err}"),
                                };
                                let _ = pick_proxy.send_event(Message::Script(format!(
                                    "toast({})",
                                    serde_json::json!(msg)
                                )));
                            }
                        });
                        Ok(())
                    }
                    s if s.starts_with("geoip:lookup:") => {
                        if let Ok(ips) =
                            serde_json::from_str::<Vec<String>>(&s["geoip:lookup:".len()..])
                        {
                            let resolved = geoip.resolve_many(ips.iter().take(256));
                            if !resolved.is_empty()
                                && let Ok(json) = serde_json::to_string(&resolved)
                            {
                                let _ = web.evaluate_script(&format!(
                                    "window.geoUpdate&&window.geoUpdate({json})"
                                ));
                            }
                        }
                        Ok(())
                    }
                    "update:state" => {
                        updater.emit_current();
                        Ok(())
                    }
                    "update:check" if !smoke => {
                        updater.check();
                        Ok(())
                    }
                    "update:download" if !smoke => updater.download().map_err(|e| e.to_string()),
                    "update:cancel" if !smoke => {
                        updater.cancel();
                        Ok(())
                    }
                    "update:install" if !smoke => updater.install().map_err(|e| e.to_string()),
                    "update:folder" if !smoke => updater.open_folder().map_err(|e| e.to_string()),
                    "update:page" if !smoke => {
                        updater.open_release_page().map_err(|e| e.to_string())
                    }
                    "theme:dark" | "theme:light" => {
                        if !smoke {
                            apply_titlebar_theme(window.hwnd() as isize, msg == "theme:dark");
                        }
                        Ok(())
                    }
                    "lang:en" | "lang:zh" => {
                        if let Some(tray) = &_tray {
                            tray.set_english(msg == "lang:en");
                        }
                        Ok(())
                    }
                    "win:drag" if !smoke => {
                        let _ = window.drag_window();
                        Ok(())
                    }
                    "win:min" if !smoke => {
                        window.set_minimized(true);
                        Ok(())
                    }
                    "win:max" if !smoke => {
                        window.set_maximized(!window.is_maximized());
                        let _ = web.evaluate_script(&format!(
                            "window.windowState&&window.windowState({{maximized:{},pinned:{}}})",
                            window.is_maximized(),
                            pinned
                        ));
                        Ok(())
                    }
                    "win:pin" if !smoke => {
                        pinned = !pinned;
                        window.set_always_on_top(pinned);
                        let _ = web.evaluate_script(&format!(
                            "window.windowState&&window.windowState({{maximized:{},pinned:{}}})",
                            window.is_maximized(),
                            pinned
                        ));
                        Ok(())
                    }
                    "win:close" => {
                        if !smoke && prefs.close_to_tray && _tray.is_some() {
                            window.set_visible(false);
                            let _ = tx.try_send(Command::Ui("details:off".into()));
                        } else {
                            *control = ControlFlow::Exit;
                        }
                        Ok(())
                    }
                    "startup:get" if !smoke => {
                        let _ = web.evaluate_script(&format!(
                            "window.startupState({})",
                            serde_json::json!(startup::state())
                        ));
                        Ok(())
                    }
                    s if !smoke && s.starts_with("startup:set:") => {
                        let result =
                            serde_json::from_str::<(bool, bool)>(&s["startup:set:".len()..])
                                .map_err(anyhow::Error::from)
                                .and_then(|(on, quiet)| startup::set(on, quiet));
                        let _ = web.evaluate_script(&format!(
                            "window.startupState({})",
                            serde_json::json!(startup::state())
                        ));
                        if result.is_ok() {
                            let _ = web.evaluate_script("toast('启动选项已保存')");
                        }
                        result.map_err(|e| e.to_string())
                    }
                    "monitor" if !smoke => protection::open_monitor(),
                    "firewall" if !smoke => protection::open_firewall(),
                    "archive:pick" if !smoke => {
                        let pick_proxy = pick_proxy_base.clone();
                        std::thread::spawn(move || {
                            if let Ok(Some(path)) = pick_archive_folder() {
                                let _ = pick_proxy.send_event(Message::Script(format!(
                                    "window.archiveFolderPicked&&window.archiveFolderPicked({})",
                                    serde_json::json!(path)
                                )));
                            }
                        });
                        Ok(())
                    }
                    s if smoke && s.starts_with("check:") => {
                        println!("{s}");
                        passed = s.starts_with("check:ok");
                        *control = ControlFlow::Exit;
                        Ok(())
                    }
                    s if matches!(s, "refresh" | "details:on" | "details:off")
                        || s.starts_with("query:")
                        || s.starts_with("prefs:")
                        || (!smoke
                            && (matches!(
                                s,
                                "backup"
                                    | "restore"
                                    | "archive:sync"
                                    | "archive:verify"
                                    | "service:start"
                                    | "service:stop"
                            ) || ["clear:", "rule:", "settings:", "export:"]
                                .iter()
                                .any(|p| s.starts_with(p)))) =>
                    {
                        let saving_prefs = s.starts_with("prefs:");
                        tx.try_send(Command::Ui(msg)).map_err(|_| {
                            if saving_prefs {
                                let _ = web.evaluate_script(&prefs.load_script());
                            }
                            "操作队列已满，请稍后重试".into()
                        })
                    }
                    _ => Ok(()),
                };
                if let Err(e) = result {
                    let _ = web.evaluate_script(&format!("toast({})", serde_json::json!(e)));
                }
            }
            Event::UserEvent(Message::Preferences(saved)) if ready => {
                prefs = saved;
                schedule.set_enabled(!smoke && prefs.auto_update, Instant::now());
            }
            Event::UserEvent(Message::Update(state)) if ready => {
                let announce = schedule.observe(&state, Instant::now());
                if announce
                    && (!window.is_visible() || window.is_minimized())
                    && let (Some(tray), Some(release)) = (&_tray, &state.release)
                {
                    tray.notify_update(&release.version);
                }
                if let Ok(json) = serde_json::to_string(&state) {
                    let _ = web.evaluate_script(&format!("window.updateState({json},{announce})"));
                }
            }
            Event::UserEvent(Message::Script(script)) if ready => {
                if smoke && script.starts_with("window.serviceStatus") {
                    eprintln!("{script}");
                }
                let _ = web.evaluate_script(&script);
            }
            Event::UserEvent(Message::Frame(data)) if ready => {
                frames += 1;
                if let Err(e) = web.evaluate_script(&format!("window.receive({data})")) {
                    eprintln!("{e}");
                }
                if smoke && frames == 3 {
                    let _ = web.evaluate_script(&format!(
                        "window.expectReopen={reopening};\n{}",
                        include_str!("../ui/smoke.js")
                    ));
                }
            }
            _ => (),
        }
        if matches!(*control, ControlFlow::Wait) {
            if schedule.take_due(Instant::now()) {
                updater.check();
            }
            if let Some(next) = schedule.deadline() {
                *control = ControlFlow::WaitUntil(next);
            }
        }
    });
    // Only stop this client's polling. The server belongs to SCM or --background.
    geoip.shutdown();
    let _ = tx.send(Command::Stop);
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("界面线程退出异常"))?;
    ensure!(
        !smoke || passed,
        "界面自检失败 (ready={ready}, frames={frames})"
    );
    Ok(())
}
