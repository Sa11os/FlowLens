//! Executable icons are a local, best-effort desktop enhancement. Nothing
//! here runs in the SYSTEM collector, persists paths, or accesses a network URL.
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    os::windows::fs::MetadataExt,
    path::Path,
    ptr::null_mut,
    sync::mpsc::{self, Receiver, SyncSender},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Graphics::Gdi::*,
    Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW},
    System::WindowsProgramming::DRIVE_FIXED,
    UI::{
        Shell::ExtractIconExW,
        WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx, HICON},
    },
};

mod pixels;
use pixels::{PIXELS, SIZE, encode, rgba};
const MAX_NAMES: usize = 128;
const MAX_CACHE: usize = 256;
const REFRESH: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(60);
type Icons = HashMap<String, String>;

/// A fixed-drive process image only, not UNC, alternate data stream, or shell
/// association. Reject reparse components before extracting executable resources.
fn local_executable(path: &str) -> bool {
    let b = path.as_bytes();
    if b.len() < 4
        || !b[0].is_ascii_alphabetic()
        || b[1] != b':'
        || b[2] != b'\\'
        || b[3..].contains(&b':')
        || path.contains('\0')
        || !Path::new(path)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    {
        return false;
    }
    let root = [b[0] as u16, b':' as u16, b'\\' as u16, 0];
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return false;
    }
    Path::new(path)
        .ancestors()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .all(|p| {
            std::fs::symlink_metadata(p)
                .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
        })
}

struct OwnedIcon(HICON);
impl Drop for OwnedIcon {
    fn drop(&mut self) {
        unsafe {
            DestroyIcon(self.0);
        }
    }
}

fn render(icon: HICON) -> Option<Vec<u8>> {
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SIZE as i32,
                biHeight: -(SIZE as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bitmap);
        if old.is_null() || old as isize == -1 {
            DeleteObject(bitmap);
            DeleteDC(dc);
            return None;
        }
        SetStretchBltMode(dc, HALFTONE as i32);
        SetBrushOrgEx(dc, 0, 0, null_mut());
        let draw = |background: u8| -> Option<Vec<u8>> {
            // DIB is exclusively owned by this DC; flush between CPU and GDI.
            GdiFlush();
            let memory = std::slice::from_raw_parts_mut(bits.cast::<u8>(), PIXELS);
            memory.fill(background);
            if DrawIconEx(
                dc,
                0,
                0,
                icon,
                SIZE as i32,
                SIZE as i32,
                0,
                null_mut(),
                DI_NORMAL,
            ) == 0
            {
                return None;
            }
            GdiFlush();
            Some(std::slice::from_raw_parts(bits.cast::<u8>(), PIXELS).to_vec())
        };
        let result = draw(0).and_then(|black| draw(255).map(|white| rgba(&black, &white)));
        SelectObject(dc, old);
        DeleteObject(bitmap);
        DeleteDC(dc);
        result
    }
}

/// Caller must have already verified `local_executable(path)`.
fn extract(path: &str) -> Option<String> {
    let wide = path.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let mut large = null_mut();
    let mut small = null_mut();
    let count = unsafe { ExtractIconExW(wide.as_ptr(), 0, &mut large, &mut small, 1) };
    let large = (!large.is_null()).then_some(OwnedIcon(large));
    let small = (!small.is_null()).then_some(OwnedIcon(small));
    if count == 0 || count == u32::MAX {
        return None;
    }
    let icon = large.or(small)?;
    encode(&render(icon.0)?)
}

struct Entry {
    image: Option<String>,
    checked: Instant,
    modified: Option<std::time::SystemTime>,
}

fn resolve(names: Vec<String>, cache: &mut HashMap<String, Entry>) -> Icons {
    let names: HashSet<_> = names.into_iter().collect();
    let mut processes = HashMap::new();
    crate::network::find_active(&names, &mut processes);
    let mut paths = HashMap::<String, HashSet<String>>::new();
    for (_, (name, path)) in processes {
        let key = name.to_lowercase();
        if names.contains(&key)
            && let Some(path) = path
        {
            paths.entry(key).or_default().insert(path);
        }
    }
    let mut result = Icons::new();
    for (name, candidates) in paths {
        // The existing network totals group by executable name. If multiple
        // different images share that name, a guessed icon would mislead.
        if candidates.len() != 1 {
            continue;
        }
        let path = candidates.into_iter().next().unwrap();
        if !local_executable(&path) {
            continue;
        }
        let modified = std::fs::metadata(&path)
            .ok()
            .and_then(|m| m.modified().ok());
        let key = path.to_lowercase();
        let fresh = cache.get(&key).is_some_and(|e| {
            e.modified == modified && (e.image.is_some() || e.checked.elapsed() < RETRY)
        });
        if !fresh {
            if cache.len() >= MAX_CACHE && !cache.contains_key(&key) {
                cache.clear();
            }
            cache.insert(
                key.clone(),
                Entry {
                    image: extract(&path),
                    checked: Instant::now(),
                    modified,
                },
            );
        }
        if let Some(image) = cache.get(&key).and_then(|e| e.image.as_ref()) {
            result.insert(name, image.clone());
        }
    }
    result
}

pub struct DesktopIcons {
    submit: SyncSender<Vec<String>>,
    receive: Receiver<Icons>,
    current: Icons,
    next: Instant,
}
impl DesktopIcons {
    pub fn new() -> Option<Self> {
        let (submit, work) = mpsc::sync_channel::<Vec<String>>(1);
        let (finish, receive) = mpsc::sync_channel::<Icons>(1);
        std::thread::Builder::new()
            .name("desktop-icons".into())
            .spawn(move || {
                let mut cache = HashMap::new();
                while let Ok(names) = work.recv() {
                    if finish.send(resolve(names, &mut cache)).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            submit,
            receive,
            current: Icons::new(),
            next: Instant::now(),
        })
    }
    pub fn update(&mut self, value: &mut Value) {
        let mut changed = false;
        while let Ok(icons) = self.receive.try_recv() {
            changed |= self.current != icons;
            self.current = icons;
        }
        if Instant::now() >= self.next {
            let names = value["apps"]
                .as_array()
                .into_iter()
                .flatten()
                .take(MAX_NAMES)
                .filter_map(|a| a["name"].as_str())
                .map(str::to_lowercase)
                .collect();
            if self.submit.try_send(names).is_ok() {
                self.next = Instant::now() + REFRESH;
            }
        }
        // Do not re-send unchanged PNG bytes with every second of traffic.
        if changed {
            value["icons"] = json!(self.current);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_non_local_paths_before_io() {
        assert!(!local_executable(r"\\other\share\app.exe"));
        assert!(!local_executable(r"C:\app.exe:stream"));
        assert!(!local_executable("app.exe"));
    }
}
