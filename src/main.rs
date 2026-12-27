#![windows_subsystem = "windows"]

mod actions;
mod config;
mod gesture;
mod raw_input;
mod tray;

use crate::actions::ActionDispatcher;
use crate::config::Config;
use crate::gesture::GestureEngine;
use crate::raw_input::RawTouchpadReader;
use crate::tray::{
    open_config_in_editor, show_context_menu, toggle_autostart, TrayIcon, CMD_EXIT,
    CMD_OPEN_CONFIG, CMD_RELOAD_CONFIG, CMD_TOGGLE_AUTOSTART, CMD_TOGGLE_ENABLED, WM_TRAY_ICON,
};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetMessageW,
    KillTimer, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetCursorPos, SetTimer,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HHOOK, MSG, WH_MOUSE_LL, WM_COMMAND,
    WM_DESTROY, WM_INPUT, WM_LBUTTONDBLCLK, WM_MOUSEMOVE, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
};

const TIMER_SAFETY_ID: usize = 1;

static SUPPRESS_CURSOR: AtomicBool = AtomicBool::new(false);

struct AppState {
    config_path: PathBuf,
    config: Config,
    reader: RawTouchpadReader,
    engine: GestureEngine,
    dispatcher: ActionDispatcher,
    tray: Option<TrayIcon>,
    anchor_cursor: Option<POINT>,
    taskbar_created_msg: u32,
}

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let inspect_mode = args.iter().any(|a| a == "--inspect" || a == "-i" || a == "--debug");
    let test_osd = args.iter().any(|a| a == "--test-osd");

    if inspect_mode || test_osd {
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }

    if test_osd {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_MULTITHREADED,
            );
        }
        match crate::actions::trigger_native_brightness_osd() {
            Ok(()) => println!("Native Windows brightness OSD triggered successfully!"),
            Err(e) => eprintln!("Native Windows brightness OSD error: {e}"),
        }
        unsafe {
            windows::Win32::System::Com::CoUninitialize();
        }
        return;
    }

    if inspect_mode {
        println!("Trackpad Edge Gestures — Inspect Mode (Ctrl+C to stop)");
    }

    // Prevent multiple background instances (except allow inspect if user wants)
    let _single_instance_mutex = if !inspect_mode {
        let name = utf16("Local\\TrackpadEdgeGesturesSingleInstanceMutex");
        let handle = unsafe { CreateMutexW(None, true, PCWSTR(name.as_ptr())) };
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            return;
        }
        handle.ok()
    } else {
        None
    };

    let config_path = Config::config_path();
    let config = Config::load_or_create(&config_path);
    if inspect_mode {
        println!("Loaded config: {}", config_path.display());
    }

    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let class_name = utf16("TrackpadEdgeMessageWindow");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&wc);
    }

    // Standard hidden top-level window (NOT HWND_MESSAGE, so we also receive TaskbarCreated broadcasts)
    let hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(utf16("TrackpadEdge").as_ptr()),
            Default::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        )
        .expect("CreateWindowExW failed")
    };

    if let Err(err) = RawTouchpadReader::register(hwnd) {
        eprintln!("{err}");
        return;
    }

    let taskbar_created_msg =
        unsafe { RegisterWindowMessageW(PCWSTR(utf16("TaskbarCreated").as_ptr())) };

    let enabled = config.general.enabled;
    let dispatcher = ActionDispatcher::start(config.clone(), inspect_mode);
    let tray = if inspect_mode {
        None
    } else {
        Some(TrayIcon::new(hwnd, enabled))
    };

    APP.with(|cell| {
        *cell.borrow_mut() = Some(AppState {
            config_path,
            config,
            reader: RawTouchpadReader::new(inspect_mode),
            engine: GestureEngine::new(enabled, inspect_mode),
            dispatcher,
            tray,
            anchor_cursor: None,
            taskbar_created_msg,
        });
    });

    // Install low-level mouse hook for zero-jitter cursor suppression during edge gestures
    let mouse_hook: HHOOK = unsafe {
        SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), hinstance, 0)
            .unwrap_or_default()
    };

    // Safety timer to guarantee cursor lock is always released if touchpad stops reporting
    unsafe {
        let _ = SetTimer(hwnd, TIMER_SAFETY_ID, 150, None);
    }

    if inspect_mode {
        println!("Listening for Precision Touchpad events... Slide along any edge!");
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Clean shutdown
    SUPPRESS_CURSOR.store(false, Ordering::SeqCst);
    unsafe {
        let _ = KillTimer(hwnd, TIMER_SAFETY_ID);
        if !mouse_hook.is_invalid() {
            let _ = UnhookWindowsHookEx(mouse_hook);
        }
    }
    APP.with(|cell| {
        if let Some(state) = cell.borrow_mut().take() {
            state.dispatcher.shutdown();
            drop(state.tray);
        }
    });
}

unsafe extern "system" fn low_level_mouse_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && wparam.0 as u32 == WM_MOUSEMOVE && SUPPRESS_CURSOR.load(Ordering::Relaxed) {
        // Swallow mouse movement while an edge gesture is arming or active
        return LRESULT(1);
    }
    CallNextHookEx(None, code, wparam, lparam)
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_INPUT => {
            APP.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(state) = borrow.as_mut() else {
                    return;
                };

                let was_suppressing = state.engine.should_suppress_cursor(&state.config);
                let frames = state.reader.process_wm_input(lparam.0);
                for frame in frames {
                    let events = state.engine.process_frame(&frame, &state.config);
                    for evt in events {
                        state.dispatcher.dispatch(evt);
                    }
                }

                let now_suppressing = state.engine.should_suppress_cursor(&state.config);
                if !was_suppressing && now_suppressing {
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_ok() {
                        state.anchor_cursor = Some(pt);
                    }
                    SUPPRESS_CURSOR.store(true, Ordering::Relaxed);
                } else if was_suppressing && !now_suppressing {
                    SUPPRESS_CURSOR.store(false, Ordering::Relaxed);
                    state.anchor_cursor = None;
                } else if now_suppressing && !state.engine.is_arming() {
                    // Snap back once if 1px slipped through right as arming started
                    if let Some(pt) = state.anchor_cursor.take() {
                        let _ = SetCursorPos(pt.x, pt.y);
                    }
                }
            });
            LRESULT(0)
        }

        WM_TIMER if wparam.0 == TIMER_SAFETY_ID => {
            APP.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(state) = borrow.as_mut() else {
                    return;
                };
                if let Some(evt) = state.engine.check_timeout(&state.config) {
                    state.dispatcher.dispatch(evt);
                }
                if !state.engine.should_suppress_cursor(&state.config) {
                    SUPPRESS_CURSOR.store(false, Ordering::Relaxed);
                    state.anchor_cursor = None;
                }
            });
            LRESULT(0)
        }

        WM_TRAY_ICON => {
            let mouse_msg = lparam.0 as u32;
            if mouse_msg == WM_RBUTTONUP {
                // CRITICAL: read `enabled` and drop the RefCell borrow BEFORE calling
                // TrackPopupMenuEx, which runs a nested modal message loop that re-enters wnd_proc.
                let enabled_opt = APP.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .map(|state| state.engine.is_enabled())
                });
                if let Some(enabled) = enabled_opt {
                    show_context_menu(hwnd, enabled);
                }
            } else if mouse_msg == WM_LBUTTONDBLCLK {
                toggle_enabled();
            }
            LRESULT(0)
        }

        WM_COMMAND => {
            let cmd = (wparam.0 & 0xFFFF) as usize;
            match cmd {
                CMD_TOGGLE_ENABLED => toggle_enabled(),
                CMD_OPEN_CONFIG => {
                    let path_opt = APP.with(|cell| {
                        cell.borrow().as_ref().map(|s| s.config_path.clone())
                    });
                    if let Some(path) = path_opt {
                        open_config_in_editor(&path);
                    }
                }
                CMD_RELOAD_CONFIG => {
                    APP.with(|cell| {
                        if let Some(state) = cell.borrow_mut().as_mut() {
                            let new_cfg = Config::load_or_create(&state.config_path);
                            let enabled = new_cfg.general.enabled;
                            if let Some(evt) = state.engine.set_enabled(enabled) {
                                state.dispatcher.dispatch(evt);
                            }
                            if !enabled {
                                SUPPRESS_CURSOR.store(false, Ordering::Relaxed);
                            }
                            state.dispatcher.update_config(new_cfg.clone());
                            state.config = new_cfg;
                            if let Some(tray) = state.tray.as_mut() {
                                tray.update(enabled);
                            }
                        }
                    });
                }
                CMD_TOGGLE_AUTOSTART => {
                    toggle_autostart();
                }
                CMD_EXIT => {
                    PostQuitMessage(0);
                }
                _ => {}
            }
            LRESULT(0)
        }

        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }

        _ => {
            // Re-register tray icon if Explorer restarted
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if msg == state.taskbar_created_msg && state.taskbar_created_msg != 0 {
                        let enabled = state.engine.is_enabled();
                        if let Some(tray) = state.tray.as_mut() {
                            tray.add(enabled);
                        }
                    }
                }
            });
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

fn toggle_enabled() {
    APP.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            let new_enabled = !state.engine.is_enabled();
            if let Some(evt) = state.engine.set_enabled(new_enabled) {
                state.dispatcher.dispatch(evt);
            }
            if !new_enabled {
                SUPPRESS_CURSOR.store(false, Ordering::Relaxed);
                state.anchor_cursor = None;
            }
            if let Some(tray) = state.tray.as_mut() {
                tray.update(new_enabled);
            }
        }
    });
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
