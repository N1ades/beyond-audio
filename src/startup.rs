//! Windows Startup (`HKCU\...\Run`), SteamVR Auto-Launch (`.vrmanifest` via OpenVR
//! `IVRApplications_008` when `vrserver.exe` is running or offline-safe config files),
//! process detection, working-set trim, and local timezone offset.

use crate::config;
use crate::json::Json;
use std::env;
use std::ffi::{CString, c_char, c_void};
use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const SYNCHRONIZE: u32 = 0x0010_0000;
const WAIT_TIMEOUT: u32 = 258;
const HKEY_CURRENT_USER: isize = -2147483647_i32 as isize;
const KEY_READ: u32 = 0x20019;
const KEY_SET_VALUE: u32 = 0x0002;
const REG_SZ: u32 = 1;
const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "BeyondAudio";
const STEAMVR_APP_KEY: &str = "nyades.beyond-audio";

type Handle = *mut c_void;

#[repr(C)]
struct SystemTimeWin {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    millis: u16,
}

#[repr(C)]
struct TimeZoneInfo {
    bias: i32,
    standard_name: [u16; 32],
    standard_date: SystemTimeWin,
    standard_bias: i32,
    daylight_name: [u16; 32],
    daylight_date: SystemTimeWin,
    daylight_bias: i32,
}

#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent_pid: u32,
    priority: i32,
    flags: u32,
    name: [u16; 260],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
    fn Process32FirstW(snapshot: Handle, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: Handle, entry: *mut ProcessEntry) -> i32;
    fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    fn CompareStringOrdinal(
        a: *const u16,
        len_a: i32,
        b: *const u16,
        len_b: i32,
        ignore_case: i32,
    ) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
    fn GetTimeZoneInformation(info: *mut TimeZoneInfo) -> u32;
    fn GetCurrentProcess() -> Handle;
    fn SetProcessWorkingSetSize(process: Handle, min: usize, max: usize) -> i32;
    fn LoadLibraryExW(name: *const u16, file: Handle, flags: u32) -> Handle;
    fn GetProcAddress(module: Handle, name: *const c_char) -> *const c_void;
    fn FreeLibrary(module: Handle) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(
        key: isize,
        subkey: *const u16,
        options: u32,
        access: u32,
        result: *mut isize,
    ) -> i32;
    fn RegCreateKeyExW(
        key: isize,
        subkey: *const u16,
        reserved: u32,
        class: *const u16,
        options: u32,
        access: u32,
        security: *const c_void,
        result: *mut isize,
        disposition: *mut u32,
    ) -> i32;
    fn RegQueryValueExW(
        key: isize,
        name: *const u16,
        reserved: *const u32,
        ty: *mut u32,
        data: *mut u8,
        len: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        key: isize,
        name: *const u16,
        reserved: u32,
        ty: u32,
        data: *const u8,
        len: u32,
    ) -> i32;
    fn RegDeleteValueW(key: isize, name: *const u16) -> i32;
    fn RegCloseKey(key: isize) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub struct ProcessWatch(OwnedHandle);

impl ProcessWatch {
    pub fn for_pid(pid: u32) -> io::Result<Self> {
        let handle = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }

    pub fn exited(&self) -> bool {
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) != WAIT_TIMEOUT }
    }
}

fn session_id(pid: u32) -> Option<u32> {
    let mut session = 0;
    (unsafe { ProcessIdToSessionId(pid, &mut session) } != 0).then_some(session)
}

pub fn process_id(name: &str) -> Option<u32> {
    let session = session_id(std::process::id())?;
    let target: Vec<u16> = name.encode_utf16().collect();
    let snapshot = unsafe { CreateToolhelp32Snapshot(2, 0) };
    if snapshot as isize == -1 {
        return None;
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry: ProcessEntry = unsafe { std::mem::zeroed() };
    entry.size = size_of::<ProcessEntry>() as u32;
    let mut valid = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while valid != 0 {
        let matches = unsafe {
            CompareStringOrdinal(
                entry.name.as_ptr(),
                -1,
                target.as_ptr(),
                target.len() as i32,
                1,
            )
        } == 2;
        if matches && session_id(entry.pid) == Some(session) {
            return Some(entry.pid);
        }
        valid = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    None
}

pub fn trim_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

pub fn local_utc_offset_secs() -> i64 {
    let mut info: TimeZoneInfo = unsafe { std::mem::zeroed() };
    let mode = unsafe { GetTimeZoneInformation(&mut info) };
    let bias_mins = match mode {
        1 => info.bias + info.standard_bias,
        2 => info.bias + info.daylight_bias,
        _ => info.bias,
    };
    -(bias_mins as i64) * 60
}

pub fn format_local_hms(epoch_secs: u64, offset_secs: i64) -> String {
    let shifted = (epoch_secs as i64 + offset_secs).rem_euclid(86_400) as u64;
    let h = shifted / 3600;
    let m = (shifted % 3600) / 60;
    let s = shifted % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

pub fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ── Windows Registry Startup (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`) ──

struct KeyGuard(isize);
impl Drop for KeyGuard {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

pub fn current_exe_display() -> String {
    env::current_exe()
        .map(|p| {
            let s = p.to_string_lossy().into_owned();
            s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned()
        })
        .unwrap_or_default()
}

pub fn expected_command() -> Result<String, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let raw = exe.to_string_lossy();
    let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    Ok(format!("\"{clean}\" --background"))
}

pub fn registered_command() -> Option<String> {
    let subkey = wide(RUN_SUBKEY);
    let mut hkey: isize = 0;
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if rc != 0 {
        return None;
    }
    let _guard = KeyGuard(hkey);
    let name = wide(VALUE_NAME);
    let mut ty = 0u32;
    let mut len = 0u32;
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            name.as_ptr(),
            std::ptr::null(),
            &mut ty,
            std::ptr::null_mut(),
            &mut len,
        )
    };
    if rc != 0 || ty != REG_SZ || len < 2 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            name.as_ptr(),
            std::ptr::null(),
            &mut ty,
            buf.as_mut_ptr(),
            &mut len,
        )
    };
    if rc != 0 {
        return None;
    }
    let u16s: Vec<u16> = buf
        .as_chunks::<2>().0.iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&w| w != 0)
        .collect();
    Some(String::from_utf16_lossy(&u16s))
}

pub fn status() -> Result<bool, String> {
    let Some(current) = registered_command() else {
        return Ok(false);
    };
    let expected = expected_command()?;
    Ok(current.eq_ignore_ascii_case(&expected))
}

pub fn register() -> Result<(), String> {
    let subkey = wide(RUN_SUBKEY);
    let mut hkey: isize = 0;
    let mut disp = 0u32;
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut hkey,
            &mut disp,
        )
    };
    if rc != 0 {
        return Err(format!("RegCreateKeyExW failed ({rc})"));
    }
    let _guard = KeyGuard(hkey);
    let name = wide(VALUE_NAME);
    let cmd = wide(&expected_command()?);
    let bytes: Vec<u8> = cmd.iter().flat_map(|w| w.to_le_bytes()).collect();
    let rc = unsafe {
        RegSetValueExW(
            hkey,
            name.as_ptr(),
            0,
            REG_SZ,
            bytes.as_ptr(),
            bytes.len() as u32,
        )
    };
    if rc != 0 {
        return Err(format!("RegSetValueExW failed ({rc})"));
    }
    Ok(())
}

pub fn unregister() -> Result<(), String> {
    let subkey = wide(RUN_SUBKEY);
    let mut hkey: isize = 0;
    let rc =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_SET_VALUE, &mut hkey) };
    if rc != 0 {
        return Ok(());
    }
    let _guard = KeyGuard(hkey);
    let name = wide(VALUE_NAME);
    let rc = unsafe { RegDeleteValueW(hkey, name.as_ptr()) };
    if rc != 0 && rc != 2 {
        return Err(format!("RegDeleteValueW failed ({rc})"));
    }
    Ok(())
}

// ── SteamVR Auto-Launch (.vrmanifest: OpenVR live when running, offline config fallback) ──

pub fn openvr_paths_file() -> Option<PathBuf> {
    env::var_os("VR_PATHREG_OVERRIDE")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("LOCALAPPDATA")
                .map(|dir| PathBuf::from(dir).join("openvr").join("openvrpaths.vrpath"))
        })
}

pub fn steamvr_config_dir() -> Result<PathBuf, String> {
    let reg = openvr_paths_file().ok_or("OpenVR path registry not found")?;
    let text = fs::read_to_string(&reg).map_err(|e| format!("Cannot read {}: {e}", reg.display()))?;
    let root = Json::parse(text.trim_start_matches('\u{feff}'))?;
    let dirs = root
        .get("config")
        .and_then(Json::as_array)
        .ok_or("No config list in openvrpaths.vrpath")?;
    for entry in dirs {
        if let Some(p) = entry.as_str() {
            let pb = PathBuf::from(p);
            if pb.is_absolute() && pb.is_dir() {
                return Ok(pb);
            }
        }
    }
    Err("SteamVR config directory not found".into())
}

pub fn steamvr_runtime_dll() -> Option<PathBuf> {
    const REL: &str = "bin/win64/openvr_api.dll";
    if let Some(ov) = env::var_os("VR_OVERRIDE").filter(|p| !p.is_empty()) {
        let p = PathBuf::from(ov).join(REL);
        if p.is_file() {
            return Some(p);
        }
    }
    let reg = openvr_paths_file()?;
    let text = fs::read_to_string(&reg).ok()?;
    let root = Json::parse(text.trim_start_matches('\u{feff}')).ok()?;
    for entry in root.get("runtime")?.as_array()? {
        if let Some(p) = entry.as_str() {
            let dll = PathBuf::from(p).join(REL);
            if dll.is_absolute() && dll.is_file() {
                return Some(dll);
            }
        }
    }
    None
}

pub fn manifest_path() -> Result<PathBuf, String> {
    Ok(config::data_dir()?.join("beyond-audio.vrmanifest"))
}

fn normalize_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.strip_prefix(r"\\?\").unwrap_or(&raw).replace('/', "\\");
    trimmed.trim_end_matches('\\').to_lowercase()
}

fn json_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn manifest_body(exe: &Path) -> Result<String, String> {
    let exe_str = exe
        .to_str()
        .ok_or("Executable path is not valid UTF-8")?
        .strip_prefix(r"\\?\")
        .unwrap_or_else(|| exe.to_str().unwrap())
        .replace('\\', "/");
    Ok(format!(
        "{{\n  \"source\": \"builtin\",\n  \"applications\": [{{\n    \"app_key\": \"{STEAMVR_APP_KEY}\",\n    \"launch_type\": \"binary\",\n    \"binary_path_windows\": {},\n    \"arguments\": \"--background\",\n    \"is_dashboard_overlay\": true,\n    \"strings\": {{ \"en_us\": {{ \"name\": \"Beyond Audio\" }} }}\n  }}]\n}}\n",
        json_quote(&exe_str)
    ))
}

fn steamvr_status_from(cfg: &Path, mf: &Path) -> Result<bool, String> {
    if !mf.is_file() {
        return Ok(false);
    }
    let appcfg = match fs::read_to_string(cfg.join("appconfig.json")) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.to_string()),
    };
    let root = Json::parse(appcfg.trim_start_matches('\u{feff}'))?;
    let target = normalize_path(mf);
    let installed = root
        .get("manifest_paths")
        .and_then(Json::as_array)
        .is_some_and(|arr| {
            arr.iter()
                .filter_map(Json::as_str)
                .any(|p| normalize_path(Path::new(p)) == target)
        });
    if !installed {
        return Ok(false);
    }
    let vrcfg_path = cfg
        .join("vrappconfig")
        .join(format!("{STEAMVR_APP_KEY}.vrappconfig"));
    let vrcfg = match fs::read_to_string(vrcfg_path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.to_string()),
    };
    let vr_root = Json::parse(vrcfg.trim_start_matches('\u{feff}'))?;
    Ok(vr_root
        .get("autolaunch")
        .and_then(Json::as_bool)
        .unwrap_or(false))
}

fn serialize_json_value(v: &Json) -> String {
    match v {
        Json::Null => "null".into(),
        Json::Bool(b) => b.to_string(),
        Json::Number(n) => {
            if n.fract() == 0.0 && *n >= i64::MIN as f64 && *n <= i64::MAX as f64 {
                format!("{}", *n as i64)
            } else {
                format!("{n}")
            }
        }
        Json::String(s) => json_quote(s),
        Json::Array(arr) => {
            let items: Vec<String> = arr.iter().map(serialize_json_value).collect();
            format!("[{}]", items.join(", "))
        }
        Json::Object(entries) => {
            let items: Vec<String> = entries
                .iter()
                .map(|(k, val)| format!("{}: {}", json_quote(k), serialize_json_value(val)))
                .collect();
            format!("{{{}}}", items.join(", "))
        }
    }
}

fn set_steamvr_offline(cfg: &Path, mf: &Path, exe: &Path, enable: bool) -> Result<(), String> {
    let appcfg_path = cfg.join("appconfig.json");
    let vrcfg_path = cfg
        .join("vrappconfig")
        .join(format!("{STEAMVR_APP_KEY}.vrappconfig"));

    if enable {
        let body = manifest_body(exe)?;
        config::write_atomic(mf, &body)?;
    }

    let existing_root = fs::read_to_string(&appcfg_path)
        .ok()
        .and_then(|t| Json::parse(t.trim_start_matches('\u{feff}')).ok());

    let mut paths: Vec<String> = Vec::new();
    let mut other_entries: Vec<(String, String)> = Vec::new();
    if let Some(Json::Object(entries)) = existing_root {
        for (k, v) in entries {
            if k == "manifest_paths" {
                if let Json::Array(arr) = v {
                    paths = arr
                        .into_iter()
                        .filter_map(|e| match e {
                            Json::String(s) => Some(s),
                            _ => None,
                        })
                        .collect();
                }
            } else {
                other_entries.push((k, serialize_json_value(&v)));
            }
        }
    }

    let target = normalize_path(mf);
    paths.retain(|p| normalize_path(Path::new(p)) != target);
    if enable {
        let mf_str = mf.to_str().ok_or("Manifest path invalid")?;
        paths.push(mf_str.strip_prefix(r"\\?\").unwrap_or(mf_str).to_owned());
    }

    let mut arr = String::from("[");
    if !paths.is_empty() {
        arr.push('\n');
        for (idx, p) in paths.iter().enumerate() {
            arr.push_str("      ");
            arr.push_str(&json_quote(p));
            if idx + 1 < paths.len() {
                arr.push(',');
            }
            arr.push('\n');
        }
        arr.push_str("   ");
    }
    arr.push(']');

    let mut appcfg_body = format!("{{\n   \"manifest_paths\" : {arr}");
    for (k, val) in other_entries {
        appcfg_body.push_str(&format!(",\n   {} : {val}", json_quote(&k)));
    }
    appcfg_body.push_str("\n}\n");
    config::write_atomic(&appcfg_path, &appcfg_body)?;

    let vr_body = format!(
        "{{\n   \"autolaunch\" : {},\n   \"last_launch_time\" : \"0\"\n}}\n",
        enable
    );
    config::write_atomic(&vrcfg_path, &vr_body)?;

    if !enable {
        let _ = fs::remove_file(mf);
    }
    Ok(())
}

// Live OpenVR IVRApplications_008 registration (only used when vrserver.exe is already running!)
#[repr(C)]
struct VrApplications008 {
    add: unsafe extern "system" fn(*const c_char, bool) -> i32,
    remove: unsafe extern "system" fn(*const c_char) -> i32,
    installed: unsafe extern "system" fn(*const c_char) -> bool,
    _unused: [*const c_void; 14],
    set_auto_launch: unsafe extern "system" fn(*const c_char, bool) -> i32,
    auto_launch: unsafe extern "system" fn(*const c_char) -> bool,
}

fn try_set_steamvr_live(mf: &Path, exe: &Path, enable: bool) -> Result<bool, String> {
    if process_id("vrserver.exe").is_none() {
        return Ok(false);
    }
    let Some(dll_path) = steamvr_runtime_dll() else {
        return Ok(false);
    };
    static LOCK: Mutex<()> = Mutex::new(());
    let _g = LOCK.lock().map_err(|_| "OpenVR lock poisoned")?;
    let wide_dll: Vec<u16> = dll_path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let dll = LoadLibraryExW(wide_dll.as_ptr(), std::ptr::null_mut(), 0x1100);
        if dll.is_null() {
            return Ok(false);
        }
        struct LibGuard(Handle);
        impl Drop for LibGuard {
            fn drop(&mut self) {
                unsafe {
                    FreeLibrary(self.0);
                }
            }
        }
        let _lib = LibGuard(dll);
        let p_init = GetProcAddress(dll, c"VR_InitInternal".as_ptr());
        let p_shut = GetProcAddress(dll, c"VR_ShutdownInternal".as_ptr());
        let p_get = GetProcAddress(dll, c"VR_GetGenericInterface".as_ptr());
        if p_init.is_null() || p_shut.is_null() || p_get.is_null() {
            return Ok(false);
        }
        let init: unsafe extern "C" fn(*mut i32, i32) -> u32 = std::mem::transmute(p_init);
        let shutdown: unsafe extern "C" fn() = std::mem::transmute(p_shut);
        let get_iface: unsafe extern "C" fn(*const c_char, *mut i32) -> *const VrApplications008 =
            std::mem::transmute(p_get);

        let mut err = 0i32;
        init(&mut err, 4); // VRApplication_Utility
        if err != 0 {
            return Ok(false);
        }
        struct VrGuard(unsafe extern "C" fn());
        impl Drop for VrGuard {
            fn drop(&mut self) {
                unsafe {
                    (self.0)();
                }
            }
        }
        let _vr = VrGuard(shutdown);

        let apps_ptr = get_iface(c"FnTable:IVRApplications_008".as_ptr(), &mut err);
        if apps_ptr.is_null() || err != 0 {
            return Ok(false);
        }
        let apps = &*apps_ptr;
        let c_key = CString::new(STEAMVR_APP_KEY).unwrap();
        let mf_c = CString::new(
            mf.to_str()
                .ok_or("Manifest path is not valid UTF-8")?
                .strip_prefix(r"\\?\")
                .unwrap_or_else(|| mf.to_str().unwrap()),
        )
        .map_err(|e| e.to_string())?;

        if enable {
            let body = manifest_body(exe)?;
            config::write_atomic(mf, &body)?;
            let rc1 = (apps.add)(mf_c.as_ptr(), false);
            if rc1 != 0 {
                return Err(format!("SteamVR AddApplicationManifest error {rc1}"));
            }
            let rc2 = (apps.set_auto_launch)(c_key.as_ptr(), true);
            if rc2 != 0 {
                return Err(format!("SteamVR SetApplicationAutoLaunch error {rc2}"));
            }
        } else {
            if (apps.installed)(c_key.as_ptr()) {
                let _ = (apps.set_auto_launch)(c_key.as_ptr(), false);
                let _ = (apps.remove)(mf_c.as_ptr());
            }
            let _ = fs::remove_file(mf);
        }
        Ok(true)
    }
}

pub fn steamvr_status() -> Result<bool, String> {
    let cfg = steamvr_config_dir()?;
    let mf = manifest_path()?;
    steamvr_status_from(&cfg, &mf)
}

pub fn set_steamvr_autolaunch(enable: bool) -> Result<(), String> {
    let mf = manifest_path()?;
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    if try_set_steamvr_live(&mf, &exe, enable)? {
        return Ok(());
    }
    let cfg = steamvr_config_dir()?;
    set_steamvr_offline(&cfg, &mf, &exe, enable)
}

/// Discovers Steam installation root from Registry (`HKCU\Software\Valve\Steam\SteamPath`).
pub fn steam_install_path() -> Option<PathBuf> {
    let subkey = wide("Software\\Valve\\Steam");
    let mut hkey: isize = 0;
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 {
        return None;
    }
    let _guard = KeyGuard(hkey);
    let name = wide("SteamPath");
    let mut ty = 0u32;
    let mut len = 0u32;
    if unsafe {
        RegQueryValueExW(
            hkey,
            name.as_ptr(),
            std::ptr::null(),
            &mut ty,
            std::ptr::null_mut(),
            &mut len,
        )
    } != 0
        || ty != REG_SZ
        || len < 2
    {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    if unsafe {
        RegQueryValueExW(
            hkey,
            name.as_ptr(),
            std::ptr::null(),
            &mut ty,
            buf.as_mut_ptr(),
            &mut len,
        )
    } != 0
    {
        return None;
    }
    let u16s: Vec<u16> = buf
        .as_chunks::<2>().0.iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&w| w != 0)
        .collect();
    let s = String::from_utf16_lossy(&u16s);
    let p = PathBuf::from(s);
    p.is_dir().then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steamvr_offline_registration_preserves_existing_manifests_and_round_trips() {
        let root = env::temp_dir().join(format!("beyond-audio-steamvr-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let cfg = root.join("config");
        fs::create_dir_all(&cfg).unwrap();
        let other = r"C:\Program Files (x86)\Steam\config\steamapps.vrmanifest";
        fs::write(
            cfg.join("appconfig.json"),
            format!(
                "{{\n   \"manifest_paths\" : [\n      {}\n   ],\n   \"custom_flag\" : true\n}}\n",
                json_quote(other)
            ),
        )
        .unwrap();

        let mf = root.join("Beyond Audio").join("beyond-audio.vrmanifest");
        let exe = Path::new(r"C:\Apps\Beyond Audio\beyond-audio.exe");

        assert!(!steamvr_status_from(&cfg, &mf).unwrap());

        set_steamvr_offline(&cfg, &mf, exe, true).unwrap();
        assert!(mf.is_file());
        assert!(steamvr_status_from(&cfg, &mf).unwrap());
        let appcfg = fs::read_to_string(cfg.join("appconfig.json")).unwrap();
        assert!(appcfg.contains("custom_flag"));
        assert!(appcfg.contains("steamapps.vrmanifest"));

        // Re-registering does not duplicate the manifest entry.
        set_steamvr_offline(&cfg, &mf, exe, true).unwrap();
        let parsed = Json::parse(&fs::read_to_string(cfg.join("appconfig.json")).unwrap()).unwrap();
        assert_eq!(parsed.get("manifest_paths").unwrap().as_array().unwrap().len(), 2);

        // Unregistering cleans up our manifest while preserving others and extra fields.
        set_steamvr_offline(&cfg, &mf, exe, false).unwrap();
        assert!(!mf.exists());
        assert!(!steamvr_status_from(&cfg, &mf).unwrap());
        let parsed2 = Json::parse(&fs::read_to_string(cfg.join("appconfig.json")).unwrap()).unwrap();
        assert_eq!(parsed2.get("manifest_paths").unwrap().as_array().unwrap().len(), 1);
        assert_eq!(parsed2.get("custom_flag").and_then(Json::as_bool), Some(true));

        let _ = fs::remove_dir_all(&root);
    }
}
