#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod admin;
mod app_stats;
mod client;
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

fn user_dir() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("缺少 LOCALAPPDATA")?)
            .join("FlowLens"),
    )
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
                include_str!("../ui/app.js"),
                "\n",
                include_str!("../ui/charts.js"),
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

    if silent && !smoke {
        // Visible on the taskbar but do not activate the desktop or hide it
        // from its owner. Clicking the icon restores the normal window.
        use windows_sys::Win32::UI::WindowsAndMessaging::{SW_SHOWMINNOACTIVE, ShowWindow};
        unsafe {
            ShowWindow(window.hwnd() as _, SW_SHOWMINNOACTIVE);
        }
    }

    let (tx, rx) = mpsc::sync_channel(32);
    let proxy = events.create_proxy();
    let worker = std::thread::Builder::new()
        .name("desktop-client".into())
        .spawn(move || {
            client::run(dir, endpoint, rx, move |event| {
                proxy.send_event(event).is_ok()
            })
        })?;
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut ready = false;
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
                event: WindowEvent::CloseRequested,
                ..
            } => *control = ControlFlow::Exit,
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
                        tx.try_send(Command::Ui("ready".into()))
                            .map_err(|e| e.to_string())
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
                                "backup" | "restore" | "service:start" | "service:stop"
                            ) || ["clear:", "rule:", "settings:", "export:"]
                                .iter()
                                .any(|p| s.starts_with(p)))) =>
                    {
                        tx.try_send(Command::Ui(msg))
                            .map_err(|_| "操作队列已满，请稍后重试".into())
                    }
                    _ => Ok(()),
                };
                if let Err(e) = result {
                    let _ = web.evaluate_script(&format!("toast({})", serde_json::json!(e)));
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
    });
    // Only stop this client's polling. The server belongs to SCM or --background.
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
