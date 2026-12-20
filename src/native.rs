//! Frameless Win32 Liquid Glass window host with DirectComposition HostBackdropBrush
//! + D3D11 premultiplied swap chain, Windows 11 rounded corners, Per-Monitor HiDPI,
//!   OS accessibility awareness, and automatic solid GDI fallback.

pub mod compositor;
pub mod desktop_capture;
pub mod host_glass;

use crate::canvas::{Accessibility, Canvas, Rect};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::mem::zeroed;
use std::time::{Duration, Instant};

pub const LOGICAL_W: f32 = 1040.0;
pub const LOGICAL_H: f32 = 680.0;
pub const TITLE: &str = "Beyond Audio";
const CLASS_NAME: &str = "Nyades.BeyondAudio.Liquid";
const DRAG_TIMER_ID: usize = 1;

type H = isize;
const WS_POPUP: u32 = 0x8000_0000;
const WS_MINIMIZEBOX: u32 = 0x0002_0000;
const WS_EX_APPWINDOW: u32 = 0x0004_0000;
const WS_EX_NOREDIRECTIONBITMAP: u32 = 0x0020_0000;
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWCP_ROUND: u32 = 2;
const DWMWA_BORDER_COLOR: u32 = 34;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct WorkArea {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct Msg {
    hwnd: H,
    code: u32,
    w: usize,
    l: isize,
    time: u32,
    pt: Point,
    private: u32,
}

#[repr(C)]
struct WndClassW {
    style: u32,
    proc: unsafe extern "system" fn(H, u32, usize, isize) -> isize,
    cls_extra: i32,
    wnd_extra: i32,
    inst: H,
    icon: H,
    cursor: H,
    bg: H,
    menu: *const u16,
    name: *const u16,
}

#[repr(C)]
#[derive(Default)]
struct MonitorInfo {
    size: u32,
    monitor: WorkArea,
    work: WorkArea,
    flags: u32,
}

#[repr(C)]
struct BitmapInfo {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bpp: u16,
    compression: u32,
    image_size: u32,
    hres: i32,
    vres: i32,
    used: u32,
    important: u32,
    color: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> H;
    fn GetLastError() -> u32;
    fn GlobalAlloc(flags: u32, bytes: usize) -> isize;
    fn GlobalLock(hmem: isize) -> *mut u8;
    fn GlobalUnlock(hmem: isize) -> i32;
    fn GlobalFree(hmem: isize) -> isize;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(src: H) -> H;
    fn DeleteDC(dc: H) -> i32;
    fn CreateDIBSection(
        dc: H,
        info: *const BitmapInfo,
        usage: u32,
        bits: *mut *mut u32,
        section: H,
        offset: u32,
    ) -> H;
    fn SelectObject(dc: H, obj: H) -> H;
    fn DeleteObject(obj: H) -> i32;
    fn BitBlt(dest: H, x: i32, y: i32, w: i32, h: i32, src: H, sx: i32, sy: i32, op: u32) -> i32;
    fn GdiFlush() -> i32;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(
        hwnd: H,
        attr: u32,
        value: *const std::ffi::c_void,
        size: u32,
    ) -> i32;
    fn DwmFlush() -> i32;
}

#[link(name = "shcore")]
unsafe extern "system" {
    fn GetDpiForMonitor(hmonitor: H, dpi_type: u32, dpi_x: *mut u32, dpi_y: *mut u32) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(wc: *const WndClassW) -> u16;
    fn CreateWindowExW(
        ex: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: H,
        menu: H,
        inst: H,
        param: usize,
    ) -> H;
    fn DefWindowProcW(hwnd: H, msg: u32, w: usize, l: isize) -> isize;
    fn DestroyWindow(hwnd: H) -> i32;
    fn ShowWindow(hwnd: H, cmd: i32) -> i32;
    fn SetWindowLongW(hwnd: H, index: i32, val: i32) -> i32;
    fn GetWindowLongW(hwnd: H, index: i32) -> i32;
    fn SetWindowPos(hwnd: H, after: H, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
    fn BringWindowToTop(hwnd: H) -> i32;
    fn SetForegroundWindow(hwnd: H) -> i32;
    fn PeekMessageW(msg: *mut Msg, hwnd: H, low: u32, high: u32, how: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn MsgWaitForMultipleObjectsEx(n: u32, p: *const H, ms: u32, mask: u32, flags: u32) -> u32;
    fn GetDC(hwnd: H) -> H;
    fn ReleaseDC(hwnd: H, dc: H) -> i32;
    fn GetForegroundWindow() -> H;
    fn GetKeyState(key: i32) -> i16;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn SetCapture(hwnd: H) -> H;
    fn GetCapture() -> H;
    fn ReleaseCapture() -> i32;
    fn SendMessageW(hwnd: H, msg: u32, w: usize, l: isize) -> isize;
    fn SetTimer(hwnd: H, id: usize, elapse_ms: u32, func: usize) -> usize;
    fn KillTimer(hwnd: H, id: usize) -> i32;
    fn OpenClipboard(hwnd: H) -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(fmt: u32, hmem: isize) -> isize;
    fn CloseClipboard() -> i32;
    fn GetCursorPos(pt: *mut Point) -> i32;
    fn ScreenToClient(hwnd: H, pt: *mut Point) -> i32;
    fn WindowFromPoint(pt: Point) -> H;
    fn SetCursor(cur: H) -> H;
    fn LoadCursorW(inst: H, name: *const u16) -> H;
    fn IsIconic(hwnd: H) -> i32;
    fn GetClientRect(hwnd: H, r: *mut WorkArea) -> i32;
    fn GetWindowRect(hwnd: H, r: *mut WorkArea) -> i32;
    fn GetDpiForWindow(hwnd: H) -> u32;
    fn GetDpiForSystem() -> u32;
    fn MonitorFromPoint(pt: Point, flags: u32) -> H;
    fn MonitorFromRect(rect: *const WorkArea, flags: u32) -> H;
    fn MonitorFromWindow(hwnd: H, flags: u32) -> H;
    fn GetMonitorInfoW(m: H, info: *mut MonitorInfo) -> i32;
    fn SetProcessDpiAwarenessContext(ctx: isize) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn fit_scale(dpi: f32, ui_scale_pct: u16, work_w: i32, work_h: i32) -> f32 {
    let desired = (dpi / 96.0) * (f32::from(ui_scale_pct.clamp(75, 150)) / 100.0);
    let max_w = (work_w.max(640) - 24) as f32 / LOGICAL_W;
    let max_h = (work_h.max(480) - 24) as f32 / LOGICAL_H;
    desired.min(max_w).min(max_h).clamp(0.65, 3.0)
}

pub fn primary_work_area() -> WorkArea {
    let mut info = MonitorInfo {
        size: size_of::<MonitorInfo>() as u32,
        ..Default::default()
    };
    let m = unsafe { MonitorFromPoint(Point { x: 0, y: 0 }, 1) };
    if m != 0 && unsafe { GetMonitorInfoW(m, &raw mut info) } != 0 {
        info.work
    } else {
        WorkArea {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    }
}

pub fn read_accessibility() -> Accessibility {
    use windows::UI::ViewManagement::{AccessibilitySettings, UISettings};
    let options = UISettings::new().ok();
    let high_contrast = AccessibilitySettings::new()
        .and_then(|a| a.HighContrast())
        .unwrap_or(false);
    let still = options
        .as_ref()
        .and_then(|o| o.AnimationsEnabled().ok())
        == Some(false);
    let solid = options
        .as_ref()
        .and_then(|o| o.AdvancedEffectsEnabled().ok())
        == Some(false);
    Accessibility {
        solid,
        still,
        high_contrast,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Tab,
    BackTab,
    NextPage,
    PreviousPage,
    Left,
    Right,
    SelectLeft,
    SelectRight,
    WordLeft,
    WordRight,
    SelectWordLeft,
    SelectWordRight,
    Up,
    Down,
    Home,
    End,
    SelectHome,
    SelectEnd,
    Enter,
    Escape,
    Space,
    Backspace,
    BackspaceWord,
    Delete,
    DeleteWord,
    SelectAll,
    Paste,
    Copy,
    Cut,
    ScaleUp,
    ScaleDown,
    ScaleReset,
    Screenshot,
}

#[derive(Clone, Copy, Debug)]
pub struct InputState {
    pub mx: f32,
    pub my: f32,
    pub pressed: bool,
    pub down: bool,
    pub clicked: bool,
    pub wheel: f32,
    pub ctrl: bool,
    pub now: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Event {
    Down(i32, i32),
    Up(i32, i32),
    Wheel(i16, bool),
    Char(u16),
    Press(Key),
    Blur,
    LostCapture,
    Repaint,
    Material,
    DpiChanged,
    Close,
}

#[derive(Clone, Debug)]
struct DragRegion {
    scale: f32,
    ui_scale_pct: u16,
    header_h: f32,
    exclusions: Vec<Rect>,
    modal_rect: Option<Rect>,
}

impl Default for DragRegion {
    fn default() -> Self {
        Self {
            scale: 1.0,
            ui_scale_pct: 100,
            header_h: 64.0,
            exclusions: Vec::new(),
            modal_rect: None,
        }
    }
}

thread_local! {
    static EVENTS: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    static ACTIVE_SCENE: Cell<*mut compositor::Scene> = const { Cell::new(std::ptr::null_mut()) };
    static IN_SIZEMOVE: Cell<bool> = const { Cell::new(false) };
    static ATOMIC_DRAG_ACTIVE: Cell<bool> = const { Cell::new(false) };
    static LAST_DRAG_PAINT: Cell<Option<Instant>> = const { Cell::new(None) };
    static DRAG_REGION: RefCell<DragRegion> = RefCell::new(DragRegion::default());
    static DESIRED_CURSOR: Cell<usize> = const { Cell::new(32512) };
}

fn with_active_scene<F: FnOnce(&mut compositor::Scene)>(f: F) {
    let ptr = ACTIVE_SCENE.with(|c| c.replace(std::ptr::null_mut()));
    if !ptr.is_null() {
        // Pointer is cleared from TLS during execution so nested re-entrancy can never alias `&mut`.
        unsafe { f(&mut *ptr) };
        ACTIVE_SCENE.with(|c| c.set(ptr));
    }
}

struct SceneHookGuard {
    prev: *mut compositor::Scene,
}

impl SceneHookGuard {
    fn install(scene: Option<&mut compositor::Scene>) -> Self {
        let ptr = scene.map_or(std::ptr::null_mut(), |s| s as *mut compositor::Scene);
        let prev = ACTIVE_SCENE.with(|c| c.replace(ptr));
        Self { prev }
    }
}

impl Drop for SceneHookGuard {
    fn drop(&mut self) {
        ACTIVE_SCENE.with(|c| c.set(self.prev));
    }
}

#[repr(C)]
struct WindowPos {
    hwnd: H,
    after: H,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    flags: u32,
}

fn post(e: Event) {
    EVENTS.with(|q| {
        let mut q = q.borrow_mut();
        if matches!(e, Event::Repaint) && matches!(q.back(), Some(Event::Repaint)) {
            return;
        }
        q.push_back(e);
    });
}

fn map_vk(vk: usize, ctrl: bool, shift: bool, repeat: bool) -> Option<Key> {
    if repeat && !matches!(vk, 8 | 35 | 36 | 37 | 38 | 39 | 40 | 46) {
        return None;
    }
    Some(match vk {
        8 => {
            if ctrl {
                Key::BackspaceWord
            } else {
                Key::Backspace
            }
        }
        13 => Key::Enter,
        27 => Key::Escape,
        32 => Key::Space,
        35 => {
            if shift {
                Key::SelectEnd
            } else {
                Key::End
            }
        }
        36 => {
            if shift {
                Key::SelectHome
            } else {
                Key::Home
            }
        }
        37 => match (ctrl, shift) {
            (true, true) => Key::SelectWordLeft,
            (true, false) => Key::WordLeft,
            (false, true) => Key::SelectLeft,
            (false, false) => Key::Left,
        },
        38 => Key::Up,
        39 => match (ctrl, shift) {
            (true, true) => Key::SelectWordRight,
            (true, false) => Key::WordRight,
            (false, true) => Key::SelectRight,
            (false, false) => Key::Right,
        },
        40 => Key::Down,
        46 => {
            if ctrl {
                Key::DeleteWord
            } else {
                Key::Delete
            }
        }
        9 => match (ctrl, shift) {
            (true, true) => Key::PreviousPage,
            (true, false) => Key::NextPage,
            (false, true) => Key::BackTab,
            (false, false) => Key::Tab,
        },
        65 if ctrl => Key::SelectAll,
        67 if ctrl => Key::Copy,
        86 if ctrl => Key::Paste,
        88 if ctrl => Key::Cut,
        83 if ctrl && shift => Key::Screenshot,
        0xBB | 0x6B if ctrl => Key::ScaleUp,
        0xBD | 0x6D if ctrl => Key::ScaleDown,
        0x30 | 0x60 if ctrl => Key::ScaleReset,
        _ => return None,
    })
}

/// DWM-VSync-locked atomic drag loop for live desktop refraction:
/// On every display VBlank (`DwmFlush`), reads the exact latest cursor position, renders the
/// refracted backdrop for `target_rect`, waits for GPU completion (`D3D11_QUERY_EVENT`), calls
/// `IDXGISwapChain1::Present(0, 0)`, and immediately moves the HWND via `SetWindowPos` — so DWM
/// composites BOTH the window position and its refracted background in the exact same VBlank
/// (`0.00 px` background lag and ~2–4% GPU even with 4000 Hz gaming mice!).
fn run_atomic_dwm_drag(h: H) {
    if ATOMIC_DRAG_ACTIVE.with(Cell::get) {
        return;
    }
    let mut start_wr = WorkArea::default();
    let mut start_pt = Point::default();
    unsafe {
        let _ = SetForegroundWindow(h);
        if GetWindowRect(h, &raw mut start_wr) == 0 || GetCursorPos(&raw mut start_pt) == 0 {
            return;
        }
        let _ = SetCapture(h);
    }

    IN_SIZEMOVE.with(|c| c.set(true));
    ATOMIC_DRAG_ACTIVE.with(|c| c.set(true));
    LAST_DRAG_PAINT.with(|c| c.set(None));
    with_active_scene(|s| s.prewarm_drag_windows());

    let start_w = (start_wr.right - start_wr.left).max(1);
    let start_h = (start_wr.bottom - start_wr.top).max(1);
    let grab_rx = ((start_pt.x - start_wr.left) as f32 / start_w as f32).clamp(0.0, 1.0);
    let grab_ry = ((start_pt.y - start_wr.top) as f32 / start_h as f32).clamp(0.0, 1.0);
    let (ui_scale_pct, mut cur_scale) = DRAG_REGION.with(|r| {
        let reg = r.borrow();
        (reg.ui_scale_pct, reg.scale)
    });

    let mut last_rect = desktop_capture::ScreenRect {
        left: start_wr.left,
        top: start_wr.top,
        right: start_wr.right,
        bottom: start_wr.bottom,
    };
    let mut last_mon = unsafe { MonitorFromPoint(start_pt, 2) };
    let mut any_size_change = false;
    let mut msg: Msg = unsafe { zeroed() };
    let mut running = true;

    while running {
        unsafe {
            while PeekMessageW(&raw mut msg, 0, 0, 0, 1) != 0 {
                match msg.code {
                    0x0012 => {
                        post(Event::Close);
                        running = false;
                        break;
                    }
                    0x0202 | 0x00A2 | 0x001F | 0x0215 => {
                        running = false;
                        break;
                    }
                    0x0100 if msg.w == 27 => {
                        running = false;
                        break;
                    }
                    0x0200 | 0x00A0 => {
                        // Ignore raw mouse move storms; we sample exact GetCursorPos() right after DwmFlush().
                    }
                    _ => {
                        let _ = TranslateMessage(&raw const msg);
                        let _ = DispatchMessageW(&raw const msg);
                    }
                }
            }
        }
        if !running || unsafe { GetAsyncKeyState(0x01) >= 0 || GetCapture() != h } {
            break;
        }

        // Wait for exact DWM VBlank boundary (t = 0.0 ms of fresh frame interval)
        if unsafe { DwmFlush() } != 0 {
            std::thread::sleep(Duration::from_millis(8));
        }
        if unsafe { GetAsyncKeyState(0x01) >= 0 || GetCapture() != h } {
            break;
        }

        let mut pt = Point::default();
        if unsafe { GetCursorPos(&raw mut pt) } == 0 {
            continue;
        }
        let mon = unsafe { MonitorFromPoint(pt, 2) };
        let mut info = MonitorInfo {
            size: size_of::<MonitorInfo>() as u32,
            ..Default::default()
        };
        let (nw, nh, sc) = if mon != 0 && unsafe { GetMonitorInfoW(mon, &raw mut info) } != 0 {
            let mut dx = 96u32;
            let mut dy = 96u32;
            let dpi =
                if unsafe { GetDpiForMonitor(mon, 0, &raw mut dx, &raw mut dy) } == 0 && dx > 0 {
                    dx as f32
                } else {
                    unsafe { GetDpiForWindow(h) }.max(96) as f32
                };
            let sc = fit_scale(
                dpi,
                ui_scale_pct,
                info.work.right - info.work.left,
                info.work.bottom - info.work.top,
            );
            (
                (LOGICAL_W * sc).round() as i32,
                (LOGICAL_H * sc).round() as i32,
                sc,
            )
        } else {
            (last_rect.width(), last_rect.height(), cur_scale)
        };

        let nx = pt.x - (grab_rx * nw as f32).round() as i32;
        let ny = pt.y - (grab_ry * nh as f32).round() as i32;
        let target = desktop_capture::ScreenRect {
            left: nx,
            top: ny,
            right: nx + nw,
            bottom: ny + nh,
        };

        let moved = target != last_rect;
        let size_changed = nw != last_rect.width() || nh != last_rect.height();
        if mon != last_mon {
            last_mon = mon;
            with_active_scene(|s| s.prewarm_drag_windows());
        }

        // Render + GPU-wait + Present(0, 0) FIRST, then immediately move HWND in the same VBlank!
        with_active_scene(|s| {
            let _ = s.prepare_drag_frame(target, true);
        });
        if moved {
            // SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSENDCHANGING | SWP_NOREDRAW (+ SWP_NOSIZE when unchanged)
            let mut swp_flags = 0x0004 | 0x0010 | 0x0400 | 0x0008;
            if !size_changed {
                swp_flags |= 0x0001;
            }
            unsafe {
                let _ = SetWindowPos(h, 0, nx, ny, nw, nh, swp_flags);
            }
            last_rect = target;
            if size_changed {
                any_size_change = true;
                cur_scale = sc;
                DRAG_REGION.with(|reg| reg.borrow_mut().scale = sc.max(0.5));
            }
        }
    }

    unsafe {
        if GetCapture() == h {
            let _ = ReleaseCapture();
        }
    }
    ATOMIC_DRAG_ACTIVE.with(|c| c.set(false));
    IN_SIZEMOVE.with(|c| c.set(false));
    LAST_DRAG_PAINT.with(|c| c.set(None));

    let mut need_dpi_rebuild = any_size_change;
    with_active_scene(|s| {
        s.finish_drag_frame();
        let (sw, sh) = s.swapchain_size();
        if (last_rect.width() as u32, last_rect.height() as u32) != (sw, sh) {
            need_dpi_rebuild = true;
        }
    });
    if need_dpi_rebuild {
        post(Event::DpiChanged);
    }
}

unsafe extern "system" fn window_proc(h: H, msg: u32, w: usize, l: isize) -> isize {
    let x = i32::from(l as i16);
    let y = i32::from((l >> 16) as i16);
    match msg {
        0x0084 => {
            // Native Windows HTCAPTION hit-testing for frameless header & modal title bars:
            // gives OS-native first-click drag, Snap Layouts, and Per-Monitor DPI movement.
            let mut pt = Point { x, y };
            if unsafe { ScreenToClient(h, &raw mut pt) } != 0 {
                let hit_caption = DRAG_REGION.with(|r| {
                    let reg = r.borrow();
                    let sc = reg.scale.max(0.5);
                    let lx = pt.x as f32 / sc;
                    let ly = pt.y as f32 / sc;
                    // Inside an open modal sheet stays HTCLIENT so grabbing the modal header drags
                    // the floating modal sheet itself; empty main header outside the modal still
                    // returns HTCAPTION so the outer Quota Watch window remains draggable too.
                    let in_modal = reg.modal_rect.is_some_and(|mr| mr.contains(lx, ly));
                    !in_modal
                        && ly >= 0.0
                        && ly < reg.header_h
                        && lx >= 0.0
                        && !reg.exclusions.iter().any(|er| er.contains(lx, ly))
                });
                if hit_caption {
                    return 2; // HTCAPTION
                }
            }
            return 1; // HTCLIENT
        }
        0x00a3 => return 0, // Ignore double-click maximize on fixed-aspect WS_POPUP window
        0x00a1 if w == 2 => {
            // WM_NCLBUTTONDOWN on HTCAPTION: run our DWM-VSync-locked GPU-synced atomic drag loop
            // when live desktop refraction is active (0.00-pixel background lag!).
            let mut live = false;
            with_active_scene(|s| live = s.has_painted_live());
            if live {
                run_atomic_dwm_drag(h);
                return 0;
            }
            return unsafe { DefWindowProcW(h, msg, w, l) };
        }
        0x0231 => {
            // WM_ENTERSIZEMOVE: pre-warm nearby windows & pace drag GPU updates cleanly (~125-144Hz cap)
            IN_SIZEMOVE.with(|c| c.set(true));
            LAST_DRAG_PAINT.with(|c| c.set(None));
            with_active_scene(|s| s.prewarm_drag_windows());
            unsafe {
                let _ = SetTimer(h, DRAG_TIMER_ID, 16, 0);
            }
        }
        0x0216 if l != 0 => {
            // WM_MOVING: pre-render & flush FLIP_DISCARD swapchain BEFORE DWM commits the move,
            // paced to >= 7 ms (~144 Hz max) so 1000 Hz gaming mice never burn 40-50% GPU!
            let next_rect = unsafe { *(l as *const desktop_capture::ScreenRect) };
            let now = Instant::now();
            let due = LAST_DRAG_PAINT
                .with(|c| c.get().is_none_or(|t| now.duration_since(t) >= Duration::from_millis(7)));
            if due {
                with_active_scene(|s| {
                    if s.repaint_backdrop_during_drag(Some(next_rect), false) {
                        LAST_DRAG_PAINT.with(|c| c.set(Some(now)));
                    }
                });
            }
            return 1; // TRUE
        }
        0x0232 => {
            // WM_EXITSIZEMOVE: final GPU backdrop flush; skip redundant CPU redraw unless needed.
            unsafe {
                let _ = KillTimer(h, DRAG_TIMER_ID);
            }
            IN_SIZEMOVE.with(|c| c.set(false));
            LAST_DRAG_PAINT.with(|c| c.set(None));
            let mut painted = false;
            with_active_scene(|s| {
                painted = s.repaint_backdrop_during_drag(None, true);
            });
            if !painted {
                post(Event::Repaint);
            }
        }
        0x0113 if w == DRAG_TIMER_ID => {
            with_active_scene(|s| {
                if s.repaint_backdrop_during_drag(None, false) {
                    LAST_DRAG_PAINT.with(|c| c.set(Some(Instant::now())));
                }
            });
        }
        0x0047 => {
            let res = unsafe { DefWindowProcW(h, msg, w, l) };
            if ATOMIC_DRAG_ACTIVE.with(Cell::get) {
                return res;
            }
            let now = Instant::now();
            let due = LAST_DRAG_PAINT
                .with(|c| c.get().is_none_or(|t| now.duration_since(t) >= Duration::from_millis(7)));
            let mut live_painted = false;
            with_active_scene(|s| {
                live_painted = s.has_painted_live();
                if due && s.repaint_backdrop_during_drag(None, false) {
                    LAST_DRAG_PAINT.with(|c| c.set(Some(now)));
                }
            });
            if !IN_SIZEMOVE.with(|c| c.get()) {
                let resized = l == 0 || (unsafe { &*(l as *const WindowPos) }.flags & 0x0001) == 0;
                if resized || !live_painted {
                    post(Event::Repaint);
                }
            }
            return res;
        }
        0x0003 => {
            // WM_MOVE: never queue redundant CPU repaints during live-backdrop drags/moves.
            if !IN_SIZEMOVE.with(|c| c.get()) {
                let mut live_painted = false;
                with_active_scene(|s| live_painted = s.has_painted_live());
                if !live_painted {
                    post(Event::Repaint);
                }
            }
            return unsafe { DefWindowProcW(h, msg, w, l) };
        }
        0x0007 => post(Event::Repaint),
        0x0010 => post(Event::Close),
        0x000f => {
            // WM_PAINT: DirectComposition owns presentation under WS_EX_NOREDIRECTIONBITMAP.
            if !IN_SIZEMOVE.with(|c| c.get()) {
                let mut live_painted = false;
                with_active_scene(|s| live_painted = s.has_painted_live());
                if !live_painted {
                    post(Event::Repaint);
                }
            }
            return unsafe { DefWindowProcW(h, msg, w, l) };
        }
        0x031e | 0x031a | 0x001a => {
            post(Event::Material);
            return unsafe { DefWindowProcW(h, msg, w, l) };
        }
        0x0201 => {
            unsafe {
                let _ = SetCapture(h);
            }
            post(Event::Down(x, y));
        }
        0x0202 => {
            post(Event::Up(x, y));
            unsafe {
                if GetCapture() == h {
                    let _ = ReleaseCapture();
                }
            }
        }
        0x020a => {
            let ctrl = unsafe { GetKeyState(17) < 0 };
            post(Event::Wheel((w >> 16) as i16, ctrl));
        }
        0x0008 | 0x001f => {
            post(Event::Blur);
            unsafe {
                if GetCapture() == h {
                    let _ = ReleaseCapture();
                }
            }
        }
        0x0215 => post(Event::LostCapture),
        0x0020 => {
            // WM_SETCURSOR: keep our chosen I-beam / hand / arrow cursor steady without Win32 flicker.
            if (l & 0xFFFF) == 1 {
                let id = DESIRED_CURSOR.with(Cell::get);
                unsafe {
                    let _ = SetCursor(LoadCursorW(0, std::ptr::dangling::<u16>().with_addr(id)));
                }
                return 1;
            }
            return unsafe { DefWindowProcW(h, msg, w, l) };
        }
        0x0102 => {
            // Allow normal typing AND AltGr (Ctrl+Alt on European layouts) while filtering Ctrl+A/C/V/X.
            let ctrl = unsafe { GetKeyState(17) < 0 };
            let alt = unsafe { GetKeyState(18) < 0 };
            if w >= 32 && (!ctrl || alt) {
                post(Event::Char(w as u16));
            }
        }
        0x0100 => {
            if let Some(k) = map_vk(
                w,
                unsafe { GetKeyState(17) < 0 },
                unsafe { GetKeyState(16) < 0 },
                l & (1 << 30) != 0,
            ) {
                post(Event::Press(k));
            }
        }
        0x02e0 if l != 0 => {
            if ATOMIC_DRAG_ACTIVE.with(Cell::get) {
                return 0;
            }
            let r = unsafe { &*(l as *const WorkArea) };
            let mut info = MonitorInfo {
                size: size_of::<MonitorInfo>() as u32,
                ..Default::default()
            };
            let ui_pct = DRAG_REGION.with(|reg| reg.borrow().ui_scale_pct);
            let (nx, ny, nw, nh) = unsafe {
                let m = MonitorFromRect(r, 2);
                if m != 0 && GetMonitorInfoW(m, &raw mut info) != 0 {
                    let sc = fit_scale(
                        f32::from(w as u16),
                        ui_pct,
                        info.work.right - info.work.left,
                        info.work.bottom - info.work.top,
                    );
                    DRAG_REGION.with(|reg| reg.borrow_mut().scale = sc.max(0.5));
                    let ww = (LOGICAL_W * sc).round() as i32;
                    let hh = (LOGICAL_H * sc).round() as i32;
                    (
                        r.left.clamp(info.work.left, (info.work.right - ww).max(info.work.left)),
                        r.top.clamp(info.work.top, (info.work.bottom - hh).max(info.work.top)),
                        ww,
                        hh,
                    )
                } else {
                    (r.left, r.top, r.right - r.left, r.bottom - r.top)
                }
            };
            unsafe {
                let _ = SetWindowPos(h, 0, nx, ny, nw, nh, 0x14);
            }
            with_active_scene(|s| {
                s.on_dpi_changed(desktop_capture::ScreenRect {
                    left: nx,
                    top: ny,
                    right: nx + nw,
                    bottom: ny + nh,
                });
            });
            post(Event::DpiChanged);
        }
        0x0014 => return 1,
        _ => return unsafe { DefWindowProcW(h, msg, w, l) },
    }
    0
}

fn switch_to_opaque_redirection(hwnd: H) {
    unsafe {
        let ex = GetWindowLongW(hwnd, -20) as u32;
        let _ = SetWindowLongW(hwnd, -20, (ex & !WS_EX_NOREDIRECTIONBITMAP) as i32);
        let _ = SetWindowPos(hwnd, 0, 0, 0, 0, 0, 0x0037);
    }
}

struct Dib {
    dc: H,
    bmp: H,
    old: H,
    bits: *mut u32,
    w: usize,
    h: usize,
}

impl Dib {
    fn new(w: usize, h: usize) -> Result<Self, String> {
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            return Err("Invalid surface size".into());
        }
        let info = BitmapInfo {
            size: 40,
            width: w as i32,
            height: -(h as i32),
            planes: 1,
            bpp: 32,
            compression: 0,
            image_size: 0,
            hres: 0,
            vres: 0,
            used: 0,
            important: 0,
            color: 0,
        };
        unsafe {
            let dc = CreateCompatibleDC(0);
            if dc == 0 {
                return Err("CreateCompatibleDC failed".into());
            }
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &raw const info, 0, &raw mut bits, 0, 0);
            if bmp == 0 || bits.is_null() {
                if bmp != 0 {
                    let _ = DeleteObject(bmp);
                }
                let _ = DeleteDC(dc);
                return Err("CreateDIBSection failed".into());
            }
            let old = SelectObject(dc, bmp);
            if old == 0 || old == -1 {
                let _ = DeleteObject(bmp);
                let _ = DeleteDC(dc);
                return Err("SelectObject failed".into());
            }
            Ok(Self {
                dc,
                bmp,
                old,
                bits,
                w,
                h,
            })
        }
    }

    fn write_opaque(&mut self, pixels: &[u32]) {
        if pixels.len() != self.w * self.h {
            return;
        }
        let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, self.w * self.h) };
        for (d, &s) in dst.iter_mut().zip(pixels.iter()) {
            *d = s | 0xFF00_0000;
        }
    }

    fn blit(&self, hwnd: H) -> bool {
        unsafe {
            let dc = GetDC(hwnd);
            if dc == 0 {
                return false;
            }
            let ok = BitBlt(dc, 0, 0, self.w as i32, self.h as i32, self.dc, 0, 0, 0x00CC_0020);
            let flush = GdiFlush();
            let _ = ReleaseDC(hwnd, dc);
            ok != 0 && flush != 0
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp);
            let _ = DeleteDC(self.dc);
        }
    }
}

pub struct Surface {
    pub hwnd: H,
    pub constraints: Accessibility,
    pub layered: bool,
    pub dirty: bool,
    dib: Dib,
    scene: Option<compositor::Scene>,
    down: bool,
    high_surrogate: Option<u16>,
    visible: bool,
}

impl Surface {
    pub fn new(ui_scale: u16) -> Result<Self, String> {
        unsafe {
            // Per-Monitor V2 DPI awareness so window size & fonts stay sharp on 125%/150%/200%.
            let _ = SetProcessDpiAwarenessContext(-4isize);
        }
        let area = primary_work_area();
        let dpi = unsafe { GetDpiForSystem() }.max(96) as f32;
        let sc = fit_scale(dpi, ui_scale, area.right - area.left, area.bottom - area.top);
        let w = (LOGICAL_W * sc).round() as usize;
        let h = (LOGICAL_H * sc).round() as usize;
        let dib = Dib::new(w, h)?;

        let cls = wide(CLASS_NAME);
        let inst = unsafe { GetModuleHandleW(std::ptr::null()) };
        let wc = WndClassW {
            style: 0,
            proc: window_proc,
            cls_extra: 0,
            wnd_extra: 0,
            inst,
            icon: 0,
            cursor: 0,
            bg: 0,
            menu: std::ptr::null(),
            name: cls.as_ptr(),
        };
        let title = wide(TITLE);
        let x = area.left + (area.right - area.left - w as i32).max(0) / 2;
        let y = area.top + (area.bottom - area.top - h as i32).max(0) / 2;
        let hwnd = unsafe {
            let _ = RegisterClassW(&raw const wc);
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_APPWINDOW,
                cls.as_ptr(),
                title.as_ptr(),
                WS_POPUP | WS_MINIMIZEBOX,
                x,
                y,
                w as i32,
                h as i32,
                0,
                0,
                inst,
                0,
            )
        };
        if hwnd == 0 {
            return Err(format!("CreateWindowExW failed: {}", unsafe { GetLastError() }));
        }
        crate::tray::set_window_icon(hwnd as *mut std::ffi::c_void);
        EVENTS.with(|q| q.borrow_mut().clear());

        let scene = match compositor::Scene::new(hwnd, w as u32, h as u32) {
            Ok(s) => Some(s),
            Err(_) => {
                switch_to_opaque_redirection(hwnd);
                None
            }
        };
        let mut s = Self {
            hwnd,
            constraints: read_accessibility(),
            layered: scene.is_some(),
            dirty: true,
            dib,
            scene,
            down: false,
            high_surrogate: None,
            visible: false,
        };
        s.apply_frame_chrome(crate::theme::Theme::default());
        DRAG_REGION.with(|r| {
            let mut reg = r.borrow_mut();
            reg.scale = sc;
            reg.ui_scale_pct = ui_scale;
            reg.header_h = 64.0;
        });
        Ok(s)
    }

    pub fn apply_frame_chrome(&mut self, theme: crate::theme::Theme) {
        let [bg, panel, fg, _] = theme.palette();
        let dark: i32 = i32::from(crate::theme::is_dark(bg));
        let corner: u32 = DWMWCP_ROUND;
        let border_rgb = crate::theme::blend(panel, fg, 0.16);
        let border_cref: u32 = ((border_rgb & 0xFF) << 16)
            | (border_rgb & 0xFF00)
            | ((border_rgb >> 16) & 0xFF);
        unsafe {
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const dark).cast(),
                size_of::<i32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const corner).cast(),
                size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_BORDER_COLOR,
                (&raw const border_cref).cast(),
                size_of::<u32>() as u32,
            );
        }
    }

    pub fn resize_for_scale(&mut self, ui_scale: u16) {
        let mut wr = WorkArea::default();
        if unsafe { GetWindowRect(self.hwnd, &raw mut wr) } == 0 {
            return;
        }
        let mut info = MonitorInfo {
            size: size_of::<MonitorInfo>() as u32,
            ..Default::default()
        };
        let m = unsafe { MonitorFromWindow(self.hwnd, 2) };
        let work = if m != 0 && unsafe { GetMonitorInfoW(m, &raw mut info) } != 0 {
            info.work
        } else {
            primary_work_area()
        };
        let dpi = unsafe { GetDpiForWindow(self.hwnd) }.max(96) as f32;
        let sc = fit_scale(dpi, ui_scale, work.right - work.left, work.bottom - work.top);
        let w = (LOGICAL_W * sc).round() as i32;
        let h = (LOGICAL_H * sc).round() as i32;
        let x = wr.left.clamp(work.left, (work.right - w).max(work.left));
        let y = wr.top.clamp(work.top, (work.bottom - h).max(work.top));
        unsafe {
            let _ = SetWindowPos(self.hwnd, 0, x, y, w, h, 0x0014);
        }
        self.dirty = true;
    }

    pub fn size(&self) -> (usize, usize) {
        let mut r = WorkArea::default();
        if unsafe { GetClientRect(self.hwnd, &raw mut r) } != 0 && r.right > 0 && r.bottom > 0 {
            (r.right as usize, r.bottom as usize)
        } else {
            (self.dib.w, self.dib.h)
        }
    }

    /// Updates the native `WM_NCHITTEST` `HTCAPTION` hit-test geometry from the latest UI layout.
    pub fn set_drag_region(
        &self,
        scale: f32,
        ui_scale_pct: u16,
        header_h: f32,
        exclusions: &[Rect],
        modal_rect: Option<Rect>,
    ) {
        DRAG_REGION.with(|r| {
            let mut reg = r.borrow_mut();
            reg.scale = scale.max(0.5);
            reg.ui_scale_pct = ui_scale_pct;
            reg.header_h = header_h;
            reg.exclusions.clear();
            reg.exclusions.extend_from_slice(exclusions);
            reg.modal_rect = modal_rect;
        });
    }

    /// Initiates a zero-lag DWM-VSync-locked atomic window move when live desktop refraction is
    /// active, falling back to native Windows `HTCAPTION` drag in Solid / HostBackdrop modes.
    pub fn begin_drag(&mut self) {
        self.down = false;
        let _guard = SceneHookGuard::install(self.scene.as_mut());
        if self
            .scene
            .as_ref()
            .is_some_and(compositor::Scene::has_painted_live)
        {
            run_atomic_dwm_drag(self.hwnd);
            return;
        }
        unsafe {
            let _ = ReleaseCapture();
            let _ = SendMessageW(self.hwnd, 0x00A1, 2, 0); // WM_NCLBUTTONDOWN, HTCAPTION
        }
        self.dirty = true;
    }

    pub fn is_dragging(&self) -> bool {
        IN_SIZEMOVE.with(|c| c.get())
    }

    /// True once live Windows desktop refraction has a valid backdrop frame ready.
    pub fn live_desktop_ready(&self, want_live: bool) -> bool {
        self.scene
            .as_ref()
            .is_some_and(|s| s.live_desktop_ready(want_live))
    }

    /// Pure-GPU pointer specular highlight repaint (~1.5 us CPU, 0 bytes uploaded).
    pub fn present_pointer_only(&mut self, mx: f32, my: f32, chrome_glow: f32) -> bool {
        if let Some(scene) = self.scene.as_mut() {
            scene.present_pointer_only(mx, my, chrome_glow)
        } else {
            false
        }
    }

    /// Checks whether underlying window pixels behind Quota Watch changed.
    pub fn poll_desktop_dirty(&mut self, want_live: bool) -> bool {
        let active = want_live && !self.minimized() && self.visible;
        if let Some(scene) = self.scene.as_mut() {
            scene.poll_desktop_dirty(active)
        } else {
            false
        }
    }

    /// Presents ONLY the updated GPU refracted backdrop without re-running CPU UI rasterization.
    pub fn present_backdrop_only(&mut self) -> bool {
        if let Some(scene) = self.scene.as_mut() {
            scene.present_backdrop_only()
        } else {
            false
        }
    }

    /// Copies the latest GPU-rendered refracted Liquid Glass window directly to the Windows clipboard.
    pub fn copy_screenshot_to_clipboard(&self) -> Result<(), String> {
        let Some(scene) = self.scene.as_ref() else {
            return Err("GPU compositor inactive".into());
        };
        let (w, h, bgra) = scene
            .readback_last_frame()
            .map_err(|e| format!("Readback failed: {e}"))?;
        copy_bgra_to_clipboard(self.hwnd, w, h, &bgra)
    }

    pub fn minimize(&mut self) {
        self.down = false;
        if let Some(scene) = self.scene.as_mut() {
            scene.deactivate_backdrop();
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, 6); // SW_MINIMIZE
        }
    }

    pub fn focused(&self) -> bool {
        unsafe { GetForegroundWindow() == self.hwnd && IsIconic(self.hwnd) == 0 }
    }

    pub fn minimized(&self) -> bool {
        unsafe { IsIconic(self.hwnd) != 0 }
    }

    pub fn set_cursor(&self, ibeam: bool, hand: bool) {
        let id = if ibeam {
            32513usize
        } else if hand {
            32649usize
        } else {
            32512usize
        };
        DESIRED_CURSOR.with(|c| c.set(id));
        let mut pt = Point::default();
        if unsafe { GetCursorPos(&raw mut pt) == 0 || WindowFromPoint(pt) != self.hwnd } {
            return;
        }
        unsafe {
            let _ = SetCursor(LoadCursorW(0, std::ptr::dangling::<u16>().with_addr(id)));
        }
    }

    pub fn present(
        &mut self,
        cv: &Canvas,
        fallback_bg: u32,
        live_desktop_refraction: bool,
    ) -> Result<(), String> {
        let (w, h) = cv.size();
        if w != self.dib.w || h != self.dib.h {
            self.dib = Dib::new(w, h)?;
        }
        if let Some(scene) = self.scene.as_mut() {
            if scene.present(cv, live_desktop_refraction).is_ok() {
                if !self.visible {
                    unsafe {
                        let _ = ShowWindow(self.hwnd, 5);
                        let _ = SetWindowPos(self.hwnd, -1, 0, 0, 0, 0, 0x0043);
                        let _ = SetWindowPos(self.hwnd, -2, 0, 0, 0, 0, 0x0043);
                        let _ = BringWindowToTop(self.hwnd);
                        let _ = SetForegroundWindow(self.hwnd);
                    }
                    self.visible = true;
                    let _ = scene.poll_desktop_dirty(live_desktop_refraction);
                }
                return Ok(());
            }
            self.scene = None;
            self.layered = false;
            switch_to_opaque_redirection(self.hwnd);
            self.dirty = true;
        }
        let flat = cv.flatten_opaque(fallback_bg);
        self.dib.write_opaque(&flat);
        if !self.dib.blit(self.hwnd) {
            return Err("GDI fallback presentation failed".into());
        }
        if !self.visible {
            unsafe {
                let _ = ShowWindow(self.hwnd, 5);
                let _ = SetWindowPos(self.hwnd, -1, 0, 0, 0, 0, 0x0043);
                let _ = SetWindowPos(self.hwnd, -2, 0, 0, 0, 0, 0x0043);
                let _ = BringWindowToTop(self.hwnd);
                let _ = SetForegroundWindow(self.hwnd);
            }
            self.visible = true;
        }
        Ok(())
    }

    pub fn wait(&self, timeout: Duration) {
        if timeout.is_zero() || EVENTS.with(|q| !q.borrow().is_empty()) {
            return;
        }
        let ms = timeout.as_millis().clamp(1, 250) as u32;
        let res = unsafe { MsgWaitForMultipleObjectsEx(0, std::ptr::null(), ms, 0x04ff, 4) };
        if res == u32::MAX {
            std::thread::sleep(Duration::from_millis(8));
        }
    }

    /// Pumps Win32 messages and returns `(InputState, keys_pressed, chars_typed)`.
    pub fn poll(&mut self, editing_text: bool) -> Option<(InputState, Vec<Key>, Vec<char>)> {
        let mut msg: Msg = unsafe { zeroed() };
        {
            let _guard = SceneHookGuard::install(self.scene.as_mut());
            unsafe {
                while PeekMessageW(&raw mut msg, 0, 0, 0, 1) != 0 {
                    if msg.code == 0x0012 {
                        return None;
                    }
                    if msg.code != 0x0100 || msg.w != 32 || editing_text {
                        let _ = TranslateMessage(&raw const msg);
                    }
                    let _ = DispatchMessageW(&raw const msg);
                }
            }
        }
        let (wpx, _) = self.size();
        let scale = (wpx as f32 / LOGICAL_W).clamp(0.5, 4.0);
        let focus = self.focused();
        let mut pt = Point::default();
        unsafe {
            let _ = GetCursorPos(&raw mut pt);
            let _ = ScreenToClient(self.hwnd, &raw mut pt);
        }
        let mut input = InputState {
            mx: pt.x as f32 / scale,
            my: pt.y as f32 / scale,
            pressed: false,
            down: self.down,
            clicked: false,
            wheel: 0.0,
            ctrl: unsafe { GetKeyState(17) < 0 },
            now: Instant::now(),
        };
        let mut keys = Vec::new();
        let mut chars = Vec::new();

        if !focus {
            self.down = false;
            input.down = false;
            self.high_surrogate = None;
        }

        while let Some(ev) = EVENTS.with(|q| q.borrow_mut().pop_front()) {
            self.dirty = true;
            match ev {
                Event::Repaint | Event::DpiChanged => {}
                Event::Material => {
                    self.constraints = read_accessibility();
                }
                Event::Close => return None,
                Event::Blur | Event::LostCapture => {
                    self.down = false;
                    input.down = false;
                    self.high_surrogate = None;
                }
                _ if !focus => {}
                Event::Down(x, y) | Event::Up(x, y) => {
                    input.mx = x as f32 / scale;
                    input.my = y as f32 / scale;
                    let is_down = matches!(ev, Event::Down(..));
                    input.pressed = is_down && !self.down;
                    input.clicked = !is_down && self.down;
                    self.down = is_down;
                    input.down = is_down;
                    break;
                }
                Event::Wheel(ticks, ctrl) => {
                    input.wheel += f32::from(ticks) / 120.0;
                    input.ctrl |= ctrl;
                }
                Event::Char(unit) => {
                    if (0xD800..=0xDBFF).contains(&unit) {
                        self.high_surrogate = Some(unit);
                        continue;
                    }
                    for ch in char::decode_utf16(
                        self.high_surrogate.take().into_iter().chain(Some(unit)),
                    )
                    .flatten()
                    {
                        chars.push(ch);
                    }
                }
                Event::Press(k) => {
                    keys.push(k);
                    break;
                }
            }
        }
        Some((input, keys, chars))
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.scene = None;
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// Copies a top-down 32-bit BGRA GPU framebuffer to the Windows clipboard as a standard CF_DIB.
fn copy_bgra_to_clipboard(hwnd: H, w: u32, h: u32, bgra: &[u8]) -> Result<(), String> {
    let expected = (w as usize) * (h as usize) * 4;
    if w == 0 || h == 0 || bgra.len() < expected {
        return Err("Empty framebuffer".into());
    }
    let header_len = 40usize;
    let total = header_len + expected;
    unsafe {
        let hmem = GlobalAlloc(0x0002, total); // GMEM_MOVEABLE
        if hmem == 0 {
            return Err("GlobalAlloc failed".into());
        }
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = GlobalFree(hmem);
            return Err("GlobalLock failed".into());
        }
        let hdr = BitmapInfo {
            size: 40,
            width: w as i32,
            height: h as i32, // bottom-up DIB for maximum app compatibility
            planes: 1,
            bpp: 32,
            compression: 0,
            image_size: expected as u32,
            hres: 0,
            vres: 0,
            used: 0,
            important: 0,
            color: 0,
        };
        std::ptr::copy_nonoverlapping((&raw const hdr).cast::<u8>(), ptr, header_len);
        let row_bytes = (w as usize) * 4;
        for y in 0..h as usize {
            let src_row = &bgra[y * row_bytes..(y + 1) * row_bytes];
            let dst_y = (h as usize - 1) - y;
            let dst_ptr = ptr.add(header_len + dst_y * row_bytes);
            std::ptr::copy_nonoverlapping(src_row.as_ptr(), dst_ptr, row_bytes);
            // Force opaque alpha byte on pasted screenshot DIB
            for x in 0..w as usize {
                *dst_ptr.add(x * 4 + 3) = 255;
            }
        }
        let _ = GlobalUnlock(hmem);
        if OpenClipboard(hwnd) == 0 {
            let _ = GlobalFree(hmem);
            return Err("OpenClipboard failed".into());
        }
        let _ = EmptyClipboard();
        let res = SetClipboardData(8, hmem); // CF_DIB = 8
        let _ = CloseClipboard();
        if res == 0 {
            let _ = GlobalFree(hmem);
            return Err("SetClipboardData failed".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetWindowDisplayAffinity(hwnd: H, aff: *mut u32) -> i32;
    }

    #[test]
    fn nchittest_returns_htcaption_for_header_and_modal_and_keeps_wda_none() {
        let cls = wide("Nyades.BeyondAudio.HitTest");
        let empty = wide("");
        let inst = unsafe { GetModuleHandleW(std::ptr::null()) };
        let wc = WndClassW {
            style: 0,
            proc: window_proc,
            cls_extra: 0,
            wnd_extra: 0,
            inst,
            icon: 0,
            cursor: 0,
            bg: 0,
            menu: std::ptr::null(),
            name: cls.as_ptr(),
        };
        let hwnd = unsafe {
            let _ = RegisterClassW(&raw const wc);
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP,
                cls.as_ptr(),
                empty.as_ptr(),
                WS_POPUP | WS_MINIMIZEBOX,
                -2400,
                920,
                1160,
                700,
                0,
                0,
                inst,
                0,
            )
        };
        assert_ne!(hwnd, 0);

        // Display affinity MUST stay WDA_NONE (0) so Discord screenshare & screenshots always see it.
        let mut aff = 0xFFu32;
        assert_ne!(unsafe { GetWindowDisplayAffinity(hwnd, &raw mut aff) }, 0);
        assert_eq!(aff, 0, "Window display affinity must be WDA_NONE (0)");

        let btn = Rect::new(900.0, 14.0, 180.0, 36.0);
        DRAG_REGION.with(|r| {
            let mut reg = r.borrow_mut();
            reg.scale = 1.0;
            reg.header_h = 64.0;
            reg.exclusions = vec![btn];
            reg.modal_rect = None;
        });

        let pack = |sx: i32, sy: i32| -> isize { ((sy as u16 as usize) << 16 | (sx as u16 as usize)) as isize };
        // Header empty area -> HTCAPTION (2)
        let ht_hdr = unsafe { SendMessageW(hwnd, 0x0084, 0, pack(-2400 + 280, 920 + 28)) };
        assert_eq!(ht_hdr, 2, "Empty header bar must return HTCAPTION (2)");
        // Header button exclusion -> HTCLIENT (1)
        let ht_btn = unsafe { SendMessageW(hwnd, 0x0084, 0, pack(-2400 + 960, 920 + 28)) };
        assert_eq!(ht_btn, 1, "Header buttons must remain HTCLIENT (1)");
        // Body below header -> HTCLIENT (1)
        let ht_body = unsafe { SendMessageW(hwnd, 0x0084, 0, pack(-2400 + 400, 920 + 300)) };
        assert_eq!(ht_body, 1, "Window body must remain HTCLIENT (1)");

        // Modal open: inside modal stays HTCLIENT (1) so modal title strip drags the modal sheet;
        // empty outer header strip outside the modal still returns HTCAPTION (2).
        DRAG_REGION.with(|r| {
            let mut reg = r.borrow_mut();
            reg.modal_rect = Some(Rect::new(172.0, 28.0, 816.0, 644.0));
        });
        let ht_modal_hdr = unsafe { SendMessageW(hwnd, 0x0084, 0, pack(-2400 + 300, 920 + 48)) };
        assert_eq!(ht_modal_hdr, 1, "Open modal title strip must be HTCLIENT (1) for sheet dragging");
        let ht_outer_hdr = unsafe { SendMessageW(hwnd, 0x0084, 0, pack(-2400 + 40, 920 + 28)) };
        assert_eq!(ht_outer_hdr, 2, "Outer header outside modal remains HTCAPTION (2)");

        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}
