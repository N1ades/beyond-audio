//! Instant (< 25 ms) Apple Liquid Glass 2026 system tray right-click menu (`--menu-child`).
//! Uses Windows 11 hardware DWM Acrylic (`DWMSBT_TRANSIENTWINDOW`) + per-pixel premultiplied alpha
//! Liquid Glass shading, live override mode switches, and bulletproof outside-click dismissal.

use crate::canvas::{Accessibility, Canvas, Font, Rect};
use crate::config::OverrideMode;
use crate::native;
use crate::startup;
use crate::theme::{self, Theme};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::mem::zeroed;
use std::time::{Duration, Instant};

pub const WIDTH: u32 = 276;
pub const HEIGHT: u32 = 288;
pub const TITLE: &str = "Beyond Audio — Tray";
pub const STARTUP_CHANGED: u8 = b'S';

const CLASS_NAME: &str = "Nyades.BeyondAudio.TrayMenu";
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWA_BORDER_COLOR: u32 = 34;
const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
const DWMWCP_ROUND: u32 = 2;
const DWMSBT_NONE: u32 = 1;
const DWMSBT_TRANSIENTWINDOW: u32 = 3;
const ROW_COUNT: usize = 6;

#[repr(i32)]
pub enum Action {
    Dismiss = 0,
    Open = 10,
    Quit = 11,
    ModeAuto = 12,
    ModeForceOn = 13,
    ModeForceOff = 14,
}

type H = isize;

#[repr(C)]
#[derive(Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Default)]
struct WinRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct Margins {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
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
    fn DwmExtendFrameIntoClientArea(hwnd: H, margins: *const Margins) -> i32;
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
    fn SetForegroundWindow(hwnd: H) -> i32;
    fn GetForegroundWindow() -> H;
    fn BringWindowToTop(hwnd: H) -> i32;
    fn SetActiveWindow(hwnd: H) -> H;
    fn GetWindowRect(hwnd: H, r: *mut WinRect) -> i32;
    fn GetCursorPos(pt: *mut Point) -> i32;
    fn GetAsyncKeyState(vkey: i32) -> i16;
    fn PeekMessageW(msg: *mut Msg, hwnd: H, low: u32, high: u32, how: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn MsgWaitForMultipleObjectsEx(n: u32, p: *const H, ms: u32, mask: u32, flags: u32) -> u32;
    fn GetDC(hwnd: H) -> H;
    fn ReleaseDC(hwnd: H, dc: H) -> i32;
    fn SetCursor(cursor: H) -> H;
    fn LoadCursorW(inst: H, name: *const u16) -> H;
    fn SetProcessDpiAwarenessContext(ctx: isize) -> i32;
}

#[derive(Clone, Copy)]
enum MenuEvent {
    Move(i32, i32),
    Down(i32, i32),
    Up(i32, i32),
    Key(usize),
    Deactivate,
    Close,
    Repaint,
}

thread_local! {
    static MENU_EVENTS: RefCell<VecDeque<MenuEvent>> = const { RefCell::new(VecDeque::new()) };
    static MENU_CURSOR: Cell<usize> = const { Cell::new(32512) };
}

fn push(ev: MenuEvent) {
    MENU_EVENTS.with(|q| q.borrow_mut().push_back(ev));
}

unsafe extern "system" fn menu_proc(hwnd: H, msg: u32, w: usize, l: isize) -> isize {
    let x = i32::from(l as i16);
    let y = i32::from((l >> 16) as i16);
    match msg {
        0x0006 if (w & 0xFFFF) == 0 => push(MenuEvent::Deactivate),
        0x0008 | 0x001F => push(MenuEvent::Deactivate),
        0x0010 => push(MenuEvent::Close),
        0x000F => {
            push(MenuEvent::Repaint);
            return unsafe { DefWindowProcW(hwnd, msg, w, l) };
        }
        0x0020 => {
            if (l & 0xFFFF) == 1 {
                let id = MENU_CURSOR.with(Cell::get);
                unsafe {
                    let _ = SetCursor(LoadCursorW(0, std::ptr::dangling::<u16>().with_addr(id)));
                }
                return 1;
            }
            return unsafe { DefWindowProcW(hwnd, msg, w, l) };
        }
        0x0200 => push(MenuEvent::Move(x, y)),
        0x0201 => push(MenuEvent::Down(x, y)),
        0x0202 => push(MenuEvent::Up(x, y)),
        0x0100 => push(MenuEvent::Key(w)),
        0x0014 => return 1,
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
    0
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn run_child() -> Result<Action, String> {
    let mut words = [[0u8; 4]; 6];
    std::io::stdin()
        .read_exact(words.as_flattened_mut())
        .map_err(|e| e.to_string())?;
    let [pid, x, y, dpi, override_u32, badge_len] = words.map(u32::from_le_bytes);
    let mut badge_buf = vec![0u8; (badge_len as usize).min(64)];
    if !badge_buf.is_empty() {
        std::io::stdin()
            .read_exact(&mut badge_buf)
            .map_err(|e| e.to_string())?;
    }
    let badge = String::from_utf8(badge_buf).unwrap_or_default();
    let parent = startup::ProcessWatch::for_pid(pid).map_err(|e| e.to_string())?;
    let settings = crate::config::Settings::load();
    run(
        settings.theme,
        [x as i32, y as i32],
        dpi.clamp(48, 384) as f32 / 96.0,
        OverrideMode::from_u8(override_u32 as u8),
        &badge,
        &parent,
    )
}

fn row_rect(idx: usize) -> Rect {
    let y = match idx {
        0 => 54.0,
        1 => 96.0,
        2 => 132.0,
        3 => 168.0,
        4 => 210.0,
        _ => 246.0,
    };
    Rect::new(8.0, y, WIDTH as f32 - 16.0, 34.0)
}

fn hit_row(x: f32, y: f32) -> Option<usize> {
    (0..ROW_COUNT).find(|&i| row_rect(i).contains(x, y))
}

#[inline]
fn premul_bgra(rgb: u32, a: u8) -> u32 {
    let alpha = u32::from(a);
    let r = (((rgb >> 16) & 0xFF) * alpha + 127) / 255;
    let g = (((rgb >> 8) & 0xFF) * alpha + 127) / 255;
    let b = ((rgb & 0xFF) * alpha + 127) / 255;
    (alpha << 24) | (r << 16) | (g << 8) | b
}

#[inline]
fn over_premul(dst: u32, src_rgb: u32, src_a: u8) -> u32 {
    if src_a == 0 {
        return dst;
    }
    if src_a == 255 {
        return 0xFF00_0000 | (src_rgb & 0x00FF_FFFF);
    }
    let sa = u32::from(src_a);
    let inv = 255 - sa;
    let da = (dst >> 24) & 0xFF;
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;
    let sr = (((src_rgb >> 16) & 0xFF) * sa + 127) / 255;
    let sg = (((src_rgb >> 8) & 0xFF) * sa + 127) / 255;
    let sb = ((src_rgb & 0xFF) * sa + 127) / 255;
    let oa = sa + (da * inv + 127) / 255;
    let or = (sr + (dr * inv + 127) / 255).min(oa);
    let og = (sg + (dg * inv + 127) / 255).min(oa);
    let ob = (sb + (db * inv + 127) / 255).min(oa);
    (oa << 24) | (or << 16) | (og << 8) | ob
}

fn draw_mini_visor(cv: &mut Canvas, x: f32, y: f32, accent: u32, ok: u32) {
    let tile = Rect::new(x, y, 20.0, 20.0);
    cv.rounded_ink(tile, 6.0, 0x10_1420, 255);
    cv.ring_alpha(tile, 6.0, 1.0, accent, 210);
    let visor = Rect::new(x + 3.0, y + 6.0, 14.0, 7.5);
    cv.rounded_ink(visor, 3.5, ok, 240);
    cv.rounded_ink(Rect::new(x + 8.0, y + 11.5, 4.0, 2.5), 1.0, 0x10_1420, 255);
}

#[allow(clippy::too_many_arguments)]
fn render_menu_premultiplied(
    cv: &mut Canvas,
    theme: Theme,
    acc: Accessibility,
    w: u32,
    h: u32,
    scale: f32,
    override_mode: OverrideMode,
    badge: &str,
    startup_on: bool,
    choice: Option<usize>,
    pill_y: f32,
    pill_vel: f32,
    pill_vis: f32,
    pill_press: f32,
    pill_quit: f32,
    toggle_t: f32,
    out: &mut [u32],
) {
    let [bg, panel, fg, accent, _sidebar, raised, edge, _family] = theme.resolved_colors();
    let dark = theme::is_dark(bg);
    let solid = theme.reduce_transparency || acc.solid || acc.high_contrast;
    let custom_border = theme.has_custom_border();
    let muted = theme::blend(fg, panel, if dark { 0.28 } else { 0.36 });
    let line_col = if custom_border {
        theme::blend(panel, edge, 0.58)
    } else {
        theme::blend(panel, fg, if dark { 0.18 } else { 0.15 })
    };
    let ok_col = if dark { 0x34_d399 } else { 0x0f_9d58 };
    let warn_col = if dark { 0xfb_bf24 } else { 0xb4_5309 };
    let err_col = if dark { 0xf8_7171 } else { 0xdc_2626 };

    cv.begin(w, h, scale, 0);
    cv.begin_ink_layer(true);

    let outer = Rect::new(0.5, 0.5, WIDTH as f32 - 1.0, HEIGHT as f32 - 1.0);
    let rim_col = if custom_border {
        edge
    } else if dark {
        theme::blend(0xff_ffff, accent, 0.24)
    } else {
        theme::blend(0xff_ffff, edge, 0.45)
    };
    cv.ring_alpha(outer, 10.0, 1.25, rim_col, if dark { 125 } else { 150 });
    cv.fill_ink(
        Rect::new(14.0, 1.0, WIDTH as f32 - 28.0, 1.2),
        0xff_ffff,
        if dark { 90 } else { 145 },
    );

    draw_mini_visor(cv, 14.0, 14.0, accent, ok_col);
    cv.text(Font::Semibold, 14.0, 40.0, 14.5, fg, "Beyond Audio");
    let pill_txt = if badge.is_empty() { "Ready" } else { badge };
    let pw = (cv.measure(Font::Semibold, 11.0, pill_txt) + 16.0).clamp(52.0, 112.0);
    let pr = Rect::new(WIDTH as f32 - 12.0 - pw, 13.0, pw, 22.0);
    cv.rounded_ink(pr, 11.0, raised, if solid { 255 } else { 155 });
    cv.ring_alpha(pr, 11.0, 1.0, rim_col, if dark { 95 } else { 120 });
    cv.text_clip(Font::Semibold, 11.0, pr, fg, pill_txt, true);

    cv.fill_ink(Rect::new(14.0, 47.0, WIDTH as f32 - 28.0, 1.0), line_col, 140);
    cv.fill_ink(Rect::new(14.0, 91.0, WIDTH as f32 - 28.0, 1.0), line_col, 110);
    cv.fill_ink(Rect::new(14.0, 205.0, WIDTH as f32 - 28.0, 1.0), line_col, 120);

    if pill_vis > 0.01 {
        let stretch_y = (pill_vel.abs() * 0.008).min(6.0);
        let pill_r = Rect::new(
            8.0,
            pill_y - stretch_y * 0.5,
            WIDTH as f32 - 16.0,
            34.0 + stretch_y,
        )
        .inflate(-0.9 * pill_press + 0.25 * pill_vis * (1.0 - pill_press));
        let normal_tint = theme::blend(raised, accent, if dark { 0.30 } else { 0.20 });
        let quit_tint = theme::blend(raised, err_col, if dark { 0.44 } else { 0.28 });
        let tint = theme::blend(normal_tint, quit_tint, pill_quit);
        let fill_a = if solid {
            ((225.0 + 30.0 * pill_press) * pill_vis).min(255.0) as u8
        } else {
            ((148.0 + 42.0 * pill_press) * pill_vis).min(255.0) as u8
        };
        cv.rounded_ink(pill_r, 10.0, tint, fill_a);
        let pill_rim = theme::blend(rim_col, err_col, pill_quit);
        cv.ring_alpha(pill_r, 10.0, 1.05, pill_rim, (145.0 * pill_vis) as u8);
    }

    let items = [
        "Open Beyond Audio",
        "Auto (Proximity Sensor)",
        "Force Audio On",
        "Force Audio Off",
        "Start with Windows",
        "Quit Beyond Audio",
    ];
    for (i, label) in items.iter().enumerate() {
        let r = row_rect(i);
        let active = choice == Some(i);
        let is_quit = i == 5;
        let selected_mode = match i {
            1 => override_mode == OverrideMode::Auto,
            2 => override_mode == OverrideMode::ForceOn,
            3 => override_mode == OverrideMode::ForceOff,
            _ => false,
        };
        let col = if is_quit && active {
            err_col
        } else if is_quit {
            theme::blend(err_col, fg, 0.35)
        } else if active || selected_mode {
            fg
        } else {
            muted
        };

        // Left status indicator dot / icon
        let ix = r.x + 14.0;
        let iy = r.y + r.h * 0.5;
        match i {
            0 => {
                cv.ring_alpha(Rect::new(ix - 5.0, iy - 5.0, 10.0, 10.0), 3.0, 1.4, accent, 240);
            }
            1..=3 => {
                let c = if selected_mode {
                    if i == 1 { ok_col } else { warn_col }
                } else {
                    muted
                };
                if selected_mode {
                    cv.dot(ix, iy, 4.2, c);
                } else {
                    cv.ring_alpha(Rect::new(ix - 4.0, iy - 4.0, 8.0, 8.0), 4.0, 1.2, c, 190);
                }
            }
            4 => {
                cv.dot(ix, iy, 3.6, if startup_on { accent } else { muted });
            }
            _ => {
                cv.line(ix - 4.0, iy - 4.0, ix + 4.0, iy + 4.0, 1.5, col);
                cv.line(ix + 4.0, iy - 4.0, ix - 4.0, iy + 4.0, 1.5, col);
            }
        }

        cv.text_clip(
            if active || selected_mode {
                Font::Semibold
            } else {
                Font::Regular
            },
            13.0,
            Rect::new(r.x + 28.0, r.y, r.w - 78.0, r.h),
            col,
            label,
            false,
        );

        if i == 4 {
            let sw = Rect::new(r.x + r.w - 44.0, r.y + 7.0, 36.0, 20.0);
            let off_bg = theme::blend(raised, fg, 0.22);
            let track_col = theme::blend(off_bg, accent, toggle_t.clamp(0.0, 1.0));
            cv.rounded_ink(sw, 10.0, track_col, 245);
            let kx = sw.x + 10.0 + 16.0 * toggle_t.clamp(0.0, 1.0);
            cv.dot(kx, sw.y + 10.0, 7.2, 0xff_ffff);
        } else if selected_mode {
            cv.text_right(
                Font::Semibold,
                11.0,
                r.x + r.w - 10.0,
                r.y + 9.5,
                if i == 1 { ok_col } else { warn_col },
                "ACTIVE",
            );
        }
    }

    // Composite straight-alpha ink over translucent Acrylic base glass
    let base_rgb = theme::blend(panel, bg, if dark { 0.35 } else { 0.25 });
    let base_a: u8 = if solid {
        255
    } else {
        let user_op = f32::from(theme.background_opacity) / 100.0;
        if dark {
            (132.0 + 115.0 * user_op).clamp(130.0, 250.0) as u8
        } else {
            (172.0 + 80.0 * user_op).clamp(170.0, 252.0) as u8
        }
    };
    let base_px = premul_bgra(base_rgb, base_a);
    for (dst, &src) in out.iter_mut().zip(cv.pixels.iter()) {
        let sa = ((src >> 24) & 0xFF) as u8;
        let rgb = src & 0x00FF_FFFF;
        *dst = over_premul(base_px, rgb, sa);
    }
}

fn run(
    theme: Theme,
    pos: [i32; 2],
    scale: f32,
    override_mode: OverrideMode,
    badge: &str,
    parent: &startup::ProcessWatch,
) -> Result<Action, String> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(-4isize);
    }
    let acc = native::read_accessibility();
    let solid = theme.reduce_transparency || acc.solid || acc.high_contrast;
    let still = theme.reduce_motion || acc.still || acc.high_contrast;
    let w = (WIDTH as f32 * scale).round().max(1.0) as i32;
    let h = (HEIGHT as f32 * scale).round().max(1.0) as i32;

    let inst = unsafe { GetModuleHandleW(std::ptr::null()) };
    let cls = wide(CLASS_NAME);
    let wc = WndClassW {
        style: 0,
        proc: menu_proc,
        cls_extra: 0,
        wnd_extra: 0,
        inst,
        icon: 0,
        cursor: 0,
        bg: 0,
        menu: std::ptr::null(),
        name: cls.as_ptr(),
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }
    let hwnd = unsafe {
        CreateWindowExW(
            0x0008_0088, // WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE? -> use 0x0000_0088 (TOPMOST|TOOLWINDOW)
            cls.as_ptr(),
            wide(TITLE).as_ptr(),
            0x8000_0000, // WS_POPUP
            pos[0],
            pos[1],
            w,
            h,
            0,
            0,
            inst,
            0,
        )
    };
    if hwnd == 0 {
        return Err("Failed to create tray popup window".into());
    }
    struct Guard(H);
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                DestroyWindow(self.0);
            }
        }
    }
    let _guard = Guard(hwnd);

    let [bg, _, _, _, _, _, edge, _] = theme.resolved_colors();
    let dark = theme::is_dark(bg);
    unsafe {
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const round).cast(),
            4,
        );
        let dm = u32::from(dark);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dm).cast(), 4);
        let bgr = ((edge & 0xFF) << 16) | (edge & 0xFF00) | ((edge >> 16) & 0xFF);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, (&raw const bgr).cast(), 4);
        let backdrop = if solid {
            DWMSBT_NONE
        } else {
            DWMSBT_TRANSIENTWINDOW
        };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&raw const backdrop).cast(),
            4,
        );
        let margins = Margins {
            left: -1,
            right: -1,
            top: -1,
            bottom: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        ShowWindow(hwnd, 5);
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
        SetActiveWindow(hwnd);
    }

    let mut cv = Canvas::new()?;
    let dc = unsafe { GetDC(hwnd) };
    let mem_dc = unsafe { CreateCompatibleDC(dc) };
    let bmi = BitmapInfo {
        size: size_of::<BitmapInfo>() as u32,
        width: w,
        height: -h,
        planes: 1,
        bpp: 32,
        compression: 0,
        image_size: (w * h * 4) as u32,
        hres: 0,
        vres: 0,
        used: 0,
        important: 0,
        color: 0,
    };
    let mut bits: *mut u32 = std::ptr::null_mut();
    let bmp = unsafe { CreateDIBSection(mem_dc, &bmi, 0, &mut bits, 0, 0) };
    let old = unsafe { SelectObject(mem_dc, bmp) };

    let mut startup_on = startup::status().unwrap_or(false);
    let mut choice: Option<usize> = None;
    let mut pressed = false;
    let mut pill_y = row_rect(0).y;
    let mut pill_vel = 0.0f32;
    let mut pill_vis = 0.0f32;
    let mut pill_press = 0.0f32;
    let mut pill_quit = 0.0f32;
    let mut toggle_t = if startup_on { 1.0f32 } else { 0.0 };
    let mut last_tick = Instant::now();
    let created_at = Instant::now();
    let mut dirty = true;
    let mut result = Action::Dismiss;

    'main: loop {
        if parent.exited() {
            break;
        }
        let mut msg: Msg = unsafe { zeroed() };
        while unsafe { PeekMessageW(&mut msg, 0, 0, 0, 1) } != 0 {
            if msg.code == 0x0012 {
                break 'main;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let events: Vec<MenuEvent> = MENU_EVENTS.with(|q| q.borrow_mut().drain(..).collect());
        for ev in events {
            match ev {
                MenuEvent::Move(px, py) => {
                    let next = hit_row(px as f32 / scale, py as f32 / scale);
                    if next != choice {
                        choice = next;
                        MENU_CURSOR.with(|c| c.set(if choice.is_some() { 32649 } else { 32512 }));
                        dirty = true;
                    }
                }
                MenuEvent::Down(px, py) => {
                    choice = hit_row(px as f32 / scale, py as f32 / scale);
                    pressed = choice.is_some();
                    dirty = true;
                }
                MenuEvent::Up(px, py) => {
                    let hit = hit_row(px as f32 / scale, py as f32 / scale);
                    let was = pressed;
                    pressed = false;
                    dirty = true;
                    if was && hit == choice && let Some(idx) = hit {
                        match idx {
                            0 => {
                                result = Action::Open;
                                break 'main;
                            }
                            1 => {
                                result = Action::ModeAuto;
                                break 'main;
                            }
                            2 => {
                                result = Action::ModeForceOn;
                                break 'main;
                            }
                            3 => {
                                result = Action::ModeForceOff;
                                break 'main;
                            }
                            4 => {
                                let res = if startup_on {
                                    startup::unregister()
                                } else {
                                    startup::register()
                                };
                                if res.is_ok() {
                                    startup_on = !startup_on;
                                    let _ = std::io::stdout().write_all(&[STARTUP_CHANGED]);
                                    let _ = std::io::stdout().flush();
                                }
                            }
                            _ => {
                                result = Action::Quit;
                                break 'main;
                            }
                        }
                    }
                }
                MenuEvent::Key(vk) => match vk {
                    0x1B => break 'main,
                    0x26 => {
                        choice = Some(choice.map_or(ROW_COUNT - 1, |i| (i + ROW_COUNT - 1) % ROW_COUNT));
                        dirty = true;
                    }
                    0x28 => {
                        choice = Some(choice.map_or(0, |i| (i + 1) % ROW_COUNT));
                        dirty = true;
                    }
                    0x0D | 0x20 => {
                        if let Some(idx) = choice {
                            match idx {
                                0 => { result = Action::Open; break 'main; }
                                1 => { result = Action::ModeAuto; break 'main; }
                                2 => { result = Action::ModeForceOn; break 'main; }
                                3 => { result = Action::ModeForceOff; break 'main; }
                                4 => {
                                    let res = if startup_on { startup::unregister() } else { startup::register() };
                                    if res.is_ok() {
                                        startup_on = !startup_on;
                                        let _ = std::io::stdout().write_all(&[STARTUP_CHANGED]);
                                        let _ = std::io::stdout().flush();
                                    }
                                    dirty = true;
                                }
                                _ => { result = Action::Quit; break 'main; }
                            }
                        }
                    }
                    _ => {}
                },
                MenuEvent::Deactivate | MenuEvent::Close => {
                    if created_at.elapsed() > Duration::from_millis(80) {
                        break 'main;
                    }
                }
                MenuEvent::Repaint => dirty = true,
            }
        }

        // Bulletproof outside-click dismissal
        if created_at.elapsed() > Duration::from_millis(120) {
            let fg = unsafe { GetForegroundWindow() };
            if fg != 0 && fg != hwnd {
                break 'main;
            }
            let lbtn = unsafe { GetAsyncKeyState(0x01) } < 0;
            let rbtn = unsafe { GetAsyncKeyState(0x02) } < 0;
            if lbtn || rbtn {
                let mut wr = WinRect::default();
                let mut pt = Point::default();
                unsafe {
                    GetWindowRect(hwnd, &mut wr);
                    GetCursorPos(&mut pt);
                }
                if pt.x < wr.left || pt.x > wr.right || pt.y < wr.top || pt.y > wr.bottom {
                    break 'main;
                }
            }
        }

        let now = Instant::now();
        let dt = now.saturating_duration_since(last_tick).as_secs_f32().clamp(0.001, 0.032);
        last_tick = now;

        let mut anim = false;
        let vis_t = if choice.is_some() { 1.0 } else { 0.0 };
        let prs_t = if pressed { 1.0 } else { 0.0 };
        let quit_t = if choice == Some(5) { 1.0 } else { 0.0 };
        let tog_tgt = if startup_on { 1.0 } else { 0.0 };
        if still {
            pill_vis = vis_t;
            pill_press = prs_t;
            pill_quit = quit_t;
            toggle_t = tog_tgt;
            if let Some(i) = choice {
                pill_y = row_rect(i).y;
            }
            pill_vel = 0.0;
        } else {
            let step = |cur: &mut f32, tgt: f32, rate: f32| -> bool {
                let d = tgt - *cur;
                if d.abs() < 0.004 {
                    *cur = tgt;
                    false
                } else {
                    *cur += d * (1.0 - (-rate * dt).exp());
                    true
                }
            };
            anim |= step(&mut pill_vis, vis_t, 24.0);
            anim |= step(&mut pill_press, prs_t, 30.0);
            anim |= step(&mut pill_quit, quit_t, 22.0);
            anim |= step(&mut toggle_t, tog_tgt, 24.0);
            if let Some(i) = choice {
                let ty = row_rect(i).y;
                if pill_vis < 0.08 {
                    pill_y = ty;
                    pill_vel = 0.0;
                } else {
                    let acc_y = 360.0 * (ty - pill_y) - 27.0 * pill_vel;
                    pill_vel += acc_y * dt;
                    pill_y += pill_vel * dt;
                    if (ty - pill_y).abs() > 0.15 || pill_vel.abs() > 1.0 {
                        anim = true;
                    } else {
                        pill_y = ty;
                        pill_vel = 0.0;
                    }
                }
            }
        }

        if dirty || anim {
            dirty = false;
            if !bits.is_null() {
                let out = unsafe { std::slice::from_raw_parts_mut(bits, (w * h) as usize) };
                render_menu_premultiplied(
                    &mut cv,
                    theme,
                    acc,
                    w as u32,
                    h as u32,
                    scale,
                    override_mode,
                    badge,
                    startup_on,
                    choice,
                    pill_y,
                    pill_vel,
                    pill_vis,
                    pill_press,
                    pill_quit,
                    toggle_t,
                    out,
                );
                unsafe {
                    GdiFlush();
                    BitBlt(dc, 0, 0, w, h, mem_dc, 0, 0, 0x00CC_0020);
                }
            }
        }

        let wait_ms = if anim { 8 } else { 40 };
        unsafe {
            MsgWaitForMultipleObjectsEx(0, std::ptr::null(), wait_ms, 0x04FF, 0);
        }
    }

    unsafe {
        SelectObject(mem_dc, old);
        DeleteObject(bmp);
        DeleteDC(mem_dc);
        ReleaseDC(hwnd, dc);
    }
    Ok(result)
}
