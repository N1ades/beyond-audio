# Beyond Audio

Native Windows 11 **Liquid Glass** system-tray utility written in Rust that automatically keeps your **Bigscreen Beyond** (1 / 2 / 2e) audio devices active only while the headset is actually worn.

<p align="center">
  <img src="docs/preview-overview-dark.png" alt="Beyond Audio — Live Liquid Glass Overview" width="100%"/>
</p>

---

## Features

### Real-Time Bigscreen Beyond Worn Detection
- **Direct Passive USB HID (`VID_35BD&PID_0101`)**: Opens the headset HID interface with shared read-only access (`FILE_SHARE_READ | FILE_SHARE_WRITE`) so it runs alongside `BeyondHID.exe` and SteamVR with zero interference — and continues working even when SteamVR is closed.
- **Factory Calibration & Moving-Average Hysteresis**: Automatically loads factory flash calibration (`cal`, `thresh`, `hyst`, `trim`, `prox_offset`) from your installed Bigscreen Beyond Driver backups and runs the exact moving-average + hysteresis detector, with live 60-sample waveform visualization, custom threshold/offset sliders, and one-click **Calibrate Off-Head**.
- **SteamVR / OpenVR Fallback (`IVRSystem_022`)**: Dynamically attaches only while `vrserver.exe` is already running (never launches headless SteamVR) to read `GetTrackedDeviceActivityLevel(0)`. Selectable as **Auto**, **Direct HID**, or **SteamVR**.

### Configurable Windows Core Audio Gating
- **Independent Speakers & Microphone Control**: Automatically detects `Beyond Audio Strap` speakers and `Beyond` microphone even across Windows USB port renumbering, or lets you pick any playback/capture endpoint manually.
- **Three Off-Head Action Modes**:
  1. **Hide / Disable Device (Default)** (`IPolicyConfig::SetEndpointVisibility`): Completely removes the headset audio device from Windows Sound output (`Win+Ctrl+V`), Volume Mixer, and apps while off-head (no Administrator privileges required), smoothly handing off to your fallback device, and automatically re-enables + selects it when worn — including after USB reconnects or PC wake.
  2. **Switch Default** (`IPolicyConfig::SetDefaultEndpoint`): Switches Windows default playback/communications audio to your configured fallback device (or auto-remembered previous default) when taken off, and back to Beyond when worn — with optional simultaneous Beyond mute.
  3. **Mute / Unmute** (`IAudioEndpointVolume::SetMute`): Mutes smoothly with an optional configurable fade ramp (`0–1000 ms`) while preserving your exact volume level and keeping the endpoint visible.
- **Asymmetric Delays & Overrides**: Configure **Put-on activation delay** (`0–5 s`, default instant) and **Take-off grace delay** (`0–30 s`, default `2.0 s`), disconnect behavior, quick overrides (`Auto`, `Force On`, `Force Off`, `Paused`), and automatic **Restore headset audio on quit**.

### Native System Tray, Auto-Start & Apple Liquid Glass UI
- **Auto-Start Built In**: Toggle **Start with Windows** (`HKCU\...\Run` with `--background`), **Start with SteamVR** (`.vrmanifest` auto-launch via live OpenVR or offline config), and **Start minimized to system tray** directly in **Startup & App**, **Options**, or the right-click tray menu.
- **Dynamic Tray Icon & Acrylic Popup**: The system tray icon reflects live state (**Worn**, **Off-Head / Gated**, **Override**) and right-clicking opens an instant DWM Acrylic Liquid Glass popup for one-click mode overrides and Windows startup toggling.
- **Single ~1 MB Native Binary**: Frameless rounded Windows 11 window (`DWMWCP_ROUND`) with D3D11 + DirectComposition GPU Liquid Glass optics (live WGC desktop refraction, 5-level bicubic mipmap blur, Cauchy RGB dispersion, 6 theme presets, 8 customizable color slots, Accent Hue Shift, Reduce Transparency, and Reduce Motion). Closing the window exits the GPU UI child completely so background idle usage stays near 0% CPU.

<p align="center">
  <img src="docs/preview-audio-dark.png" alt="Beyond Audio — Audio Routing & Hide Device" width="49%"/>
  <img src="docs/preview-startup-dark.png" alt="Beyond Audio — Startup & App Settings" width="49%"/>
</p>
<p align="center">
  <img src="docs/preview-appearance-dark.png" alt="Beyond Audio — Liquid Glass Appearance Studio" width="70%"/>
</p>

---

## Building from Source

Requires Windows 10/11 (x64) and Rust (`edition = 2024`, stable MSVC toolchain):

```powershell
# Run all unit tests
cargo test --release

# Build optimized standalone release executable (~1 MB)
cargo build --release
```

Output binary: `target\release\beyond-audio.exe`

---

## CLI Commands

| Flag | Description |
| --- | --- |
| *(none)* | Start tray daemon and open the Liquid Glass window |
| `--background` | Start silently in the system tray without opening the window |
| `--register` / `--unregister` | Add or remove Windows login autostart (`HKCU\...\Run`) |
| `--status` | Exit `0` if Windows autostart is active for this executable, `2` if not |
| `--register-steamvr` / `--unregister-steamvr` | Add or remove SteamVR `.vrmanifest` auto-launch |
| `--status-steamvr` | Exit `0` if SteamVR auto-launch is active, `2` if not |
| `--probe` | Read-only hardware & audio diagnostic written to `%LOCALAPPDATA%\Beyond Audio\last-probe.txt` |

Local configuration is stored atomically in `%LOCALAPPDATA%\Beyond Audio\settings.json`.

---

## License

[MIT](LICENSE) — symbol fallback font `assets/BeyondSymbols.ttf` is licensed under the DejaVu license ([assets/LICENSE-DejaVu.txt](assets/LICENSE-DejaVu.txt)).
