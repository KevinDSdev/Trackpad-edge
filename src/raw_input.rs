use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use windows::Win32::Devices::HumanInterfaceDevice::{
    HidP_GetCaps, HidP_GetUsageValue, HidP_GetUsages, HidP_GetValueCaps, HidP_Input, HIDP_CAPS,
    HIDP_VALUE_CAPS, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, RegisterRawInputDevices, HRAWINPUT, RAWINPUT,
    RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK, RIDI_PREPARSEDDATA, RID_INPUT, RIM_TYPEHID,
};

const HID_USAGE_PAGE_GENERIC: u16 = 0x01;
const HID_USAGE_GENERIC_X: u16 = 0x30;
const HID_USAGE_GENERIC_Y: u16 = 0x31;

const HID_USAGE_PAGE_DIGITIZER: u16 = 0x0D;
const HID_USAGE_DIGITIZER_TOUCH_PAD: u16 = 0x05;
const HID_USAGE_DIGITIZER_TIP_SWITCH: u16 = 0x42;
const HID_USAGE_DIGITIZER_CONFIDENCE: u16 = 0x47;
const HID_USAGE_DIGITIZER_CONTACT_ID: u16 = 0x51;
const HID_USAGE_DIGITIZER_CONTACT_COUNT: u16 = 0x54;

#[derive(Debug, Clone, Copy)]
pub struct TouchContact {
    pub id: u32,
    /// Normalized X in [0.0, 1.0] (0.0 = left edge, 1.0 = right edge)
    pub x: f32,
    /// Normalized Y in [0.0, 1.0] (0.0 = top edge, 1.0 = bottom edge)
    pub y: f32,
    pub tip_down: bool,
    pub confident: bool,
}

#[derive(Debug, Clone)]
pub struct TouchFrame {
    pub contacts: Vec<TouchContact>,
}

#[derive(Debug, Clone)]
struct ContactCollection {
    link_collection: u16,
    x_min: i32,
    x_max: i32,
    y_min: i32,
    y_max: i32,
    has_contact_id: bool,
}

struct TouchpadDevice {
    preparsed_data: Vec<u8>,
    contact_count_collection: Option<u16>,
    collections: Vec<ContactCollection>,
    expected_contacts: usize,
    pending_contacts: Vec<TouchContact>,
}

pub struct RawTouchpadReader {
    devices: HashMap<isize, Option<TouchpadDevice>>,
    raw_buf: Vec<u8>,
    inspect_mode: bool,
}

impl RawTouchpadReader {
    pub fn new(inspect_mode: bool) -> Self {
        Self {
            devices: HashMap::new(),
            raw_buf: Vec::with_capacity(256),
            inspect_mode,
        }
    }

    pub fn register(hwnd: HWND) -> Result<(), String> {
        let rid = RAWINPUTDEVICE {
            usUsagePage: HID_USAGE_PAGE_DIGITIZER,
            usUsage: HID_USAGE_DIGITIZER_TOUCH_PAD,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        };
        unsafe {
            RegisterRawInputDevices(&[rid], size_of::<RAWINPUTDEVICE>() as u32)
                .map_err(|e| format!("RegisterRawInputDevices failed: {e}"))
        }
    }

    /// Process a WM_INPUT message and return zero or more completed TouchFrames.
    pub fn process_wm_input(&mut self, lparam: isize) -> Vec<TouchFrame> {
        let hraw = HRAWINPUT(lparam as *mut c_void);
        let mut size: u32 = 0;

        unsafe {
            let res = GetRawInputData(
                hraw,
                RID_INPUT,
                None,
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            );
            if res == u32::MAX || size == 0 {
                return Vec::new();
            }

            if self.raw_buf.len() < size as usize {
                self.raw_buf.resize(size as usize, 0);
            }

            let read = GetRawInputData(
                hraw,
                RID_INPUT,
                Some(self.raw_buf.as_mut_ptr() as *mut c_void),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            );
            if read == u32::MAX || (read as usize) < size_of::<RAWINPUTHEADER>() {
                return Vec::new();
            }
        }

        let header = unsafe { *(self.raw_buf.as_ptr() as *const RAWINPUTHEADER) };
        if header.dwType != RIM_TYPEHID.0 {
            return Vec::new();
        }

        let device_key = header.hDevice.0 as isize;
        let inspect = self.inspect_mode;
        let device_opt = self
            .devices
            .entry(device_key)
            .or_insert_with(|| init_touchpad_device(header.hDevice, inspect));

        let Some(device) = device_opt.as_mut() else {
            return Vec::new();
        };

        // Extract RAWHID header (dwSizeHid, dwCount) and raw report bytes
        let raw_ptr = self.raw_buf.as_ptr() as *const RAWINPUT;
        let (size_hid, count, data_offset) = unsafe {
            let hid = &(*raw_ptr).data.hid;
            let base = raw_ptr as usize;
            let data_ptr = hid.bRawData.as_ptr() as usize;
            (hid.dwSizeHid as usize, hid.dwCount as usize, data_ptr - base)
        };

        if size_hid == 0 || count == 0 || data_offset + size_hid * count > self.raw_buf.len() {
            return Vec::new();
        }

        let mut frames = Vec::new();
        for i in 0..count {
            let start = data_offset + i * size_hid;
            let report = &mut self.raw_buf[start..start + size_hid];
            if let Some(frame) = device.parse_report(report) {
                frames.push(frame);
            }
        }
        frames
    }
}

fn init_touchpad_device(hdevice: HANDLE, inspect_mode: bool) -> Option<TouchpadDevice> {
    let mut size: u32 = 0;
    unsafe {
        if GetRawInputDeviceInfoW(hdevice, RIDI_PREPARSEDDATA, None, &mut size) == u32::MAX
            || size == 0
        {
            return None;
        }
    }

    let mut preparsed = vec![0u8; size as usize];
    unsafe {
        if GetRawInputDeviceInfoW(
            hdevice,
            RIDI_PREPARSEDDATA,
            Some(preparsed.as_mut_ptr() as *mut c_void),
            &mut size,
        ) == u32::MAX
        {
            return None;
        }
    }

    let ppd = PHIDP_PREPARSED_DATA(preparsed.as_mut_ptr() as isize);
    let mut caps = HIDP_CAPS::default();
    if unsafe { HidP_GetCaps(ppd, &mut caps) }.is_err() {
        return None;
    }

    // Verify this is actually a Digitizer Touchpad
    if caps.UsagePage != HID_USAGE_PAGE_DIGITIZER || caps.Usage != HID_USAGE_DIGITIZER_TOUCH_PAD {
        return None;
    }

    let mut value_caps_len = caps.NumberInputValueCaps;
    let mut value_caps = vec![HIDP_VALUE_CAPS::default(); value_caps_len as usize];
    if value_caps_len > 0 {
        if unsafe {
            HidP_GetValueCaps(
                HidP_Input,
                value_caps.as_mut_ptr(),
                &mut value_caps_len,
                ppd,
            )
        }
        .is_err()
        {
            return None;
        }
        value_caps.truncate(value_caps_len as usize);
    }

    let mut contact_count_collection = None;
    // Map link_collection -> (x_range, y_range, has_contact_id)
    let mut col_map: HashMap<u16, (Option<(i32, i32)>, Option<(i32, i32)>, bool)> = HashMap::new();

    for vc in &value_caps {
        let usage = unsafe {
            if vc.IsRange.as_bool() {
                vc.Anonymous.Range.UsageMin
            } else {
                vc.Anonymous.NotRange.Usage
            }
        };

        if vc.UsagePage == HID_USAGE_PAGE_DIGITIZER && usage == HID_USAGE_DIGITIZER_CONTACT_COUNT {
            contact_count_collection = Some(vc.LinkCollection);
        } else if vc.UsagePage == HID_USAGE_PAGE_GENERIC && usage == HID_USAGE_GENERIC_X {
            let entry = col_map.entry(vc.LinkCollection).or_insert((None, None, false));
            entry.0 = Some((vc.LogicalMin, vc.LogicalMax));
        } else if vc.UsagePage == HID_USAGE_PAGE_GENERIC && usage == HID_USAGE_GENERIC_Y {
            let entry = col_map.entry(vc.LinkCollection).or_insert((None, None, false));
            entry.1 = Some((vc.LogicalMin, vc.LogicalMax));
        } else if vc.UsagePage == HID_USAGE_PAGE_DIGITIZER && usage == HID_USAGE_DIGITIZER_CONTACT_ID
        {
            let entry = col_map.entry(vc.LinkCollection).or_insert((None, None, false));
            entry.2 = true;
        }
    }

    let mut collections: Vec<ContactCollection> = col_map
        .into_iter()
        .filter_map(|(lc, (x_opt, y_opt, has_id))| {
            let (x_min, x_max) = x_opt?;
            let (y_min, y_max) = y_opt?;
            if x_max > x_min && y_max > y_min {
                Some(ContactCollection {
                    link_collection: lc,
                    x_min,
                    x_max,
                    y_min,
                    y_max,
                    has_contact_id: has_id,
                })
            } else {
                None
            }
        })
        .collect();

    collections.sort_by_key(|c| c.link_collection);

    if collections.is_empty() {
        return None;
    }

    if inspect_mode {
        println!(
            "[HID] Detected Precision Touchpad: {} contact slot(s), X=[{}..{}], Y=[{}..{}], ContactCount collection={:?}",
            collections.len(),
            collections[0].x_min,
            collections[0].x_max,
            collections[0].y_min,
            collections[0].y_max,
            contact_count_collection,
        );
    }

    Some(TouchpadDevice {
        preparsed_data: preparsed,
        contact_count_collection,
        collections,
        expected_contacts: 0,
        pending_contacts: Vec::with_capacity(10),
    })
}

impl TouchpadDevice {
    fn parse_report(&mut self, report: &mut [u8]) -> Option<TouchFrame> {
        let ppd = PHIDP_PREPARSED_DATA(self.preparsed_data.as_mut_ptr() as isize);

        // Read ContactCount if exposed
        let mut report_contact_count: Option<usize> = None;
        if let Some(cc_col) = self.contact_count_collection {
            let mut val: u32 = 0;
            if unsafe {
                HidP_GetUsageValue(
                    HidP_Input,
                    HID_USAGE_PAGE_DIGITIZER,
                    cc_col,
                    HID_USAGE_DIGITIZER_CONTACT_COUNT,
                    &mut val,
                    ppd,
                    report,
                )
            }
            .is_ok()
            {
                report_contact_count = Some(val as usize);
            }
        }

        // Start a fresh frame when ContactCount > 0 (Hybrid / Parallel protocol)
        if let Some(cc) = report_contact_count {
            if cc > 0 {
                self.pending_contacts.clear();
                self.expected_contacts = cc;
            }
        } else {
            self.pending_contacts.clear();
            self.expected_contacts = self.collections.len();
        }

        let remaining = if self.expected_contacts > self.pending_contacts.len() {
            self.expected_contacts - self.pending_contacts.len()
        } else {
            self.collections.len()
        };

        let slots_to_read = self.collections.len().min(remaining);
        for slot in &self.collections[..slots_to_read] {
            let mut raw_x: u32 = 0;
            let mut raw_y: u32 = 0;
            let x_ok = unsafe {
                HidP_GetUsageValue(
                    HidP_Input,
                    HID_USAGE_PAGE_GENERIC,
                    slot.link_collection,
                    HID_USAGE_GENERIC_X,
                    &mut raw_x,
                    ppd,
                    report,
                )
            }
            .is_ok();
            let y_ok = unsafe {
                HidP_GetUsageValue(
                    HidP_Input,
                    HID_USAGE_PAGE_GENERIC,
                    slot.link_collection,
                    HID_USAGE_GENERIC_Y,
                    &mut raw_y,
                    ppd,
                    report,
                )
            }
            .is_ok();

            if !x_ok || !y_ok {
                continue;
            }

            let mut contact_id: u32 = slot.link_collection as u32;
            if slot.has_contact_id {
                let _ = unsafe {
                    HidP_GetUsageValue(
                        HidP_Input,
                        HID_USAGE_PAGE_DIGITIZER,
                        slot.link_collection,
                        HID_USAGE_DIGITIZER_CONTACT_ID,
                        &mut contact_id,
                        ppd,
                        report,
                    )
                };
            }

            // Read Digitizer button usages (TipSwitch, Confidence)
            let mut usages = [0u16; 16];
            let mut usage_len = usages.len() as u32;
            let mut tip_down = false;
            let mut confident = true; // default true if device doesn't report confidence
            if unsafe {
                HidP_GetUsages(
                    HidP_Input,
                    HID_USAGE_PAGE_DIGITIZER,
                    slot.link_collection,
                    usages.as_mut_ptr(),
                    &mut usage_len,
                    ppd,
                    report,
                )
            }
            .is_ok()
            {
                let active = &usages[..usage_len as usize];
                tip_down = active.contains(&HID_USAGE_DIGITIZER_TIP_SWITCH);
                // If Confidence is explicitly cleared on some devices while tip_down is true,
                // note that we only reject if device actually supports confidence;
                // Windows Precision Touchpad spec requires Confidence=1 for valid finger touches.
                if tip_down && !active.is_empty() {
                    // Most Precision Touchpads include Confidence (0x47) alongside TipSwitch (0x42).
                    // If the pad never emits 0x47, don't mistakenly treat all touches as palms;
                    // we treat tip_down alone as valid and track confidence informational-only.
                    confident = active.contains(&HID_USAGE_DIGITIZER_CONFIDENCE) || active.len() == 1;
                }
            }

            let nx = ((raw_x as i32 - slot.x_min) as f32 / (slot.x_max - slot.x_min) as f32)
                .clamp(0.0, 1.0);
            let ny = ((raw_y as i32 - slot.y_min) as f32 / (slot.y_max - slot.y_min) as f32)
                .clamp(0.0, 1.0);

            self.pending_contacts.push(TouchContact {
                id: contact_id,
                x: nx,
                y: ny,
                tip_down,
                confident,
            });
        }

        if self.expected_contacts == 0 || self.pending_contacts.len() >= self.expected_contacts {
            let contacts = std::mem::take(&mut self.pending_contacts);
            self.expected_contacts = 0;
            Some(TouchFrame { contacts })
        } else {
            None
        }
    }
}
