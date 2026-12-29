//! Native Windows system tray (notification area) icon for FlowLens.
//! Runs a lightweight hidden Win32 window on a dedicated thread so it never
//! interferes with GPUI and automatically recovers if Explorer restarts.
use std::{
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
            DeleteObject,
        },
        UI::{
            Shell::{
                NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_NOSOUND,
                NIIF_RESPECT_QUIET_TIME, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIN_BALLOONUSERCLICK,
                NOTIFYICONDATAW, Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
                DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
                GetCursorPos, GetMessageW, GetWindowLongPtrW, HICON, ICONINFO, MF_SEPARATOR,
                MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
                RegisterWindowMessageW, SetForegroundWindow, SetMenuDefaultItem, SetWindowLongPtrW,
                TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateMessage,
                WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL,
                WM_RBUTTONUP, WM_USER, WNDCLASSW, WS_OVERLAPPED,
            },
        },
    },
    core::w,
};

const WM_TRAY: u32 = WM_USER + 1;
const WM_TRAY_LANG: u32 = WM_USER + 2;
const ID_SHOW: u32 = 1001;
const ID_QUIT: u32 = 1002;

#[derive(Debug, Clone, Copy)]
pub enum TrayAction {
    Show,
    ShowUpdate,
    Quit,
}

struct TrayContext {
    emit: Box<dyn Fn(TrayAction) + Send>,
    icon: HICON,
    taskbar_created: u32,
    english: Arc<AtomicBool>,
}

pub struct TrayIcon {
    hwnd: isize,
    english: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl TrayIcon {
    pub fn spawn(emit: impl Fn(TrayAction) + Send + 'static) -> Option<Self> {
        let english = Arc::new(AtomicBool::new(false));
        let flag = english.clone();
        let (tx, rx) = mpsc::sync_channel::<Option<isize>>(1);
        let thread = thread::Builder::new()
            .name("tray-icon".into())
            .spawn(move || run_tray(emit, flag, tx))
            .ok()?;
        let hwnd = rx.recv().ok().flatten()?;
        Some(Self {
            hwnd,
            english,
            thread: Some(thread),
        })
    }

    pub fn set_english(&self, is_en: bool) {
        self.english.store(is_en, Ordering::Relaxed);
        if self.hwnd != 0 {
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_TRAY_LANG, 0, 0);
            }
        }
    }

    pub fn notify_update(&self, version: &str) {
        let data = update_notification(
            self.hwnd as HWND,
            self.english.load(Ordering::Relaxed),
            version,
        );
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.hwnd != 0 {
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0);
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

pub(crate) fn create_tray_hicon() -> HICON {
    const SZ: usize = 32;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SZ as i32,
            biHeight: -(SZ as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let mut bits = null_mut();
        let color_bmp =
            CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if color_bmp.is_null() || bits.is_null() {
            if !color_bmp.is_null() {
                DeleteObject(color_bmp);
            }
            return null_mut();
        }
        let slice = std::slice::from_raw_parts_mut(bits.cast::<u8>(), SZ * SZ * 4);
        for py in 0..SZ {
            for px in 0..SZ {
                let x = (px as f32 - (SZ as f32 - 1.) / 2.) / (SZ as f32 / 2.);
                let y = (py as f32 - (SZ as f32 - 1.) / 2.) / (SZ as f32 / 2.);
                let d = x.hypot(y);
                let line = (y + 0.19 * (x * 5.).sin()).abs();
                // BGRA layout for 32-bit DIB
                let bgra = if d < 0.94 && line < 0.088 {
                    [255, 255, 255, 255]
                } else if d < 0.93 {
                    [241, (115. - 32. * y).clamp(0., 255.) as u8, 35, 255]
                } else {
                    [0, 0, 0, 0]
                };
                let idx = (py * SZ + px) * 4;
                slice[idx..idx + 4].copy_from_slice(&bgra);
            }
        }
        let mask_bmp = CreateBitmap(SZ as i32, SZ as i32, 1, 1, null());
        let icon_info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&icon_info);
        DeleteObject(color_bmp);
        if !mask_bmp.is_null() {
            DeleteObject(mask_bmp);
        }
        icon
    }
}

fn tray_identity(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

fn wide_field<const N: usize>(text: &str) -> [u16; N] {
    let mut field = [0; N];
    let mut offset = 0;
    for ch in text.chars() {
        if offset + ch.len_utf16() >= N {
            break;
        }
        offset += ch.encode_utf16(&mut field[offset..]).len();
    }
    field
}

fn notify_data(hwnd: HWND, icon: HICON, english: bool) -> NOTIFYICONDATAW {
    let label = if english {
        "FlowLens - Local Network Monitor"
    } else {
        "FlowLens - 本地网络流量监控"
    };
    NOTIFYICONDATAW {
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: icon,
        szTip: wide_field(label),
        ..tray_identity(hwnd)
    }
}

fn update_notification(hwnd: HWND, english: bool, version: &str) -> NOTIFYICONDATAW {
    let (title, body) = if english {
        (
            "FlowLens update available",
            format!(
                "Version {version} has been released. Click for release notes and download options."
            ),
        )
    } else {
        (
            "FlowLens 发现新版本",
            format!("v{version} 已发布，点击查看更新说明和下载选项。"),
        )
    };
    NOTIFYICONDATAW {
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_INFO | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME,
        szInfoTitle: wide_field(title),
        szInfo: wide_field(&body),
        ..tray_identity(hwnd)
    }
}

fn show_context_menu(hwnd: HWND, ctx: &TrayContext) {
    let en = ctx.english.load(Ordering::Relaxed);
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        AppendMenuW(
            menu,
            MF_STRING,
            ID_SHOW as usize,
            if en {
                w!("Open FlowLens")
            } else {
                w!("打开 FlowLens")
            },
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(
            menu,
            MF_STRING,
            ID_QUIT as usize,
            if en {
                w!("Exit FlowLens")
            } else {
                w!("退出桌面程序")
            },
        );
        SetMenuDefaultItem(menu, ID_SHOW, 0);

        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            pt.x,
            pt.y,
            hwnd,
            null(),
        ) as u32;
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);

        match cmd {
            ID_SHOW => (ctx.emit)(TrayAction::Show),
            ID_QUIT => (ctx.emit)(TrayAction::Quit),
            _ => {}
        }
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut TrayContext;
    if !ptr.is_null() {
        let ctx = unsafe { &*ptr };
        if msg == WM_TRAY {
            let event = (lparam as u32) & 0xFFFF;
            match event {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => (ctx.emit)(TrayAction::Show),
                NIN_BALLOONUSERCLICK => (ctx.emit)(TrayAction::ShowUpdate),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_context_menu(hwnd, ctx),
                _ => {}
            }
            return 0;
        }
        if msg == WM_TRAY_LANG {
            let data = notify_data(hwnd, ctx.icon, ctx.english.load(Ordering::Relaxed));
            unsafe {
                Shell_NotifyIconW(NIM_MODIFY, &data);
            }
            return 0;
        }
        if ctx.taskbar_created != 0 && msg == ctx.taskbar_created {
            let data = notify_data(hwnd, ctx.icon, ctx.english.load(Ordering::Relaxed));
            unsafe {
                Shell_NotifyIconW(NIM_ADD, &data);
            }
            return 0;
        }
    }
    match msg {
        WM_CLOSE => {
            unsafe {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            if !ptr.is_null() {
                let ctx = unsafe { Box::from_raw(ptr) };
                let data = notify_data(hwnd, ctx.icon, ctx.english.load(Ordering::Relaxed));
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    Shell_NotifyIconW(NIM_DELETE, &data);
                    if !ctx.icon.is_null() {
                        DestroyIcon(ctx.icon);
                    }
                }
            }
            unsafe {
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn run_tray(
    emit: impl Fn(TrayAction) + Send + 'static,
    english: Arc<AtomicBool>,
    ready: mpsc::SyncSender<Option<isize>>,
) {
    unsafe {
        let class_name = w!("FlowLensTrayWindow");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            lpszClassName: class_name,
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0,
            class_name,
            w!("FlowLensTray"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        if hwnd.is_null() {
            let _ = ready.send(None);
            return;
        }
        let icon = create_tray_hicon();
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        let ctx = Box::new(TrayContext {
            emit: Box::new(emit),
            icon,
            taskbar_created,
            english: english.clone(),
        });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(ctx) as isize);
        let data = notify_data(hwnd, icon, english.load(Ordering::Relaxed));
        if Shell_NotifyIconW(NIM_ADD, &data) == 0 {
            DestroyWindow(hwnd);
            let _ = ready.send(None);
            return;
        }
        let _ = ready.send(Some(hwnd as isize));

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_notification_uses_existing_icon_and_localized_text() {
        let tray = notify_data(null_mut(), null_mut(), false);
        for (english, title) in [(false, "发现新版本"), (true, "update available")] {
            let data = update_notification(tray.hWnd, english, "1.2.3");
            assert_eq!(data.uID, tray.uID);
            assert_eq!(data.uFlags, NIF_INFO);
            assert!(
                String::from_utf16(&data.szInfoTitle)
                    .unwrap()
                    .contains(title)
            );
            assert!(String::from_utf16(&data.szInfo).unwrap().contains("1.2.3"));
        }
    }

    #[test]
    fn wide_field_keeps_terminator_and_complete_characters() {
        assert_eq!(wide_field::<4>("abcd"), [97, 98, 99, 0]);
        assert_eq!(wide_field::<4>("ab🚀"), [97, 98, 0, 0]);
    }
}
