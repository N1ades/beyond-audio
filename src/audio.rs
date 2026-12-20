//! Native Windows Core Audio (WASAPI + `IPolicyConfig`) controller.
//!
//! Supports:
//! - Enumerating active AND disabled playback/capture endpoints (so disabled Beyond devices
//!   remain visible and can be re-enabled automatically when worn).
//! - Auto-detecting Bigscreen Beyond Audio Strap & Beyond Microphone across USB renumbering.
//! - Three configurable gating modes:
//!   1. `Mute` (`IAudioEndpointVolume::SetMute` + optional smooth volume fade ramp)
//!   2. `SwitchDefault` (`IPolicyConfig::SetDefaultEndpoint` + optional Beyond mute)
//!   3. `DisableDevice` (`IPolicyConfig::SetEndpointVisibility` — disables/enables endpoint in Windows)
//! - Live audio peak metering (`IAudioMeterInformation::GetPeakValue`).

use crate::config::{AudioAction, ChannelConfig};
use std::collections::HashMap;
use std::ffi::c_void;
use std::thread;
use std::time::Duration;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED, EDataFlow, ERole, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eCommunications, eConsole, eMultimedia,
    eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ,
};
use windows::core::{GUID, HRESULT, PCWSTR};

// Undocumented Windows Core Audio PolicyConfig COM client (Win7..Win11 24H2+).
const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

#[repr(C)]
struct IPolicyConfigVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    _unused: [*const c_void; 10], // slots 3..12 (GetMixFormat..SetPropertyValue)
    set_default_endpoint: unsafe extern "system" fn(*mut c_void, PCWSTR, u32) -> HRESULT,
    set_endpoint_visibility: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
}

#[repr(C)]
struct RawPolicyConfig {
    vtbl: *const IPolicyConfigVtbl,
}

struct PolicyConfig(*mut RawPolicyConfig);

impl PolicyConfig {
    fn new() -> Result<Self, String> {
        unsafe {
            let mut ptr: *mut c_void = std::ptr::null_mut();
            let hr = CoCreateInstance_raw(
                &CLSID_POLICY_CONFIG_CLIENT,
                std::ptr::null_mut(),
                CLSCTX_ALL.0,
                &IID_IPOLICY_CONFIG,
                &mut ptr,
            );
            if hr.is_err() || ptr.is_null() {
                return Err(format!("PolicyConfig unavailable (0x{:08X})", hr.0 as u32));
            }
            Ok(Self(ptr.cast()))
        }
    }

    fn set_default_endpoint(&self, device_id: &str, role: ERole) -> Result<(), String> {
        let wide: Vec<u16> = device_id.encode_utf16().chain(Some(0)).collect();
        let hr = unsafe {
            ((*(*self.0).vtbl).set_default_endpoint)(
                self.0.cast(),
                PCWSTR(wide.as_ptr()),
                role.0 as u32,
            )
        };
        if hr.is_err() {
            Err(format!("SetDefaultEndpoint failed (0x{:08X})", hr.0 as u32))
        } else {
            Ok(())
        }
    }

    fn set_endpoint_visibility(&self, device_id: &str, visible: bool) -> Result<(), String> {
        let wide: Vec<u16> = device_id.encode_utf16().chain(Some(0)).collect();
        let hr = unsafe {
            ((*(*self.0).vtbl).set_endpoint_visibility)(
                self.0.cast(),
                PCWSTR(wide.as_ptr()),
                i32::from(visible),
            )
        };
        if hr.is_err() {
            let code = hr.0 as u32;
            if code == 0x8007_0005 {
                Err("Access denied by Windows audio policy (run as Administrator or use Mute / Switch Default)".into())
            } else {
                Err(format!("SetEndpointVisibility failed (0x{code:08X})"))
            }
        } else {
            Ok(())
        }
    }
}

impl Drop for PolicyConfig {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                ((*(*self.0).vtbl).release)(self.0.cast());
            }
        }
    }
}

#[link(name = "ole32")]
unsafe extern "system" {
    #[link_name = "CoCreateInstance"]
    fn CoCreateInstance_raw(
        rclsid: *const GUID,
        outer: *mut c_void,
        clsctx: u32,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT;
}

#[derive(Clone, Debug, PartialEq)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub disabled: bool,
    pub is_default_console: bool,
    pub is_default_comms: bool,
    pub muted: bool,
    pub volume: f32,
    pub peak: f32,
    pub is_beyond: bool,
}

#[derive(Clone, Debug, Default)]
pub struct AudioSnapshot {
    pub outputs: Vec<AudioDeviceInfo>,
    pub inputs: Vec<AudioDeviceInfo>,
    pub resolved_output_id: Option<String>,
    pub resolved_output_name: String,
    pub resolved_input_id: Option<String>,
    pub resolved_input_name: String,
    pub output_gated: bool,
    pub input_gated: bool,
    pub last_error: Option<String>,
}

pub fn is_beyond_device_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains("beyond audio strap")
        || lower.contains("(beyond)")
        || lower.contains("- beyond)")
        || lower.contains("bigscreen beyond")
}

/// Pure device selector shared by runtime and unit tests.
pub fn resolve_target_device<'a>(
    devices: &'a [AudioDeviceInfo],
    configured_id: &str,
) -> Option<&'a AudioDeviceInfo> {
    if !configured_id.is_empty()
        && let Some(exact) = devices.iter().find(|d| d.id == configured_id)
    {
        return Some(exact);
    }
    if configured_id.is_empty() {
        // Prefer an active Beyond Audio Strap / Beyond device, then disabled Beyond device.
        if let Some(d) = devices.iter().find(|d| d.is_beyond && !d.disabled) {
            return Some(d);
        }
        if let Some(d) = devices.iter().find(|d| d.is_beyond) {
            return Some(d);
        }
    }
    None
}

pub fn resolve_fallback_device<'a>(
    devices: &'a [AudioDeviceInfo],
    configured_fallback: &str,
    remembered_prev: Option<&str>,
    target_id: &str,
) -> Option<&'a AudioDeviceInfo> {
    if !configured_fallback.is_empty()
        && configured_fallback != target_id
        && let Some(d) = devices
            .iter()
            .find(|d| d.id == configured_fallback && !d.disabled)
    {
        return Some(d);
    }
    if let Some(prev) = remembered_prev
        && prev != target_id
        && let Some(d) = devices.iter().find(|d| d.id == prev && !d.disabled)
    {
        return Some(d);
    }
    devices
        .iter()
        .find(|d| d.id != target_id && !d.is_beyond && !d.disabled)
}

#[derive(Default)]
struct ChannelRuntimeState {
    /// Device ID we currently hold gated (so we can cleanly restore on exit or target switch).
    gated_device_id: Option<String>,
    /// Action we applied when gating.
    gated_action: Option<AudioAction>,
    /// Pre-fade volume saved before fading down to mute.
    saved_volumes: HashMap<String, f32>,
    /// Remembered previous non-Beyond default device before switching default to Beyond.
    remembered_fallback_id: Option<String>,
}

pub struct AudioController {
    enumerator: Option<IMMDeviceEnumerator>,
    out_state: ChannelRuntimeState,
    in_state: ChannelRuntimeState,
    last_error: Option<String>,
}

impl AudioController {
    pub fn new() -> Self {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let enumerator = unsafe {
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()
        };
        let last_error = if enumerator.is_none() {
            Some("Could not initialize Windows Core Audio enumerator".into())
        } else {
            None
        };
        Self {
            enumerator,
            out_state: ChannelRuntimeState::default(),
            in_state: ChannelRuntimeState::default(),
            last_error,
        }
    }

    pub fn enumerate(&mut self, out_cfg: &ChannelConfig, in_cfg: &ChannelConfig) -> AudioSnapshot {
        let outputs = self.enumerate_flow(eRender);
        let inputs = self.enumerate_flow(eCapture);

        let resolved_out = resolve_target_device(&outputs, &out_cfg.target_id);
        let resolved_in = resolve_target_device(&inputs, &in_cfg.target_id);

        AudioSnapshot {
            resolved_output_id: resolved_out.map(|d| d.id.clone()),
            resolved_output_name: resolved_out
                .map(|d| d.name.clone())
                .unwrap_or_else(|| "Not detected".into()),
            resolved_input_id: resolved_in.map(|d| d.id.clone()),
            resolved_input_name: resolved_in
                .map(|d| d.name.clone())
                .unwrap_or_else(|| "Not detected".into()),
            output_gated: self.out_state.gated_device_id.is_some(),
            input_gated: self.in_state.gated_device_id.is_some(),
            last_error: self.last_error.clone(),
            outputs,
            inputs,
        }
    }

    fn enumerate_flow(&self, flow: EDataFlow) -> Vec<AudioDeviceInfo> {
        let Some(ref en) = self.enumerator else {
            return Vec::new();
        };
        let default_console = unsafe {
            en.GetDefaultAudioEndpoint(flow, eConsole)
                .ok()
                .and_then(|d| device_id(&d))
        };
        let default_comms = unsafe {
            en.GetDefaultAudioEndpoint(flow, eCommunications)
                .ok()
                .and_then(|d| device_id(&d))
        };

        let mask = DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0);
        let Ok(col) = (unsafe { en.EnumAudioEndpoints(flow, mask) }) else {
            return Vec::new();
        };
        let count = unsafe { col.GetCount().unwrap_or(0) };
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Ok(dev) = (unsafe { col.Item(i) }) else {
                continue;
            };
            let Some(id) = device_id(&dev) else { continue };
            let name = device_name(&dev).unwrap_or_else(|| id.clone());
            let state = unsafe { dev.GetState().unwrap_or(DEVICE_STATE_ACTIVE) };
            let disabled = state == DEVICE_STATE_DISABLED;

            let (muted, volume, peak) = if disabled {
                (true, 0.0, 0.0)
            } else {
                let (m, v) = unsafe {
                    dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
                        .ok()
                        .map(|ep| {
                            let m = ep.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                            let v = ep.GetMasterVolumeLevelScalar().unwrap_or(1.0);
                            (m, v.clamp(0.0, 1.0))
                        })
                        .unwrap_or((false, 1.0))
                };
                let peak = unsafe {
                    dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)
                        .ok()
                        .and_then(|mt| mt.GetPeakValue().ok())
                        .unwrap_or(0.0)
                        .clamp(0.0, 1.0)
                };
                (m, v, peak)
            };

            let is_default_console = default_console.as_deref() == Some(id.as_str());
            let is_default_comms = default_comms.as_deref() == Some(id.as_str());
            let is_beyond = is_beyond_device_name(&name);
            out.push(AudioDeviceInfo {
                id,
                name,
                disabled,
                is_default_console,
                is_default_comms,
                muted,
                volume,
                peak,
                is_beyond,
            });
        }
        // Sort Beyond devices first, then active defaults, then alphabetically.
        out.sort_by(|a, b| {
            b.is_beyond
                .cmp(&a.is_beyond)
                .then_with(|| a.disabled.cmp(&b.disabled))
                .then_with(|| b.is_default_console.cmp(&a.is_default_console))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        out
    }

    /// Applies the desired headset-active state (`true` = worn/allow audio, `false` = off-head/gate audio)
    /// to both Output and Input channels according to user configuration.
    /// Returns a human-readable summary of actions performed for the Activity Log.
    pub fn apply_gate(
        &mut self,
        headset_active: bool,
        out_cfg: &ChannelConfig,
        in_cfg: &ChannelConfig,
        fade_ms: u16,
    ) -> Vec<String> {
        let mut logs = Vec::new();
        self.last_error = None;

        if out_cfg.enabled {
            match self.apply_channel(eRender, headset_active, out_cfg, fade_ms) {
                Ok(Some(msg)) => logs.push(msg),
                Ok(None) => {}
                Err(e) => {
                    self.last_error = Some(e.clone());
                    logs.push(format!("Output error: {e}"));
                }
            }
        } else if self.out_state.gated_device_id.is_some() {
            if let Ok(Some(msg)) = self.restore_channel(eRender, out_cfg) {
                logs.push(msg);
            }
        }

        if in_cfg.enabled {
            match self.apply_channel(eCapture, headset_active, in_cfg, 0) {
                Ok(Some(msg)) => logs.push(msg),
                Ok(None) => {}
                Err(e) => {
                    self.last_error = Some(e.clone());
                    logs.push(format!("Mic error: {e}"));
                }
            }
        } else if self.in_state.gated_device_id.is_some() {
            if let Ok(Some(msg)) = self.restore_channel(eCapture, in_cfg) {
                logs.push(msg);
            }
        }

        logs
    }

    /// Restores any audio devices currently held muted/disabled/switched by Beyond Audio.
    pub fn restore_all(&mut self, out_cfg: &ChannelConfig, in_cfg: &ChannelConfig) -> Vec<String> {
        let mut logs = Vec::new();
        if let Ok(Some(m)) = self.restore_channel(eRender, out_cfg) {
            logs.push(m);
        }
        if let Ok(Some(m)) = self.restore_channel(eCapture, in_cfg) {
            logs.push(m);
        }
        logs
    }

    /// Force-restores tracked gated devices AND any resolved Beyond target endpoints currently
    /// left disabled or muted (for example after a crash or previous session).
    pub fn restore_all_force(
        &mut self,
        out_cfg: &ChannelConfig,
        in_cfg: &ChannelConfig,
    ) -> Vec<String> {
        let mut logs = self.restore_all(out_cfg, in_cfg);
        for (flow, cfg, label) in [
            (eRender, out_cfg, "Speakers"),
            (eCapture, in_cfg, "Mic"),
        ] {
            if !cfg.enabled {
                continue;
            }
            let devs = self.enumerate_flow(flow);
            let Some(target) = resolve_target_device(&devs, &cfg.target_id) else {
                continue;
            };
            if target.disabled {
                if let Ok(pc) = PolicyConfig::new()
                    && pc.set_endpoint_visibility(&target.id, true).is_ok()
                {
                    self.wait_for_device_state(&target.id, false, 600);
                    let _ = self.set_mute_with_fade(&target.id, false, 0, None);
                    logs.push(format!("Re-enabled {label}: {}", target.name));
                }
            } else if target.muted && self.set_mute_with_fade(&target.id, false, 0, None).is_ok() {
                logs.push(format!("Unmuted {label}: {}", target.name));
            }
        }
        logs
    }

    fn wait_for_device_state(&self, dev_id: &str, want_disabled: bool, max_wait_ms: u64) {
        let Some(ref en) = self.enumerator else {
            return;
        };
        let wide: Vec<u16> = dev_id.encode_utf16().chain(Some(0)).collect();
        let steps = (max_wait_ms / 25).max(1);
        for _ in 0..steps {
            if let Ok(dev) = unsafe { en.GetDevice(PCWSTR(wide.as_ptr())) }
                && let Ok(st) = unsafe { dev.GetState() }
            {
                let is_disabled = st == DEVICE_STATE_DISABLED;
                if is_disabled == want_disabled {
                    return;
                }
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn restore_channel(
        &mut self,
        flow: EDataFlow,
        cfg: &ChannelConfig,
    ) -> Result<Option<String>, String> {
        let (dev_id, action, saved_vol) = {
            let st = if flow == eRender {
                &mut self.out_state
            } else {
                &mut self.in_state
            };
            let Some(id) = st.gated_device_id.take() else {
                return Ok(None);
            };
            let act = st.gated_action.take().unwrap_or(cfg.action);
            let vol = st.saved_volumes.remove(&id);
            (id, act, vol)
        };
        let label = if flow == eRender { "Output" } else { "Mic" };
        match action {
            AudioAction::Mute => {
                self.set_mute_with_fade(&dev_id, false, 0, saved_vol)?;
                Ok(Some(format!("Restored {label} (unmuted)")))
            }
            AudioAction::SwitchDefault => {
                let _ = self.set_mute_with_fade(&dev_id, false, 0, saved_vol);
                Ok(Some(format!("Restored {label} (unmuted)")))
            }
            AudioAction::DisableDevice => {
                let pc = PolicyConfig::new()?;
                pc.set_endpoint_visibility(&dev_id, true)?;
                let _ = self.set_mute_with_fade(&dev_id, false, 0, saved_vol);
                Ok(Some(format!("Restored {label} (re-enabled)")))
            }
        }
    }

    fn apply_channel(
        &mut self,
        flow: EDataFlow,
        headset_active: bool,
        cfg: &ChannelConfig,
        fade_ms: u16,
    ) -> Result<Option<String>, String> {
        let devices = self.enumerate_flow(flow);
        let Some(target) = resolve_target_device(&devices, &cfg.target_id).cloned() else {
            return Ok(None);
        };
        let kind_label = if flow == eRender { "Speakers" } else { "Mic" };

        // If user switched target device or mode while an older device was gated, restore the old one first.
        // Exception: switching from Mute/SwitchDefault -> DisableDevice on the SAME off-head device
        // should disable directly without briefly unmuting first.
        let need_restore_prev = {
            let st = if flow == eRender {
                &self.out_state
            } else {
                &self.in_state
            };
            match (&st.gated_device_id, st.gated_action) {
                (Some(old), Some(old_act)) if old != &target.id => {
                    let _ = old_act;
                    true
                }
                (Some(_), Some(old_act)) if old_act != cfg.action => {
                    headset_active || old_act == AudioAction::DisableDevice || cfg.action != AudioAction::DisableDevice
                }
                _ => false,
            }
        };
        if need_restore_prev {
            let _ = self.restore_channel(flow, cfg);
        }

        if headset_active {
            // WORN -> make headset audio active!
            let saved_vol = {
                let st = if flow == eRender {
                    &mut self.out_state
                } else {
                    &mut self.in_state
                };
                st.gated_device_id = None;
                st.gated_action = None;
                st.saved_volumes.remove(&target.id)
            };

            match cfg.action {
                AudioAction::Mute => {
                    if target.disabled {
                        if let Ok(pc) = PolicyConfig::new() {
                            let _ = pc.set_endpoint_visibility(&target.id, true);
                        }
                    }
                    self.set_mute_with_fade(&target.id, false, fade_ms, saved_vol)?;
                    Ok(Some(format!("Unmuted {kind_label}: {}", target.name)))
                }
                AudioAction::SwitchDefault => {
                    // Remember current default if it's NOT the target headset
                    if let Some(cur_def) = devices
                        .iter()
                        .find(|d| d.is_default_console && d.id != target.id && !d.disabled)
                    {
                        let st = if flow == eRender {
                            &mut self.out_state
                        } else {
                            &mut self.in_state
                        };
                        st.remembered_fallback_id = Some(cur_def.id.clone());
                    }
                    if target.disabled {
                        if let Ok(pc) = PolicyConfig::new() {
                            let _ = pc.set_endpoint_visibility(&target.id, true);
                        }
                    }
                    let pc = PolicyConfig::new()?;
                    pc.set_default_endpoint(&target.id, eConsole)?;
                    let _ = pc.set_default_endpoint(&target.id, eMultimedia);
                    if cfg.include_comms_role {
                        let _ = pc.set_default_endpoint(&target.id, eCommunications);
                    }
                    let _ = self.set_mute_with_fade(&target.id, false, fade_ms, saved_vol);
                    Ok(Some(format!("Switched default {kind_label} -> {}", target.name)))
                }
                AudioAction::DisableDevice => {
                    // Remember current non-target default before enabling & selecting headset
                    if cfg.set_default_on_enable
                        && let Some(cur_def) = devices
                            .iter()
                            .find(|d| d.is_default_console && d.id != target.id && !d.disabled)
                    {
                        let st = if flow == eRender {
                            &mut self.out_state
                        } else {
                            &mut self.in_state
                        };
                        st.remembered_fallback_id = Some(cur_def.id.clone());
                    }
                    let pc = PolicyConfig::new()?;
                    if target.disabled {
                        pc.set_endpoint_visibility(&target.id, true)?;
                        self.wait_for_device_state(&target.id, false, 600);
                    }
                    if cfg.set_default_on_enable {
                        let _ = pc.set_default_endpoint(&target.id, eConsole);
                        let _ = pc.set_default_endpoint(&target.id, eMultimedia);
                        if cfg.include_comms_role {
                            let _ = pc.set_default_endpoint(&target.id, eCommunications);
                        }
                    }
                    let _ = self.set_mute_with_fade(&target.id, false, 0, saved_vol);
                    if cfg.set_default_on_enable {
                        Ok(Some(format!("Enabled & selected {kind_label}: {}", target.name)))
                    } else {
                        Ok(Some(format!("Enabled {kind_label}: {}", target.name)))
                    }
                }
            }
        } else {
            // OFF-HEAD -> gate headset audio!
            match cfg.action {
                AudioAction::Mute => {
                    let prev_vol = self.set_mute_with_fade(&target.id, true, fade_ms, None)?;
                    let st = if flow == eRender {
                        &mut self.out_state
                    } else {
                        &mut self.in_state
                    };
                    if let Some(v) = prev_vol {
                        st.saved_volumes.insert(target.id.clone(), v);
                    }
                    st.gated_device_id = Some(target.id.clone());
                    st.gated_action = Some(AudioAction::Mute);
                    Ok(Some(format!("Muted {kind_label}: {}", target.name)))
                }
                AudioAction::SwitchDefault => {
                    let remembered = if flow == eRender {
                        self.out_state.remembered_fallback_id.clone()
                    } else {
                        self.in_state.remembered_fallback_id.clone()
                    };
                    let fallback = resolve_fallback_device(
                        &devices,
                        &cfg.fallback_id,
                        remembered.as_deref(),
                        &target.id,
                    )
                    .cloned();

                    let mut msg = if let Some(fb) = fallback {
                        let pc = PolicyConfig::new()?;
                        pc.set_default_endpoint(&fb.id, eConsole)?;
                        let _ = pc.set_default_endpoint(&fb.id, eMultimedia);
                        if cfg.include_comms_role {
                            let _ = pc.set_default_endpoint(&fb.id, eCommunications);
                        }
                        format!("Switched default {kind_label} -> {}", fb.name)
                    } else {
                        format!("No active fallback {kind_label} available")
                    };

                    let mut prev_vol = None;
                    if cfg.also_mute_on_switch && !target.disabled {
                        prev_vol = self.set_mute_with_fade(&target.id, true, fade_ms, None)?;
                        msg.push_str(" (+ muted Beyond)");
                    }
                    let st = if flow == eRender {
                        &mut self.out_state
                    } else {
                        &mut self.in_state
                    };
                    if let Some(v) = prev_vol {
                        st.saved_volumes.insert(target.id.clone(), v);
                    }
                    st.gated_device_id = Some(target.id.clone());
                    st.gated_action = Some(AudioAction::SwitchDefault);
                    Ok(Some(msg))
                }
                AudioAction::DisableDevice => {
                    let pc = PolicyConfig::new()?;
                    let remembered = if flow == eRender {
                        self.out_state.remembered_fallback_id.clone()
                    } else {
                        self.in_state.remembered_fallback_id.clone()
                    };
                    // If another active fallback exists, hand off Windows default cleanly before hiding Beyond
                    if !target.disabled
                        && (target.is_default_console || target.is_default_comms)
                        && let Some(fb) = resolve_fallback_device(
                            &devices,
                            &cfg.fallback_id,
                            remembered.as_deref(),
                            &target.id,
                        )
                    {
                        let _ = pc.set_default_endpoint(&fb.id, eConsole);
                        let _ = pc.set_default_endpoint(&fb.id, eMultimedia);
                        if cfg.include_comms_role {
                            let _ = pc.set_default_endpoint(&fb.id, eCommunications);
                        }
                    }
                    if !target.disabled {
                        pc.set_endpoint_visibility(&target.id, false)?;
                        self.wait_for_device_state(&target.id, true, 400);
                    }
                    let st = if flow == eRender {
                        &mut self.out_state
                    } else {
                        &mut self.in_state
                    };
                    st.gated_device_id = Some(target.id.clone());
                    st.gated_action = Some(AudioAction::DisableDevice);
                    Ok(Some(format!("Hidden {kind_label} from Windows: {}", target.name)))
                }
            }
        }
    }

    /// Sets mute on a device, optionally performing a smooth fade ramp without audio clicks/pops.
    /// Returns the original volume level if a fade-out modified volume before muting.
    fn set_mute_with_fade(
        &self,
        dev_id: &str,
        mute: bool,
        fade_ms: u16,
        restore_vol: Option<f32>,
    ) -> Result<Option<f32>, String> {
        let Some(ref en) = self.enumerator else {
            return Err("Audio enumerator unavailable".into());
        };
        let wide: Vec<u16> = dev_id.encode_utf16().chain(Some(0)).collect();
        let dev = unsafe { en.GetDevice(PCWSTR(wide.as_ptr())) }
            .map_err(|e| format!("Audio endpoint unavailable: {e}"))?;
        let ep: IAudioEndpointVolume = unsafe { dev.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("Endpoint volume control unavailable: {e}"))?;

        let steps = if fade_ms >= 30 {
            ((fade_ms as usize) / 15).clamp(2, 24)
        } else {
            0
        };
        let step_delay = if steps > 0 {
            Duration::from_millis((fade_ms as u64 / steps as u64).max(8))
        } else {
            Duration::ZERO
        };

        unsafe {
            if mute {
                let already_muted = ep.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                if already_muted {
                    return Ok(None);
                }
                let orig = ep.GetMasterVolumeLevelScalar().unwrap_or(1.0).clamp(0.0, 1.0);
                if steps > 0 && orig > 0.01 {
                    for i in 1..=steps {
                        let t = 1.0 - (i as f32 / steps as f32);
                        let _ = ep.SetMasterVolumeLevelScalar(orig * t, std::ptr::null());
                        thread::sleep(step_delay);
                    }
                    ep.SetMute(true, std::ptr::null())
                        .map_err(|e| format!("SetMute(true) failed: {e}"))?;
                    // Restore scalar volume while muted so Windows volume slider shows user's real level!
                    let _ = ep.SetMasterVolumeLevelScalar(orig, std::ptr::null());
                    return Ok(Some(orig));
                }
                ep.SetMute(true, std::ptr::null())
                    .map_err(|e| format!("SetMute(true) failed: {e}"))?;
                Ok(None)
            } else {
                let target_vol = restore_vol
                    .unwrap_or_else(|| ep.GetMasterVolumeLevelScalar().unwrap_or(1.0))
                    .clamp(0.0, 1.0);
                let currently_muted = ep.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                if steps > 0 && currently_muted && target_vol > 0.01 {
                    let _ = ep.SetMasterVolumeLevelScalar(0.0, std::ptr::null());
                    ep.SetMute(false, std::ptr::null())
                        .map_err(|e| format!("SetMute(false) failed: {e}"))?;
                    for i in 1..=steps {
                        let t = i as f32 / steps as f32;
                        let _ = ep.SetMasterVolumeLevelScalar(target_vol * t, std::ptr::null());
                        thread::sleep(step_delay);
                    }
                    let _ = ep.SetMasterVolumeLevelScalar(target_vol, std::ptr::null());
                } else {
                    if let Some(v) = restore_vol {
                        let _ = ep.SetMasterVolumeLevelScalar(v.clamp(0.0, 1.0), std::ptr::null());
                    }
                    ep.SetMute(false, std::ptr::null())
                        .map_err(|e| format!("SetMute(false) failed: {e}"))?;
                }
                Ok(None)
            }
        }
    }
}

fn device_id(dev: &IMMDevice) -> Option<String> {
    unsafe {
        let raw = dev.GetId().ok()?;
        let s = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        s
    }
}

fn device_name(dev: &IMMDevice) -> Option<String> {
    unsafe {
        let store = dev.OpenPropertyStore(STGM_READ).ok()?;
        let pv = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let pw = PropVariantToStringAlloc(&pv).ok()?;
        let s = pw.to_string().ok();
        CoTaskMemFree(Some(pw.0.cast()));
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(id: &str, name: &str, disabled: bool, def: bool) -> AudioDeviceInfo {
        AudioDeviceInfo {
            id: id.into(),
            name: name.into(),
            disabled,
            is_default_console: def,
            is_default_comms: def,
            muted: false,
            volume: 0.8,
            peak: 0.0,
            is_beyond: is_beyond_device_name(name),
        }
    }

    #[test]
    fn auto_detects_beyond_across_usb_renumbering() {
        assert!(is_beyond_device_name("Speakers (4- Beyond Audio Strap)"));
        assert!(is_beyond_device_name("Speakers (8- Beyond Audio Strap)"));
        assert!(is_beyond_device_name("Microphone (Beyond)"));
        assert!(!is_beyond_device_name("Headphones (Realtek USB Audio)"));
    }

    #[test]
    fn target_and_fallback_resolution_prefer_active_devices() {
        let devs = vec![
            mk("beyond-1", "Speakers (4- Beyond Audio Strap)", false, true),
            mk("desk-1", "Headphones (Realtek USB Audio)", false, false),
            mk("mon-1", "MO32U2 (NVIDIA High Definition Audio)", true, false),
        ];
        let t = resolve_target_device(&devs, "").unwrap();
        assert_eq!(t.id, "beyond-1");

        let fb = resolve_fallback_device(&devs, "", None, "beyond-1").unwrap();
        assert_eq!(fb.id, "desk-1");

        let fb_remembered = resolve_fallback_device(&devs, "", Some("desk-1"), "beyond-1").unwrap();
        assert_eq!(fb_remembered.id, "desk-1");
    }
}
