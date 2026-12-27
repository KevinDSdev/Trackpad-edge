use std::mem::size_of;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    PostMessageW, SetForegroundWindow, TrackPopupMenuEx, HICON, ICONINFO, MF_CHECKED, MF_SEPARATOR,
    MF_STRING, MF_UNCHECKED, SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON,
    WM_APP, WM_NULL,
};

pub const WM_TRAY_ICON: u32 = WM_APP + 1;

pub const CMD_TOGGLE_ENABLED: usize = 1001;
pub const CMD_OPEN_CONFIG: usize = 1002;
pub const CMD_RELOAD_CONFIG: usize = 1003;
pub const CMD_TOGGLE_AUTOSTART: usize = 1004;
pub const CMD_EXIT: usize = 1005;

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE_NAME: &str = "TrackpadEdge";

pub struct TrayIcon {
    hwnd: HWND,
    icon_active: HICON,
    icon_paused: HICON,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND, enabled: bool) -> Self {
        let icon_active = create_trackpad_icon(true);
        let icon_paused = create_trackpad_icon(false);
        let mut tray = Self {
            hwnd,
            icon_active,
            icon_paused,
            added: false,
        };
        tray.add(enabled);
        tray
    }

    pub fn add(&mut self, enabled: bool) {
        let nid = self.build_nid(enabled);
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                self.added = true;
            }
        }
    }

    pub fn update(&mut self, enabled: bool) {
        let nid = self.build_nid(enabled);
        unsafe {
            if self.added {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            } else if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                self.added = true;
            }
        }
    }

    fn build_nid(&self, enabled: bool) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: if enabled {
                self.icon_active
            } else {
                self.icon_paused
            },
            ..Default::default()
        };

        let tip = if enabled {
            "Trackpad Edge Gestures (Active)"
        } else {
            "Trackpad Edge Gestures (Paused)"
        };
        let encoded: Vec<u16> = tip.encode_utf16().collect();
        let copy_len = encoded.len().min(nid.szTip.len() - 1);
        nid.szTip[..copy_len].copy_from_slice(&encoded[..copy_len]);
        nid
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        unsafe {
            if self.added {
                let nid = NOTIFYICONDATAW {
                    cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: self.hwnd,
                    uID: 1,
                    ..Default::default()
                };
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            if !self.icon_active.is_invalid() {
                let _ = DestroyIcon(self.icon_active);
            }
            if !self.icon_paused.is_invalid() {
                let _ = DestroyIcon(self.icon_paused);
            }
        }
    }
}

pub fn show_context_menu(hwnd: HWND, enabled: bool) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };

        let enabled_flags = MF_STRING | if enabled { MF_CHECKED } else { MF_UNCHECKED };
        let autostart_flags = MF_STRING
            | if is_autostart_enabled() {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };

        let _ = AppendMenuW(
            menu,
            enabled_flags,
            CMD_TOGGLE_ENABLED,
            PCWSTR(utf16("Enabled").as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            CMD_OPEN_CONFIG,
            PCWSTR(utf16("Open config.toml").as_ptr()),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            CMD_RELOAD_CONFIG,
            PCWSTR(utf16("Reload Config").as_ptr()),
        );
        let _ = AppendMenuW(
            menu,
            autostart_flags,
            CMD_TOGGLE_AUTOSTART,
            PCWSTR(utf16("Start with Windows").as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            CMD_EXIT,
            PCWSTR(utf16("Exit").as_ptr()),
        );

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenuEx(
            menu,
            (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        );
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
    }
}

pub fn open_config_in_editor(path: &Path) {
    let verb = utf16("open");
    let file = utf16(&path.to_string_lossy());
    unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn is_autostart_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(utf16(RUN_SUBKEY).as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let exists = RegQueryValueExW(
            hkey,
            PCWSTR(utf16(RUN_VALUE_NAME).as_ptr()),
            None,
            None,
            None,
            None,
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        exists
    }
}

pub fn toggle_autostart() {
    let enable = !is_autostart_enabled();
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(utf16(RUN_SUBKEY).as_ptr()),
            0,
            KEY_WRITE,
            &mut hkey,
        )
        .is_err()
        {
            return;
        }

        if enable {
            if let Ok(exe) = std::env::current_exe() {
                let cmd = format!("\"{}\"", exe.to_string_lossy());
                let wide = utf16(&cmd);
                let bytes =
                    std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
                let _ = RegSetValueExW(
                    hkey,
                    PCWSTR(utf16(RUN_VALUE_NAME).as_ptr()),
                    0,
                    REG_SZ,
                    Some(bytes),
                );
            }
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR(utf16(RUN_VALUE_NAME).as_ptr()));
        }
        let _ = RegCloseKey(hkey);
    }
}

/// Procedurally generates a crisp 32x32 RGBA touchpad icon with highlighted edge bars.
fn create_trackpad_icon(active: bool) -> HICON {
    const W: usize = 32;
    const H: usize = 32;
    let mut pixels = [0u32; W * H]; // BGRA premultiplied

    let bg: u32 = if active { 0xFF232730 } else { 0xFF2B2B2B };
    let border: u32 = if active { 0xFF5A657A } else { 0xFF555555 };
    let accent_v: u32 = if active { 0xFF38BDF8 } else { 0xFF777777 }; // Cyan edge bars
    let accent_h: u32 = if active { 0xFF34D399 } else { 0xFF6A6A6A }; // Emerald top/bottom bars

    for y in 0..H {
        for x in 0..W {
            // Outer rounded touchpad rectangle: x in [2..30), y in [4..28)
            if x < 2 || x >= 30 || y < 4 || y >= 28 {
                continue;
            }
            // Round corners by skipping 1px corners
            let is_corner = (x == 2 || x == 29) && (y == 4 || y == 27);
            if is_corner {
                continue;
            }

            let is_border = x == 2 || x == 29 || y == 4 || y == 27;
            let is_left_bar = (x == 5 || x == 6) && (9..=22).contains(&y);
            let is_right_bar = (x == 25 || x == 26) && (9..=22).contains(&y);
            let is_top_bar = (y == 7 || y == 8) && (10..=21).contains(&x);

            pixels[y * W + x] = if is_border {
                border
            } else if is_left_bar || is_right_bar {
                accent_v
            } else if is_top_bar {
                accent_h
            } else {
                bg
            };
        }
    }

    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: W as i32,
                biHeight: -(H as i32), // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbm_color: HBITMAP = match CreateDIBSection(
            None,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits_ptr,
            None,
            0,
        ) {
            Ok(bmp) => bmp,
            Err(_) => return HICON::default(),
        };

        if !bits_ptr.is_null() {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits_ptr as *mut u32, W * H);
        }

        let mask_bytes = [0u8; (W * H) / 8];
        let hbm_mask = CreateBitmap(W as i32, H as i32, 1, 1, Some(mask_bytes.as_ptr() as _));

        let ii = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let icon = CreateIconIndirect(&ii).unwrap_or_default();

        let _ = DeleteObject(hbm_color);
        let _ = DeleteObject(hbm_mask);
        icon
    }
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
