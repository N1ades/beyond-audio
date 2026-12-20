//! Bigscreen Beyond proximity & worn-detection engine.
//!
//! Combines two independent, read-only, non-interfering hardware/runtime sources:
//! 1. **Direct USB HID (`VID_35BD&PID_0101`)**: Passive `FILE_SHARE_READ | FILE_SHARE_WRITE`
//!    overlapped listener for unsolicited `0x23` status reports (`raw_prox` big-endian u16 at
//!    payload bytes `[4..6]`, plus fan duty, mainboard/display temps, and firmware state byte).
//!    Runs the exact Bigscreen Beyond moving-average + hysteresis algorithm and works 24/7
//!    even when SteamVR is closed.
//! 2. **SteamVR / OpenVR (`IVRSystem_022`)**: Dynamically loads `openvr_api.dll` ONLY while
//!    `vrserver.exe` is already running (never launches SteamVR), reading
//!    `GetTrackedDeviceActivityLevel(0)` and HMD identity.

use crate::config::{SensorSource, Settings, ThresholdMode};
use crate::json::Json;
use crate::startup::{self, ProcessWatch};
use std::collections::VecDeque;
use std::ffi::{CStr, c_char, c_void};
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const BEYOND_VID: u16 = 0x35BD;
pub const BEYOND_HMD_PID: u16 = 0x0101;
pub const HISTORY_LEN: usize = 60;

/// Factory proximity calibration discovered passively from Bigscreen Beyond Driver's
/// `headset_memory_backup_*.json` and `beyond_settings.json` (or official defaults).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FactoryCalibration {
    pub loaded_from_disk: bool,
    pub serial: String,
    pub cal: u16,
    pub thresh: u16,
    pub hyst: u16,
    pub trim: i16,
    pub prox_offset: i32,
}

impl Default for FactoryCalibration {
    fn default() -> Self {
        Self {
            loaded_from_disk: false,
            serial: String::new(),
            cal: 0,
            thresh: 1500,
            hyst: 100,
            trim: 0,
            prox_offset: 0,
        }
    }
}

impl FactoryCalibration {
    /// Effective base threshold (`thresh + trim + prox_offset + user_offset`), matching
    /// Bigscreen's official `driver_BeyondSteamVR.dll` (`max(0, thresh + trim)`).
    /// Note: `cal` (flash tag 6) is the programmed sensor baseline already subtracted by headset
    /// firmware before emitting `raw_prox` in `0x23` reports, so it is NOT added here.
    pub fn effective_threshold(&self, user_offset: i32) -> u16 {
        let sum = self.thresh as i32
            + self.trim as i32
            + self.prox_offset
            + user_offset;
        sum.clamp(100, 60_000) as u16
    }
}

/// Decoded unsolicited `0x23` Bigscreen Beyond HID status report.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HidStatusPacket {
    pub raw_prox: u16,
    pub fan_duty: u16,
    pub mainboard_c: Option<f32>,
    pub disp_left_c: Option<f32>,
    pub disp_right_c: Option<f32>,
    pub fw_state: u8,
}

/// Parses a raw Windows `ReadFile` HID input report (with or without leading Report ID `0x00`).
pub fn parse_hid_status_report(raw: &[u8]) -> Option<HidStatusPacket> {
    let payload = if raw.first() == Some(&0x00) && raw.get(1) == Some(&0x23) {
        &raw[1..]
    } else if raw.first() == Some(&0x23) {
        raw
    } else {
        return None;
    };
    if payload.len() < 6 {
        return None;
    }
    let fan_duty = u16::from_be_bytes([payload[2], payload[3]]);
    let raw_prox = u16::from_be_bytes([payload[4], payload[5]]);

    let parse_temp = |slice: Option<&[u8]>, kelvin: bool| -> Option<f32> {
        let b = slice?;
        if b.len() < 4 {
            return None;
        }
        let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        if !v.is_finite() {
            return None;
        }
        let c = if kelvin { v - 273.15 } else { v };
        (5.0..=130.0).contains(&c).then_some(c)
    };

    let mainboard_c = parse_temp(payload.get(10..14), true);
    let disp_left_c = parse_temp(payload.get(14..18), false);
    let disp_right_c = parse_temp(payload.get(18..22), false);
    let fw_state = payload.get(25).copied().unwrap_or(0);

    Some(HidStatusPacket {
        raw_prox,
        fan_duty,
        mainboard_c,
        disp_left_c,
        disp_right_c,
        fw_state,
    })
}

/// Exact Bigscreen Beyond moving-average + hysteresis proximity classifier.
#[derive(Clone, Debug)]
pub struct ProxAlgorithm {
    window: VecDeque<u16>,
    window_len: usize,
    detected: bool,
    avg_prox: u16,
    samples: u64,
}

impl ProxAlgorithm {
    pub fn new(window_len: usize) -> Self {
        Self {
            window: VecDeque::with_capacity(window_len.max(1)),
            window_len: window_len.clamp(1, 10),
            detected: false,
            avg_prox: 0,
            samples: 0,
        }
    }

    pub fn set_window_len(&mut self, len: usize) {
        let len = len.clamp(1, 10);
        if self.window_len != len {
            self.window_len = len;
            while self.window.len() > len {
                self.window.pop_front();
            }
        }
    }

    pub fn update(&mut self, raw_prox: u16, eff_thresh: u16, hysteresis: u16) -> (bool, u16) {
        if self.window.len() >= self.window_len {
            self.window.pop_front();
        }
        self.window.push_back(raw_prox);
        self.samples += 1;

        let sum: u32 = self.window.iter().map(|&v| v as u32).sum();
        let avg = (sum / self.window.len().max(1) as u32) as u16;
        self.avg_prox = avg;

        if self.detected {
            if eff_thresh >= hysteresis && avg <= eff_thresh - hysteresis {
                self.detected = false;
            }
        } else {
            let high = eff_thresh.saturating_add(hysteresis);
            if avg >= high {
                self.detected = true;
            }
        }
        (self.detected, avg)
    }

    pub fn detected(&self) -> bool {
        self.detected
    }

    pub fn avg_prox(&self) -> u16 {
        self.avg_prox
    }

    pub fn samples(&self) -> u64 {
        self.samples
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenVrActivity {
    Disconnected,
    Unknown,
    Idle,
    UserInteraction,
    UserInteractionTimeout,
    Standby,
    IdleTimeout,
}

impl OpenVrActivity {
    pub fn from_raw(v: i32) -> Self {
        match v {
            0 => Self::Idle,
            1 => Self::UserInteraction,
            2 => Self::UserInteractionTimeout,
            3 => Self::Standby,
            4 => Self::IdleTimeout,
            _ => Self::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Disconnected => "Offline",
            Self::Unknown => "Unknown",
            Self::Idle => "Idle",
            Self::UserInteraction => "Worn (Active)",
            Self::UserInteractionTimeout => "Timeout",
            Self::Standby => "Standby",
            Self::IdleTimeout => "Idle Timeout",
        }
    }

    pub fn is_worn(self, treat_timeout_as_worn: bool) -> Option<bool> {
        match self {
            Self::UserInteraction => Some(true),
            Self::UserInteractionTimeout => Some(treat_timeout_as_worn),
            Self::Idle | Self::Standby | Self::IdleTimeout => Some(false),
            Self::Disconnected | Self::Unknown => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SensorSnapshot {
    pub hid_connected: bool,
    pub hid_streaming: bool,
    pub hid_worn: Option<bool>,
    pub raw_prox: u16,
    pub avg_prox: u16,
    pub eff_thresh: u16,
    pub eff_hyst: u16,
    pub hid_rate_hz: f32,
    pub hid_samples: u64,
    pub fan_duty: u16,
    pub mainboard_c: Option<f32>,
    pub disp_left_c: Option<f32>,
    pub disp_right_c: Option<f32>,
    pub fw_state: u8,
    pub factory_cal: FactoryCalibration,

    pub openvr_connected: bool,
    pub openvr_activity: OpenVrActivity,
    pub openvr_worn: Option<bool>,
    pub hmd_model: String,
    pub hmd_serial: String,

    pub active_source: &'static str,
    pub effective_worn: Option<bool>,
    pub history: Vec<u16>,
}

impl Default for SensorSnapshot {
    fn default() -> Self {
        Self {
            hid_connected: false,
            hid_streaming: false,
            hid_worn: None,
            raw_prox: 0,
            avg_prox: 0,
            eff_thresh: 1500,
            eff_hyst: 100,
            hid_rate_hz: 0.0,
            hid_samples: 0,
            fan_duty: 0,
            mainboard_c: None,
            disp_left_c: None,
            disp_right_c: None,
            fw_state: 0,
            factory_cal: FactoryCalibration::default(),
            openvr_connected: false,
            openvr_activity: OpenVrActivity::Disconnected,
            openvr_worn: None,
            hmd_model: String::new(),
            hmd_serial: String::new(),
            active_source: "Waiting",
            effective_worn: None,
            history: Vec::new(),
        }
    }
}

// ── Factory calibration discovery (read-only) ──

fn parse_u16_le_array(val: &Json) -> Option<u16> {
    let arr = val.as_array()?;
    if arr.len() < 2 {
        return None;
    }
    let lo = u8::try_from(arr[0].as_u64()?).ok()?;
    let hi = u8::try_from(arr[1].as_u64()?).ok()?;
    Some(u16::from_le_bytes([lo, hi]))
}

fn parse_steam_libraries(steam_root: &Path) -> Vec<PathBuf> {
    let mut libs = vec![steam_root.to_path_buf()];
    let vdf = steam_root.join("steamapps").join("libraryfolders.vdf");
    if let Ok(text) = fs::read_to_string(vdf) {
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("\"path\"") {
                let parts: Vec<&str> = trimmed.split('"').collect();
                if parts.len() >= 4 {
                    let raw = parts[3].replace("\\\\", "\\");
                    let p = PathBuf::from(raw);
                    if p.is_dir() && !libs.contains(&p) {
                        libs.push(p);
                    }
                }
            }
        }
    }
    libs
}

fn find_beyond_driver_bins() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(steam) = startup::steam_install_path() {
        for lib in parse_steam_libraries(&steam) {
            let bin = lib
                .join("steamapps")
                .join("common")
                .join("Bigscreen Beyond Driver")
                .join("bin");
            if bin.is_dir() {
                dirs.push(bin);
            }
        }
    }
    if let Some(reg) = startup::openvr_paths_file()
        && let Ok(text) = fs::read_to_string(reg)
        && let Ok(root) = Json::parse(text.trim_start_matches('\u{feff}'))
        && let Some(ext) = root.get("external_drivers").and_then(Json::as_array)
    {
        for e in ext {
            if let Some(s) = e.as_str()
                && s.to_lowercase().contains("beyond")
            {
                let mut p = PathBuf::from(s);
                for _ in 0..3 {
                    if p.join("beyond_settings.json").is_file() {
                        if !dirs.contains(&p) {
                            dirs.push(p.clone());
                        }
                        break;
                    }
                    if !p.pop() {
                        break;
                    }
                }
            }
        }
    }
    dirs
}

pub fn load_factory_calibration() -> FactoryCalibration {
    let mut cal = FactoryCalibration::default();
    for bin in find_beyond_driver_bins() {
        if let Ok(text) = fs::read_to_string(bin.join("beyond_settings.json"))
            && let Ok(root) = Json::parse(text.trim_start_matches('\u{feff}'))
            && let Some(off) = root.get("prox_offset").and_then(Json::as_f64)
            && off.is_finite()
        {
            cal.prox_offset = off.round() as i32;
        }
        if let Ok(entries) = fs::read_dir(&bin) {
            for ent in entries.flatten() {
                let name = ent.file_name().to_string_lossy().to_string();
                if name.starts_with("headset_memory_backup_") && name.ends_with(".json")
                    && let Ok(text) = fs::read_to_string(ent.path())
                        && let Ok(root) = Json::parse(text.trim_start_matches('\u{feff}'))
                    {
                        if let Some(v) = root.get("6").and_then(parse_u16_le_array) {
                            cal.cal = v;
                            cal.loaded_from_disk = true;
                        }
                        if let Some(v) = root.get("11").and_then(parse_u16_le_array) {
                            cal.thresh = v;
                            cal.loaded_from_disk = true;
                        }
                        if let Some(v) = root.get("12").and_then(parse_u16_le_array) {
                            cal.hyst = v;
                        }
                        if let Some(v) = root.get("14").and_then(parse_u16_le_array) {
                            cal.trim = v as i16;
                        }
                        if let Some(ser) = root.get("8").and_then(Json::as_str) {
                            cal.serial = ser.to_owned();
                        }
                        return cal;
                    }
            }
        }
    }
    cal
}

// ── Win32 Passive HID Reader (`VID_35BD&PID_0101`) ──

#[repr(C)]
#[derive(Clone, Copy)]
struct WinGuid {
    d1: u32,
    d2: u16,
    d3: u16,
    d4: [u8; 8],
}

#[repr(C)]
struct SpDeviceInterfaceData {
    cb_size: u32,
    guid: WinGuid,
    flags: u32,
    reserved: usize,
}

#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: u32,
    offset_high: u32,
    event: *mut c_void,
}

const DIGCF_PRESENT: u32 = 0x02;
const DIGCF_DEVICEINTERFACE: u32 = 0x10;
const GENERIC_READ: u32 = 0x8000_0000;
const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;
const OPEN_EXISTING: u32 = 3;
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const INVALID_HANDLE: isize = -1;
const ERROR_IO_PENDING: u32 = 997;

#[link(name = "hid")]
unsafe extern "system" {
    fn HidD_GetHidGuid(guid: *mut WinGuid);
}

#[link(name = "setupapi")]
unsafe extern "system" {
    fn SetupDiGetClassDevsW(
        class_guid: *const WinGuid,
        enumerator: *const u16,
        hwnd_parent: isize,
        flags: u32,
    ) -> *mut c_void;
    fn SetupDiEnumDeviceInterfaces(
        dev_info: *mut c_void,
        dev_info_data: *const c_void,
        iface_guid: *const WinGuid,
        member_index: u32,
        iface_data: *mut SpDeviceInterfaceData,
    ) -> i32;
    fn SetupDiGetDeviceInterfaceDetailW(
        dev_info: *mut c_void,
        iface_data: *const SpDeviceInterfaceData,
        detail_data: *mut c_void,
        detail_size: u32,
        req_size: *mut u32,
        dev_info_data: *mut c_void,
    ) -> i32;
    fn SetupDiDestroyDeviceInfoList(dev_info: *mut c_void) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        sec: *const c_void,
        disp: u32,
        flags: u32,
        template: *mut c_void,
    ) -> *mut c_void;
    fn CreateEventW(sec: *const c_void, manual_reset: i32, initial: i32, name: *const u16)
    -> *mut c_void;
    fn ResetEvent(ev: *mut c_void) -> i32;
    fn ReadFile(
        file: *mut c_void,
        buf: *mut u8,
        len: u32,
        read: *mut u32,
        ov: *mut Overlapped,
    ) -> i32;
    fn GetOverlappedResult(
        file: *mut c_void,
        ov: *mut Overlapped,
        transferred: *mut u32,
        wait: i32,
    ) -> i32;
    fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
    fn CancelIo(handle: *mut c_void) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn GetLastError() -> u32;
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *const c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
}

fn find_beyond_hid_path() -> Option<Vec<u16>> {
    unsafe {
        let mut guid = WinGuid {
            d1: 0,
            d2: 0,
            d3: 0,
            d4: [0; 8],
        };
        HidD_GetHidGuid(&mut guid);
        let hdev = SetupDiGetClassDevsW(
            &guid,
            std::ptr::null(),
            0,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if hdev.is_null() || hdev as isize == INVALID_HANDLE {
            return None;
        }
        struct DevList(*mut c_void);
        impl Drop for DevList {
            fn drop(&mut self) {
                unsafe {
                    SetupDiDestroyDeviceInfoList(self.0);
                }
            }
        }
        let _guard = DevList(hdev);

        let needle = format!("vid_{BEYOND_VID:04x}&pid_{BEYOND_HMD_PID:04x}");
        let mut idx = 0u32;
        loop {
            let mut did = SpDeviceInterfaceData {
                cb_size: size_of::<SpDeviceInterfaceData>() as u32,
                guid,
                flags: 0,
                reserved: 0,
            };
            if SetupDiEnumDeviceInterfaces(hdev, std::ptr::null(), &guid, idx, &mut did) == 0 {
                break;
            }
            idx += 1;
            let mut req = 0u32;
            SetupDiGetDeviceInterfaceDetailW(
                hdev,
                &did,
                std::ptr::null_mut(),
                0,
                &mut req,
                std::ptr::null_mut(),
            );
            if !(8..=4096).contains(&req) {
                continue;
            }
            let mut buf = vec![0u8; req as usize];
            // SP_DEVICE_INTERFACE_DETAIL_DATA_W cbSize = 8 on x64
            let cb_detail: u32 = if size_of::<usize>() == 8 { 8 } else { 6 };
            buf[..4].copy_from_slice(&cb_detail.to_le_bytes());
            if SetupDiGetDeviceInterfaceDetailW(
                hdev,
                &did,
                buf.as_mut_ptr().cast(),
                req,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) != 0
            {
                let wide_bytes = &buf[4..];
                let mut wide: Vec<u16> = wide_bytes
                    .as_chunks::<2>().0.iter()
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .take_while(|&w| w != 0)
                    .collect();
                let lower = String::from_utf16_lossy(&wide).to_lowercase();
                if lower.contains(&needle) {
                    wide.push(0);
                    return Some(wide);
                }
            }
        }
        None
    }
}

struct HidReader {
    handle: *mut c_void,
    event: *mut c_void,
}

unsafe impl Send for HidReader {}

impl HidReader {
    fn open() -> Option<Self> {
        let path = find_beyond_hid_path()?;
        unsafe {
            let handle = CreateFileW(
                path.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            );
            if handle.is_null() || handle as isize == INVALID_HANDLE {
                return None;
            }
            let event = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
            if event.is_null() {
                CloseHandle(handle);
                return None;
            }
            Some(Self { handle, event })
        }
    }

    /// Reads one HID input report with timeout. Returns:
    /// - `Ok(Some(len))` when a report was read into `buf`
    /// - `Ok(None)` on timeout (device still open)
    /// - `Err(())` if the device disconnected or errored
    fn read_timeout(&self, buf: &mut [u8], timeout_ms: u32) -> Result<Option<usize>, ()> {
        unsafe {
            ResetEvent(self.event);
            let mut ov = Overlapped {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                event: self.event,
            };
            let mut n = 0u32;
            let ok = ReadFile(
                self.handle,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut n,
                &mut ov,
            );
            if ok != 0 {
                return Ok(Some(n as usize));
            }
            let err = GetLastError();
            if err != ERROR_IO_PENDING {
                return Err(());
            }
            match WaitForSingleObject(self.event, timeout_ms) {
                0 => {
                    if GetOverlappedResult(self.handle, &mut ov, &mut n, 0) != 0 {
                        Ok(Some(n as usize))
                    } else {
                        Err(())
                    }
                }
                258 => {
                    CancelIo(self.handle);
                    // Wait briefly for cancellation to settle before stack `ov` is dropped!
                    let _ = GetOverlappedResult(self.handle, &mut ov, &mut n, 1);
                    Ok(None)
                }
                _ => {
                    CancelIo(self.handle);
                    let _ = GetOverlappedResult(self.handle, &mut ov, &mut n, 1);
                    Err(())
                }
            }
        }
    }
}

impl Drop for HidReader {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.event);
            CloseHandle(self.handle);
        }
    }
}

// ── OpenVR IVRSystem_022 Passive Reader (only attaches when vrserver.exe is running) ──

#[repr(C)]
struct VrSystemFnTable022 {
    _unused_0_14: [*const c_void; 15],
    get_tracked_device_activity_level: unsafe extern "system" fn(u32) -> i32,
    _unused_16_19: [*const c_void; 4],
    is_tracked_device_connected: unsafe extern "system" fn(u32) -> bool,
    _unused_21_26: [*const c_void; 6],
    get_string_tracked_device_property:
        unsafe extern "system" fn(u32, u32, *mut c_char, u32, *mut i32) -> u32,
    _unused_28: *const c_void,
    poll_next_event: unsafe extern "system" fn(*mut u8, u32) -> bool,
}

struct OpenVrSession {
    shutdown: unsafe extern "C" fn(),
    system: *const VrSystemFnTable022,
    vrserver: ProcessWatch,
    model: String,
    serial: String,
}

unsafe impl Send for OpenVrSession {}

/// Cached `openvr_api.dll` module handle — kept loaded once mapped so internal OpenVR
/// pipe tear-down threads never race against `FreeLibrary` after `VR_ShutdownInternal`.
static OPENVR_DLL: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

fn load_openvr_dll() -> Option<*mut c_void> {
    if let Some(&cached) = OPENVR_DLL.get() {
        return (cached != 0).then_some(cached as *mut c_void);
    }
    let dll_path = startup::steamvr_runtime_dll()?;
    let wide: Vec<u16> = dll_path.as_os_str().encode_wide().chain(Some(0)).collect();
    let dll = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0x1100) };
    if dll.is_null() {
        return None;
    }
    let _ = OPENVR_DLL.set(dll as usize);
    Some(dll)
}

impl OpenVrSession {
    fn try_attach() -> Option<Self> {
        let pid = startup::process_id("vrserver.exe")?;
        // Do not attach while SteamVR is already tearing down (vrmonitor gone).
        let _ = startup::process_id("vrmonitor.exe")?;
        let vrserver = ProcessWatch::for_pid(pid).ok()?;
        let dll = load_openvr_dll()?;
        unsafe {
            type InitFn = unsafe extern "C" fn(*mut i32, i32) -> u32;
            type ShutdownFn = unsafe extern "C" fn();
            type GetIfaceFn = unsafe extern "C" fn(*const c_char, *mut i32) -> *const c_void;
            let p_init = GetProcAddress(dll, c"VR_InitInternal".as_ptr());
            let p_shut = GetProcAddress(dll, c"VR_ShutdownInternal".as_ptr());
            let p_get = GetProcAddress(dll, c"VR_GetGenericInterface".as_ptr());
            if p_init.is_null() || p_shut.is_null() || p_get.is_null() {
                return None;
            }
            let init: InitFn = std::mem::transmute(p_init);
            let shutdown: ShutdownFn = std::mem::transmute(p_shut);
            let get_iface: GetIfaceFn = std::mem::transmute(p_get);

            let mut err = 0i32;
            // VRApplication_Background = 3 (attaches to running SteamVR without launching it)
            init(&mut err, 3);
            if err != 0 {
                return None;
            }
            let ptr = get_iface(c"FnTable:IVRSystem_022".as_ptr(), &mut err);
            if ptr.is_null() || err != 0 {
                shutdown();
                return None;
            }
            let system = ptr.cast::<VrSystemFnTable022>();
            let model = Self::read_string_prop(&*system, 0, 1001);
            let serial = Self::read_string_prop(&*system, 0, 1002);
            Some(Self {
                shutdown,
                system,
                vrserver,
                model,
                serial,
            })
        }
    }

    unsafe fn read_string_prop(sys: &VrSystemFnTable022, dev: u32, prop: u32) -> String {
        let mut buf = [0u8; 128];
        let mut err = 0i32;
        let len = unsafe {
            (sys.get_string_tracked_device_property)(
                dev,
                prop,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut err,
            )
        };
        if len == 0 || err != 0 {
            return String::new();
        }
        CStr::from_bytes_until_nul(&buf)
            .map(|c| c.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// Polls HMD activity and drains the OpenVR event queue.
    /// Returns `Err(())` if SteamVR sent `VREvent_Quit` (`700..=705`) so the caller detaches
    /// immediately before `vrserver.exe`'s 5-second `Kill process` timeout fires!
    fn poll(&self) -> Result<OpenVrActivity, ()> {
        if self.vrserver.exited() {
            return Err(());
        }
        unsafe {
            let sys = &*self.system;
            let mut ev = [0u8; 64];
            for _ in 0..32 {
                if !(sys.poll_next_event)(ev.as_mut_ptr(), ev.len() as u32) {
                    break;
                }
                let ev_type = u32::from_ne_bytes([ev[0], ev[1], ev[2], ev[3]]);
                // VREvent_Quit (700), VREvent_ProcessQuit (701), VREvent_QuitAcknowledged (703),
                // VREvent_DriverRequestedQuit (704)
                if (700..=705).contains(&ev_type) {
                    return Err(());
                }
            }
            if !(sys.is_tracked_device_connected)(0) {
                return Ok(OpenVrActivity::Disconnected);
            }
            let raw = (sys.get_tracked_device_activity_level)(0);
            Ok(OpenVrActivity::from_raw(raw))
        }
    }
}

impl Drop for OpenVrSession {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
        }
    }
}

// ── Background HID Thread + Coordinated Sensor Engine ──

struct SharedHidState {
    connected: bool,
    last_packet: Option<HidStatusPacket>,
    last_packet_at: Option<Instant>,
    recent_timestamps: VecDeque<Instant>,
    total_packets: u64,
    history: VecDeque<u16>,
    /// Incremented whenever a fresh packet arrives so the main runtime knows immediately.
    seq: u64,
}

impl Default for SharedHidState {
    fn default() -> Self {
        Self {
            connected: false,
            last_packet: None,
            last_packet_at: None,
            recent_timestamps: VecDeque::with_capacity(16),
            total_packets: 0,
            history: VecDeque::with_capacity(HISTORY_LEN),
            seq: 0,
        }
    }
}

pub struct SensorEngine {
    stop: Arc<AtomicBool>,
    hid_state: Arc<Mutex<SharedHidState>>,
    hid_thread: Option<JoinHandle<()>>,
    last_hid_seq: u64,
    algo: ProxAlgorithm,
    factory_cal: FactoryCalibration,
    openvr: Option<OpenVrSession>,
    next_openvr_try: Instant,
    last_snapshot: SensorSnapshot,
}

impl SensorEngine {
    pub fn new(settings: &Settings) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let hid_state = Arc::new(Mutex::new(SharedHidState::default()));
        let stop_bg = Arc::clone(&stop);
        let state_bg = Arc::clone(&hid_state);

        let hid_thread = thread::Builder::new()
            .name("beyond-hid-sensor".into())
            .spawn(move || hid_worker(stop_bg, state_bg))
            .ok();

        let factory_cal = load_factory_calibration();
        let algo = ProxAlgorithm::new(settings.moving_avg_samples as usize);
        Self {
            stop,
            hid_state,
            hid_thread,
            last_hid_seq: 0,
            algo,
            factory_cal,
            openvr: None,
            next_openvr_try: Instant::now(),
            last_snapshot: SensorSnapshot::default(),
        }
    }

    pub fn factory_calibration(&self) -> &FactoryCalibration {
        &self.factory_cal
    }

    pub fn poll(&mut self, settings: &Settings, now: Instant) -> SensorSnapshot {
        self.algo
            .set_window_len(settings.moving_avg_samples as usize);

        let eff_thresh = match settings.threshold_mode {
            ThresholdMode::Factory => self
                .factory_cal
                .effective_threshold(settings.sensitivity_offset),
            ThresholdMode::Custom => settings.custom_threshold,
        };
        let eff_hyst = if settings.threshold_mode == ThresholdMode::Factory {
            self.factory_cal.hyst.clamp(25, 1000)
        } else {
            settings.hysteresis
        };

        // 1. Pull latest HID packet & history
        let (
            hid_connected,
            last_pkt,
            last_at,
            rate_hz,
            hid_samples,
            history,
            new_seq,
        ) = {
            let st = self
                .hid_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let rate = if st.recent_timestamps.len() >= 2 {
                let first = *st.recent_timestamps.front().unwrap();
                let last = *st.recent_timestamps.back().unwrap();
                let dt = last.saturating_duration_since(first).as_secs_f32();
                if dt > 0.05 {
                    (st.recent_timestamps.len() - 1) as f32 / dt
                } else {
                    0.0
                }
            } else {
                0.0
            };
            (
                st.connected,
                st.last_packet,
                st.last_packet_at,
                rate,
                st.total_packets,
                st.history.iter().copied().collect::<Vec<_>>(),
                st.seq,
            )
        };

        let hid_fresh = last_at.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(7));
        if new_seq != self.last_hid_seq {
            self.last_hid_seq = new_seq;
            if let Some(pkt) = last_pkt {
                self.algo.update(pkt.raw_prox, eff_thresh, eff_hyst);
            }
        } else if hid_fresh && let Some(pkt) = last_pkt {
            // Re-evaluate threshold immediately when user drags threshold/offset sliders!
            let avg = self.algo.avg_prox();
            if self.algo.samples() > 0 {
                if self.algo.detected() {
                    if eff_thresh >= eff_hyst && avg <= eff_thresh - eff_hyst {
                        self.algo.detected = false;
                    }
                } else if avg >= eff_thresh.saturating_add(eff_hyst) {
                    self.algo.detected = true;
                }
            } else {
                self.algo.update(pkt.raw_prox, eff_thresh, eff_hyst);
            }
        }

        let hid_worn = if hid_connected && hid_fresh && self.algo.samples() > 0 {
            Some(self.algo.detected())
        } else {
            None
        };

        // 2. Poll OpenVR ONLY when explicitly requested (`SensorSource::OpenVr`) or in `Auto`
        //    mode when Direct HID is NOT connected. Keeping the OpenVR pipe closed whenever
        //    Direct HID is active avoids unnecessary `vrserver` client registration (and prevents
        //    SteamVR from sending `VREvent_Quit` to our tray daemon on SteamVR shutdown).
        let need_openvr = match settings.sensor_source {
            SensorSource::OpenVr => true,
            SensorSource::DirectHid => false,
            SensorSource::Auto => !hid_connected,
        };
        if !need_openvr {
            self.openvr = None;
        } else if self.openvr.is_none() && now >= self.next_openvr_try {
            self.openvr = OpenVrSession::try_attach();
            self.next_openvr_try = now + Duration::from_secs(3);
        }
        let openvr_activity = if let Some(ref ovr) = self.openvr {
            match ovr.poll() {
                Ok(act) => act,
                Err(()) => {
                    // Detach immediately (`VR_ShutdownInternal`) and wait 15s so SteamVR can
                    // finish shutting down without force-killing our tray daemon!
                    self.openvr = None;
                    self.next_openvr_try = now + Duration::from_secs(15);
                    OpenVrActivity::Disconnected
                }
            }
        } else {
            OpenVrActivity::Disconnected
        };
        let openvr_connected = self.openvr.is_some()
            && !matches!(openvr_activity, OpenVrActivity::Disconnected);
        let openvr_worn = openvr_activity.is_worn(settings.treat_timeout_as_worn);

        // 3. Fuse according to user's configured SensorSource
        let (active_source, effective_worn) = match settings.sensor_source {
            SensorSource::DirectHid => (
                if hid_worn.is_some() {
                    "Direct HID"
                } else if hid_connected {
                    "HID (waiting)"
                } else {
                    "HID Offline"
                },
                hid_worn,
            ),
            SensorSource::OpenVr => (
                if openvr_worn.is_some() {
                    "SteamVR"
                } else {
                    "SteamVR Offline"
                },
                openvr_worn,
            ),
            SensorSource::Auto => {
                if hid_worn.is_some() {
                    ("Direct HID", hid_worn)
                } else if openvr_worn.is_some() {
                    ("SteamVR", openvr_worn)
                } else if hid_connected {
                    ("HID (waiting)", None)
                } else {
                    ("Disconnected", None)
                }
            }
        };

        let hmd_model = self
            .openvr
            .as_ref()
            .map(|o| o.model.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if hid_connected {
                    "Bigscreen Beyond".into()
                } else {
                    String::new()
                }
            });
        let hmd_serial = if !self.factory_cal.serial.is_empty() {
            self.factory_cal.serial.clone()
        } else {
            self.openvr
                .as_ref()
                .map(|o| o.serial.clone())
                .unwrap_or_default()
        };

        let snap = SensorSnapshot {
            hid_connected,
            hid_streaming: hid_fresh,
            hid_worn,
            raw_prox: last_pkt.map(|p| p.raw_prox).unwrap_or(0),
            avg_prox: self.algo.avg_prox(),
            eff_thresh,
            eff_hyst,
            hid_rate_hz: if hid_fresh { rate_hz } else { 0.0 },
            hid_samples,
            fan_duty: last_pkt.map(|p| p.fan_duty).unwrap_or(0),
            mainboard_c: last_pkt.and_then(|p| p.mainboard_c),
            disp_left_c: last_pkt.and_then(|p| p.disp_left_c),
            disp_right_c: last_pkt.and_then(|p| p.disp_right_c),
            fw_state: last_pkt.map(|p| p.fw_state).unwrap_or(0),
            factory_cal: self.factory_cal.clone(),
            openvr_connected,
            openvr_activity,
            openvr_worn,
            hmd_model,
            hmd_serial,
            active_source,
            effective_worn,
            history,
        };
        self.last_snapshot = snap.clone();
        snap
    }
}

impl Drop for SensorEngine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.hid_thread.take() {
            let _ = handle.join();
        }
    }
}

fn hid_worker(stop: Arc<AtomicBool>, shared: Arc<Mutex<SharedHidState>>) {
    let mut reader: Option<HidReader> = None;
    let mut buf = [0u8; 65];
    while !stop.load(Ordering::Relaxed) {
        if reader.is_none() {
            reader = HidReader::open();
            let connected = reader.is_some();
            if let Ok(mut st) = shared.lock() {
                st.connected = connected;
            }
            if !connected {
                for _ in 0..15 {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                continue;
            }
        }

        let Some(ref r) = reader else { continue };
        match r.read_timeout(&mut buf, 250) {
            Ok(Some(n)) => {
                if let Some(pkt) = parse_hid_status_report(&buf[..n]) {
                    let now = Instant::now();
                    if let Ok(mut st) = shared.lock() {
                        st.connected = true;
                        st.last_packet = Some(pkt);
                        st.last_packet_at = Some(now);
                        st.total_packets += 1;
                        st.seq = st.seq.wrapping_add(1);
                        if st.recent_timestamps.len() >= 12 {
                            st.recent_timestamps.pop_front();
                        }
                        st.recent_timestamps.push_back(now);
                        if st.history.len() >= HISTORY_LEN {
                            st.history.pop_front();
                        }
                        st.history.push_back(pkt.raw_prox);
                    }
                }
            }
            Ok(None) => {}
            Err(()) => {
                reader = None;
                if let Ok(mut st) = shared.lock() {
                    st.connected = false;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_captured_bsb2e_status_packet() {
        let raw: [u8; 32] = [
            0x00, 0x23, 0x18, 0x26, 0x34, 0x1f, 0xe5, 0x01, 0xfd, 0x00, 0x00, 0xfd, 0xde, 0xb1,
            0x43, 0x46, 0xe7, 0x8b, 0x42, 0x01, 0x31, 0x86, 0x42, 0x00, 0x9e, 0x23, 0x1b, 0x02,
            0x00, 0x00, 0x00, 0x00,
        ];
        let pkt = parse_hid_status_report(&raw).expect("valid 0x23 packet");
        assert_eq!(pkt.fan_duty, 0x2634);
        assert_eq!(pkt.raw_prox, 0x1fe5); // 8165
        assert_eq!(pkt.fw_state, 0x1b);
        let mb = pkt.mainboard_c.unwrap();
        assert!((mb - 82.5).abs() < 1.0, "mainboard temp {mb}");
        let dl = pkt.disp_left_c.unwrap();
        assert!((dl - 69.95).abs() < 0.1, "disp left temp {dl}");
        let dr = pkt.disp_right_c.unwrap();
        assert!((dr - 67.10).abs() < 0.1, "disp right temp {dr}");
    }

    #[test]
    fn proximity_algorithm_respects_moving_average_and_hysteresis() {
        let mut algo = ProxAlgorithm::new(3);
        let thresh = 2150;
        let hyst = 100;
        // Off-head baseline around 1450
        assert!(!algo.update(1450, thresh, hyst).0);
        assert!(!algo.update(1480, thresh, hyst).0);
        assert!(!algo.update(1460, thresh, hyst).0);
        // Single noisy spike below window average threshold does not false-trigger
        assert!(!algo.update(3500, thresh, hyst).0); // avg = (1480+1460+3500)/3 = 2146 < 2250
        // Putting headset on solidly triggers Worn
        assert!(algo.update(7800, thresh, hyst).0);
        assert!(algo.update(8100, thresh, hyst).0);
        // Hovering inside hysteresis deadband (2051..2249) stays Worn
        algo.update(2120, thresh, hyst);
        algo.update(2120, thresh, hyst);
        assert!(algo.update(2120, thresh, hyst).0);
        // Dropping below thresh - hyst (2050) transitions to Off-Head
        algo.update(1500, thresh, hyst);
        algo.update(1500, thresh, hyst);
        assert!(!algo.update(1500, thresh, hyst).0);
    }

    #[test]
    fn factory_threshold_matches_official_beyond_driver_without_double_counting_cal() {
        let cal = FactoryCalibration {
            loaded_from_disk: true,
            serial: "BS2EP2A011187".into(),
            cal: 1467,
            thresh: 684,
            hyst: 100,
            trim: 0,
            prox_offset: 0,
        };
        assert_eq!(cal.effective_threshold(0), 684);
        assert_eq!(cal.effective_threshold(-100), 584);
        assert_eq!(cal.effective_threshold(200), 884);
        assert_eq!(cal.effective_threshold(-99999), 100);
        assert_eq!(cal.effective_threshold(99999), 60_000);

        let mut algo = ProxAlgorithm::new(3);
        let eff = cal.effective_threshold(0);
        // Desk / off-head (firmware already subtracted cal -> raw_prox = 0)
        assert!(!algo.update(0, eff, cal.hyst).0);
        // Put on headset
        assert!(algo.update(6000, eff, cal.hyst).0);
        // Natural worn dips (1658..2007) stay solidly Worn with >1000 units of margin
        for v in [2007, 1973, 1745, 1658, 1658, 1658] {
            assert!(algo.update(v, eff, cal.hyst).0);
        }
        // Take off headset (drops below 684 - 100 = 584)
        for v in [0, 0, 0] {
            algo.update(v, eff, cal.hyst);
        }
        assert!(!algo.detected());
    }

    #[test]
    fn hid_parser_rejects_short_or_wrong_report_and_handles_no_report_id() {
        assert!(parse_hid_status_report(&[]).is_none());
        assert!(parse_hid_status_report(&[0x00, 0x22, 0, 0, 0, 0, 0]).is_none());
        assert!(parse_hid_status_report(&[0x23, 0, 0, 0, 0]).is_none());
        let pkt = parse_hid_status_report(&[0x23, 0x00, 0x12, 0x34, 0x05, 0xDC]).unwrap();
        assert_eq!(pkt.fan_duty, 0x1234);
        assert_eq!(pkt.raw_prox, 1500);
        assert_eq!(pkt.mainboard_c, None);
        assert_eq!(pkt.fw_state, 0);
    }

    #[test]
    fn parse_u16_le_array_rejects_out_of_range_bytes() {
        let good = Json::parse("[172, 2]").unwrap();
        assert_eq!(parse_u16_le_array(&good), Some(684));
        let bad = Json::parse("[256, 2]").unwrap();
        assert_eq!(parse_u16_le_array(&bad), None);
        let short = Json::parse("[1]").unwrap();
        assert_eq!(parse_u16_le_array(&short), None);
    }

    #[test]
    fn prox_window_resize_and_openvr_activity_states() {
        let mut algo = ProxAlgorithm::new(5);
        for v in [100, 200, 300, 400, 500] {
            algo.update(v, 5000, 100);
        }
        assert_eq!(algo.avg_prox(), 300);
        algo.set_window_len(2);
        assert_eq!(algo.update(600, 5000, 100).1, 550);
        assert_eq!(algo.samples(), 6);
        assert_eq!(OpenVrActivity::from_raw(1).is_worn(false), Some(true));
        assert_eq!(OpenVrActivity::from_raw(2).is_worn(false), Some(false));
        assert_eq!(OpenVrActivity::from_raw(2).is_worn(true), Some(true));
        assert_eq!(OpenVrActivity::from_raw(99).is_worn(true), None);
    }
}
