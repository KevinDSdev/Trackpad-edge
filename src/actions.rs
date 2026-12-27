use crate::config::{ActionKind, Config, ScrubMode};
use crate::gesture::GestureEvent;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{IUnknown, Interface, BSTR, GUID, HRESULT, PCWSTR, VARIANT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoInitializeSecurity, CoSetProxyBlanket, CoUninitialize,
    CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, EOAC_NONE,
    RPC_C_AUTHN_LEVEL_CALL, RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_WHEEL, MOUSEINPUT, VIRTUAL_KEY, VK_J, VK_L,
    VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PREV_TRACK,
    VK_RIGHT, VK_TAB, VK_VOLUME_DOWN, VK_VOLUME_UP,
};

enum WorkerMsg {
    Gesture(GestureEvent),
    UpdateConfig(Config),
    Shutdown,
}

pub struct ActionDispatcher {
    tx: Sender<WorkerMsg>,
}

impl ActionDispatcher {
    pub fn start(initial_config: Config, inspect_mode: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("action-worker".into())
            .spawn(move || run_worker(rx, initial_config, inspect_mode))
            .expect("failed to spawn action worker");
        Self { tx }
    }

    pub fn dispatch(&self, event: GestureEvent) {
        let _ = self.tx.send(WorkerMsg::Gesture(event));
    }

    pub fn update_config(&self, config: Config) {
        let _ = self.tx.send(WorkerMsg::UpdateConfig(config));
    }

    pub fn shutdown(&self) {
        let _ = self.tx.send(WorkerMsg::Shutdown);
    }
}

fn run_worker(rx: Receiver<WorkerMsg>, mut config: Config, inspect_mode: bool) {
    let mut brightness = WmiBrightness::new();
    let mut alt_tab_held = false;

    while let Ok(msg) = rx.recv() {
        match msg {
            WorkerMsg::Shutdown => {
                if alt_tab_held {
                    send_key_up(VK_LMENU);
                }
                break;
            }
            WorkerMsg::UpdateConfig(new_cfg) => {
                config = new_cfg;
            }
            WorkerMsg::Gesture(evt) => match evt {
                GestureEvent::Step { edge, direction } => {
                    let edge_cfg = config.edge(edge);
                    if inspect_mode {
                        println!(
                            "[ACTION] {} edge -> {:?} (dir={:+})",
                            edge.name(),
                            edge_cfg.action,
                            direction
                        );
                    }
                    match edge_cfg.action {
                        ActionKind::Volume => {
                            let vk = if direction > 0 {
                                VK_VOLUME_UP
                            } else {
                                VK_VOLUME_DOWN
                            };
                            tap_key(vk);
                        }
                        ActionKind::Brightness => {
                            let delta = direction * edge_cfg.brightness_step.clamp(1, 25);
                            match brightness.adjust(delta) {
                                Ok(_new_level) => {
                                    if config.general.brightness_osd {
                                        if let Err(err) = trigger_native_brightness_osd() {
                                            if inspect_mode {
                                                eprintln!("[BRIGHTNESS OSD] error: {err}");
                                            }
                                        }
                                    }
                                }
                                Err(err) => {
                                    if inspect_mode {
                                        eprintln!("[BRIGHTNESS] error: {err}");
                                    }
                                }
                            }
                        }
                        ActionKind::Scrub => match edge_cfg.scrub_mode {
                            ScrubMode::Arrows => {
                                tap_key(if direction > 0 { VK_RIGHT } else { VK_LEFT });
                            }
                            ScrubMode::JL => {
                                tap_key(if direction > 0 { VK_L } else { VK_J });
                            }
                            ScrubMode::MediaTrack => {
                                tap_key(if direction > 0 {
                                    VK_MEDIA_NEXT_TRACK
                                } else {
                                    VK_MEDIA_PREV_TRACK
                                });
                            }
                            ScrubMode::HScroll => {
                                send_wheel(true, direction * 120);
                            }
                        },
                        ActionKind::VirtualDesktop => {
                            let arrow = if direction > 0 { VK_RIGHT } else { VK_LEFT };
                            send_chord(&[VK_LWIN, VK_LCONTROL], arrow);
                        }
                        ActionKind::AltTab => {
                            if !alt_tab_held {
                                send_key_down(VK_LMENU);
                                alt_tab_held = true;
                            }
                            if direction > 0 {
                                tap_key(VK_TAB);
                            } else {
                                send_chord(&[VK_LSHIFT], VK_TAB);
                            }
                        }
                        ActionKind::Scroll => {
                            send_wheel(false, direction * 120);
                        }
                        ActionKind::None => {}
                    }
                }
                GestureEvent::End { edge } => {
                    if alt_tab_held && config.edge(edge).action == ActionKind::AltTab {
                        send_key_up(VK_LMENU);
                        alt_tab_held = false;
                        if inspect_mode {
                            println!("[ACTION] Released Alt-Tab");
                        }
                    }
                }
            },
        }
    }
}

fn key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    let mut flags = Default::default();
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    if matches!(
        vk,
        VK_LEFT
            | VK_RIGHT
            | VK_LWIN
            | VK_VOLUME_UP
            | VK_VOLUME_DOWN
            | VK_MEDIA_NEXT_TRACK
            | VK_MEDIA_PREV_TRACK
    ) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send_key_down(vk: VIRTUAL_KEY) {
    let inputs = [key_input(vk, false)];
    unsafe {
        SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

fn send_key_up(vk: VIRTUAL_KEY) {
    let inputs = [key_input(vk, true)];
    unsafe {
        SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

fn tap_key(vk: VIRTUAL_KEY) {
    let inputs = [key_input(vk, false), key_input(vk, true)];
    unsafe {
        SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

fn send_chord(modifiers: &[VIRTUAL_KEY], key: VIRTUAL_KEY) {
    let mut inputs = Vec::with_capacity(modifiers.len() * 2 + 2);
    for &m in modifiers {
        inputs.push(key_input(m, false));
    }
    inputs.push(key_input(key, false));
    inputs.push(key_input(key, true));
    for &m in modifiers.iter().rev() {
        inputs.push(key_input(m, true));
    }
    unsafe {
        SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

fn send_wheel(horizontal: bool, delta: i32) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: delta as u32,
                dwFlags: if horizontal {
                    MOUSEEVENTF_HWHEEL
                } else {
                    MOUSEEVENTF_WHEEL
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        SendInput(&[input], size_of::<INPUT>() as i32);
    }
}

/// Fast in-process WMI brightness controller for laptop internal displays.
struct WmiBrightness {
    com_initialized: bool,
    services: Option<IWbemServices>,
    instance_path: Option<BSTR>,
    cached_level: Option<(i32, Instant)>,
}

impl WmiBrightness {
    fn new() -> Self {
        let com_initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
        if com_initialized {
            unsafe {
                let _ = CoInitializeSecurity(
                    None,
                    -1,
                    None,
                    None,
                    RPC_C_AUTHN_LEVEL_DEFAULT,
                    RPC_C_IMP_LEVEL_IMPERSONATE,
                    None,
                    EOAC_NONE,
                    None,
                );
            }
        }
        let mut this = Self {
            com_initialized,
            services: None,
            instance_path: None,
            cached_level: None,
        };
        let _ = this.ensure_connected();
        this
    }

    fn ensure_connected(&mut self) -> Result<(), String> {
        if self.services.is_some() && self.instance_path.is_some() {
            return Ok(());
        }
        unsafe {
            let locator: IWbemLocator =
                CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| format!("WbemLocator failed: {e}"))?;

            let services = locator
                .ConnectServer(
                    &BSTR::from("ROOT\\WMI"),
                    &BSTR::new(),
                    &BSTR::new(),
                    &BSTR::new(),
                    0,
                    &BSTR::new(),
                    None,
                )
                .map_err(|e| format!("ConnectServer ROOT\\WMI failed: {e}"))?;

            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
            .map_err(|e| format!("CoSetProxyBlanket failed: {e}"))?;

            // Discover active monitor instance path for WmiMonitorBrightnessMethods
            let enumerator = services
                .ExecQuery(
                    &BSTR::from("WQL"),
                    &BSTR::from("SELECT * FROM WmiMonitorBrightnessMethods"),
                    WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                    None,
                )
                .map_err(|e| format!("Query WmiMonitorBrightnessMethods failed: {e}"))?;

            let mut objs: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0u32;
            enumerator
                .Next(WBEM_INFINITE, &mut objs, &mut returned)
                .ok()
                .map_err(|e| format!("Enumerator Next failed: {e}"))?;

            if returned == 0 || objs[0].is_none() {
                return Err("No WmiMonitorBrightnessMethods instance found".into());
            }

            let obj = objs[0].as_ref().unwrap();
            let mut path_var = VARIANT::default();
            obj.Get(
                PCWSTR(utf16("__RELPATH").as_ptr()),
                0,
                &mut path_var,
                None,
                None,
            )
            .map_err(|e| format!("Get __RELPATH failed: {e}"))?;

            let relpath = BSTR::try_from(&path_var)
                .map_err(|e| format!("Convert __RELPATH to BSTR failed: {e}"))?;

            self.services = Some(services);
            self.instance_path = Some(relpath);
            Ok(())
        }
    }

    fn read_current(&mut self) -> Result<i32, String> {
        self.ensure_connected()?;
        let services = self.services.as_ref().unwrap();
        unsafe {
            let enumerator = services
                .ExecQuery(
                    &BSTR::from("WQL"),
                    &BSTR::from("SELECT CurrentBrightness FROM WmiMonitorBrightness"),
                    WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                    None,
                )
                .map_err(|e| format!("Query WmiMonitorBrightness failed: {e}"))?;

            let mut objs: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0u32;
            enumerator
                .Next(WBEM_INFINITE, &mut objs, &mut returned)
                .ok()
                .map_err(|e| format!("Next brightness failed: {e}"))?;

            let obj = objs[0]
                .as_ref()
                .ok_or_else(|| "No WmiMonitorBrightness instance".to_string())?;

            let mut val = VARIANT::default();
            obj.Get(
                PCWSTR(utf16("CurrentBrightness").as_ptr()),
                0,
                &mut val,
                None,
                None,
            )
            .map_err(|e| format!("Get CurrentBrightness failed: {e}"))?;

            let level = i32::try_from(&val)
                .or_else(|_| val.to_string().trim().parse::<i32>().map_err(|_| ()))
                .map_err(|_| "Decode CurrentBrightness failed".to_string())?;

            Ok(level.clamp(0, 100))
        }
    }

    fn set_level(&mut self, level: i32) -> Result<(), String> {
        self.ensure_connected()?;
        let services = self.services.as_ref().unwrap();
        let instance_path = self.instance_path.as_ref().unwrap();
        let clamped = level.clamp(0, 100) as u8;

        unsafe {
            let mut class_obj: Option<IWbemClassObject> = None;
            services
                .GetObject(
                    &BSTR::from("WmiMonitorBrightnessMethods"),
                    Default::default(),
                    None,
                    Some(&mut class_obj),
                    None,
                )
                .map_err(|e| format!("GetObject WmiMonitorBrightnessMethods failed: {e}"))?;
            let class_obj = class_obj.ok_or("Missing WmiMonitorBrightnessMethods class")?;

            let mut in_sig: Option<IWbemClassObject> = None;
            class_obj
                .GetMethod(
                    PCWSTR(utf16("WmiSetBrightness").as_ptr()),
                    0,
                    &mut in_sig,
                    std::ptr::null_mut(),
                )
                .map_err(|e| format!("GetMethod WmiSetBrightness failed: {e}"))?;
            let in_sig = in_sig.ok_or("Missing WmiSetBrightness signature")?;

            let in_params = in_sig
                .SpawnInstance(0)
                .map_err(|e| format!("SpawnInstance failed: {e}"))?;

            let timeout_var = VARIANT::from(0i32);
            in_params
                .Put(PCWSTR(utf16("Timeout").as_ptr()), 0, &timeout_var, 0)
                .map_err(|e| format!("Put Timeout failed: {e}"))?;

            let brightness_var = VARIANT::from(clamped);
            in_params
                .Put(PCWSTR(utf16("Brightness").as_ptr()), 0, &brightness_var, 0)
                .map_err(|e| format!("Put Brightness failed: {e}"))?;

            services
                .ExecMethod(
                    instance_path,
                    &BSTR::from("WmiSetBrightness"),
                    Default::default(),
                    None,
                    &in_params,
                    None,
                    None,
                )
                .map_err(|e| format!("ExecMethod WmiSetBrightness failed: {e}"))?;
        }
        Ok(())
    }

    fn adjust(&mut self, delta: i32) -> Result<i32, String> {
        // Refresh actual system brightness if cache is older than 1.5s
        let current = match self.cached_level {
            Some((lvl, ts)) if ts.elapsed() < Duration::from_millis(1500) => lvl,
            _ => self.read_current()?,
        };
        let target = (current + delta).clamp(0, 100);
        if target != current {
            self.set_level(target)?;
        }
        self.cached_level = Some((target, Instant::now()));
        Ok(target)
    }
}

impl Drop for WmiBrightness {
    fn drop(&mut self) {
        self.services = None;
        self.instance_path = None;
        if self.com_initialized {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Triggers the genuine built-in Windows 11 brightness OSD flyout via ImmersiveShell COM.
pub fn trigger_native_brightness_osd() -> Result<(), String> {
    // CLSID_ImmersiveShell: {C2F03A33-21F5-47FA-B4BB-156362A2F239}
    const CLSID_IMMERSIVE_SHELL: GUID = GUID::from_u128(0xC2F03A33_21F5_47FA_B4BB_156362A2F239);
    // IID_IServiceProvider: {6D5140C1-7436-11CE-8034-00AA006009FA}
    const IID_SERVICE_PROVIDER: GUID = GUID::from_u128(0x6D5140C1_7436_11CE_8034_00AA006009FA);
    // SID/IID for Shell Flyout Display: {41F9D2FB-7834-4AB6-8B1B-73E74064B465}
    const GUID_FLYOUT_DISP: GUID = GUID::from_u128(0x41F9D2FB_7834_4AB6_8B1B_73E74064B465);

    unsafe {
        let shell_unk: IUnknown =
            CoCreateInstance(&CLSID_IMMERSIVE_SHELL, None, CLSCTX_LOCAL_SERVER)
                .map_err(|e| format!("CoCreateInstance(ImmersiveShell) failed: {e}"))?;

        let mut sp_ptr: *mut c_void = std::ptr::null_mut();
        shell_unk
            .query(&IID_SERVICE_PROVIDER, &mut sp_ptr)
            .ok()
            .map_err(|e| format!("QI IServiceProvider failed: {e}"))?;
        if sp_ptr.is_null() {
            return Err("IServiceProvider pointer was null".into());
        }
        // Wrap in IUnknown so Release() is guaranteed on drop
        let sp_guard = IUnknown::from_raw(sp_ptr);

        // IServiceProvider::QueryService is vtable slot 3
        let sp_vtbl = *(sp_ptr as *const *const usize);
        let query_service: unsafe extern "system" fn(
            *mut c_void,
            *const GUID,
            *const GUID,
            *mut *mut c_void,
        ) -> HRESULT = std::mem::transmute(*sp_vtbl.add(3));

        let mut flyout_ptr: *mut c_void = std::ptr::null_mut();
        let hr = query_service(sp_ptr, &GUID_FLYOUT_DISP, &GUID_FLYOUT_DISP, &mut flyout_ptr);
        drop(sp_guard);
        hr.ok()
            .map_err(|e| format!("QueryService(FlyoutDisp) failed: {e}"))?;
        if flyout_ptr.is_null() {
            return Err("FlyoutDisp pointer was null".into());
        }
        let flyout_guard = IUnknown::from_raw(flyout_ptr);

        // IFlyoutDisplay::Show(flyout_id, flags) is vtable slot 3 (3 = Display Brightness OSD)
        let fl_vtbl = *(flyout_ptr as *const *const usize);
        let show_flyout: unsafe extern "system" fn(*mut c_void, i32, u32) -> HRESULT =
            std::mem::transmute(*fl_vtbl.add(3));

        let show_hr = show_flyout(flyout_ptr, 3, 0);
        drop(flyout_guard);
        show_hr
            .ok()
            .map_err(|e| format!("FlyoutDisp::Show(3, 0) failed: {e}"))
    }
}
