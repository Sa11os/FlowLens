#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod admin;
mod ai;
mod app_stats;
mod archive;
mod client;
mod desktop;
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
use client::Endpoint;
use desktop::Message;
use std::{fs, path::PathBuf};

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
    desktop::run(dir, endpoint, show_apps, silent, smoke, reopening)
}
