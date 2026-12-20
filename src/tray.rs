//! Single-instance Windows system tray daemon with dynamic state icons (Worn / Muted / Override),
//! instant Liquid Glass right-click menu child, and on-demand main settings window child.

use crate::config::{OverrideMode, Settings};
use crate::runtime::{Runtime, RuntimeCommand, TrayIconKind};
use crate::{native, popup, startup, ui_pipe};
use std::io::{self, Read, Write};
use std::mem::zeroed;
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, atomic::Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

type H = isize;
const CLASS: &str = "Nyades.BeyondAudio.Tray";
const TRAY: u32 = 0x8001;
const REOPEN: u32 = 0x8003;
const WINDOW_CLOSED: u32 = 0x8004;
const MENU_CLOSED: u32 = 0x8005;
const TRAY_EVENT: u32 = 0x8006;
const RESTORE_ICON: u32 = 0x8007;
const TIP_UPDATED: u32 = 0x8008;
const QUIT_APP: u32 = 0x8009;
static TASKBAR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const SM_CXSMICON: i32 = 49;
const SM_CYSMICON: i32 = 50;

const fn as_id(id: u16) -> *const u16 {
    id as usize as *const u16
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

type Proc = unsafe extern "system" fn(H, u32, usize, isize) -> isize;

#[repr(C)]
struct Class {
    style: u32,
    proc: Proc,
    extra: i32,
    win_extra: i32,
    instance: H,
    icon: H,
    cursor: H,
    background: H,
    menu: *const u16,
    name: *const u16,
}

#[repr(C)]
#[derive(Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct Msg {
    hwnd: H,
    message: u32,
    w: usize,
    l: isize,
    time: u32,
    pt: Point,
    private: u32,
}

#[repr(C)]
struct Icon {
    size: u32,
    window: H,
    id: u32,
    flags: u32,
    callback: u32,
    icon: H,
    tip: [u16; 128],
    state: u32,
    mask: u32,
    info: [u16; 256],
    version: u32,
    title: [u16; 64],
    info_flags: u32,
    guid: [u8; 16],
    balloon: H,
}

#[repr(C)]
struct MonitorInfo {
    size: u32,
    bounds: [i32; 4],
    work: [i32; 4],
    flags: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> H;
    fn GetCurrentThreadId() -> u32;
    fn CreateMutexW(attributes: usize, owner: i32, name: *const u16) -> H;
    fn GetLastError() -> u32;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
}

#[link(name = "imm32")]
unsafe extern "system" {
    fn ImmDisableIME(tid: u32) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(class: *const Class) -> u16;
    fn FindWindowW(class: *const u16, title: *const u16) -> H;
    fn FindWindowExW(parent: H, after: H, class: *const u16, title: *const u16) -> H;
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
        instance: H,
        param: usize,
    ) -> H;
    fn RegisterWindowMessageW(name: *const u16) -> u32;
    fn DefWindowProcW(hwnd: H, msg: u32, w: usize, l: isize) -> isize;
    fn GetMessageW(msg: *mut Msg, win: H, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn PostMessageW(hwnd: H, msg: u32, w: usize, l: isize) -> i32;
    fn SendMessageW(hwnd: H, msg: u32, w: usize, l: isize) -> isize;
    fn PostQuitMessage(exit: i32);
    fn SetForegroundWindow(hwnd: H) -> i32;
    fn BringWindowToTop(hwnd: H) -> i32;
    fn SetWindowPos(hwnd: H, after: H, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
    fn ShowWindow(hwnd: H, how: i32) -> i32;
    fn IsIconic(hwnd: H) -> i32;
    fn ShowWindowAsync(hwnd: H, how: i32) -> i32;
    fn GetWindowThreadProcessId(hwnd: H, pid: *mut u32) -> u32;
    fn DestroyWindow(hwnd: H) -> i32;
    fn LoadImageW(instance: H, name: *const u16, ty: u32, cx: i32, cy: i32, flags: u32) -> H;
    fn GetSystemMetrics(index: i32) -> i32;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn MonitorFromPoint(point: Point, flags: u32) -> H;
    #[allow(clashing_extern_declarations)]
    fn GetMonitorInfoW(monitor: H, info: *mut MonitorInfo) -> i32;
    fn GetDpiForWindow(hwnd: H) -> u32;
    fn AllowSetForegroundWindow(pid: u32) -> i32;
    fn SetProcessDpiAwarenessContext(ctx: isize) -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn Shell_NotifyIconW(action: u32, data: *const Icon) -> i32;
}

pub fn error(message: &str) {
    eprintln!("{message}");
    if let Ok(dir) = crate::config::data_dir() {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("last-error.txt"), message);
    }
}

fn post(hwnd: H, msg: u32, w: usize, l: isize) {
    unsafe {
        PostMessageW(hwnd, msg, w, l);
    }
}

unsafe extern "system" fn window_proc(hwnd: H, msg: u32, w: usize, l: isize) -> isize {
    if msg == TRAY {
        post(hwnd, TRAY_EVENT, w, l);
        return 0;
    }
    if msg >= 0xc000 && msg == TASKBAR.load(Ordering::Relaxed) {
        post(hwnd, RESTORE_ICON, 0, 0);
        return 0;
    }
    if msg == 0x10 || (msg == 0x16 && w != 0) {
        unsafe {
            PostQuitMessage(0);
        }
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn icon_cmd(win: H, icon: H, action: u32, tip: &str) -> bool {
    let mut n: Icon = unsafe { zeroed() };
    n.size = size_of::<Icon>() as u32;
    n.window = win;
    n.id = 1;
    n.icon = icon;
    n.callback = TRAY;
    // NIF_MESSAGE (1) | NIF_ICON (2) | NIF_TIP (4) = 7 on add, 6 (ICON|TIP) on modify
    n.flags = if action == 0 { 7 } else { 6 };
    for (out, ch) in n.tip.iter_mut().take(127).zip(tip.encode_utf16()) {
        *out = ch;
    }
    unsafe { Shell_NotifyIconW(action, &n) != 0 }
}

pub fn run(background: bool) -> Result<(), String> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(-4isize);
    }
    let class = wide(CLASS);
    let mutex = unsafe { CreateMutexW(0, 0, wide("Local\\Nyades.BeyondAudio").as_ptr()) };
    if mutex == 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    let exists = unsafe { GetLastError() } == 183;
    struct Lock(H);
    impl Drop for Lock {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0 as *mut std::ffi::c_void);
            }
        }
    }
    let _lock = Lock(mutex);
    if exists {
        if background {
            return Ok(());
        }
        for _ in 0..50 {
            let other = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
            if other != 0 {
                post(other, REOPEN, 0, 0);
                return Ok(());
            }
            thread::sleep(Duration::from_millis(20));
        }
        return Err("The existing Beyond Audio instance is still starting.".into());
    }

    let inst = unsafe { GetModuleHandleW(std::ptr::null()) };
    let cx = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
    let cy = unsafe { GetSystemMetrics(SM_CYSMICON) }.max(16);
    let icon_worn = unsafe { LoadImageW(inst, as_id(1), 1, cx, cy, 0x8000) };
    let icon_muted = unsafe { LoadImageW(inst, as_id(2), 1, cx, cy, 0x8000) };
    let icon_override = unsafe { LoadImageW(inst, as_id(3), 1, cx, cy, 0x8000) };
    unsafe {
        ImmDisableIME(GetCurrentThreadId());
    }
    let class_info = Class {
        style: 0,
        proc: window_proc,
        extra: 0,
        win_extra: 0,
        instance: inst,
        icon: icon_worn,
        cursor: 0,
        background: 0,
        menu: std::ptr::null(),
        name: class.as_ptr(),
    };
    if unsafe { RegisterClassW(&class_info) } == 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    let win = unsafe {
        CreateWindowExW(
            0x80,
            class.as_ptr(),
            wide("Beyond Audio").as_ptr(),
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            inst,
            0,
        )
    };
    if win == 0 {
        return Err(io::Error::last_os_error().to_string());
    }

    let saved = Settings::load();
    let start_min = saved.start_minimized;
    TASKBAR.store(
        unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) },
        Ordering::Relaxed,
    );

    let pending_tray = Arc::new(Mutex::new((
        TrayIconKind::Muted,
        "Beyond Audio — Starting…".to_string(),
    )));
    let pending_cb = Arc::clone(&pending_tray);
    let runtime = Arc::new(Runtime::start(saved, move |kind, tip| {
        if let Ok(mut guard) = pending_cb.lock() {
            *guard = (kind, tip);
        }
        post(win, TIP_UPDATED, 0, 0);
    }));

    let mut app = Tray {
        win,
        icons: [icon_worn, icon_muted, icon_override],
        pending_tray,
        runtime,
        ui: None,
        menu: None,
        icon_added: false,
        last_kind: TrayIconKind::Muted,
        last_tip: String::new(),
    };
    app.update_tip();

    let result = if background || start_min {
        startup::trim_working_set();
        Ok(())
    } else {
        app.open_window()
    };
    let result = result.and_then(|_| app.events());

    drop(app.ui.take());
    drop(app.menu.take());
    icon_cmd(win, icon_worn, 2, "");
    if let Ok(rt) = Arc::try_unwrap(app.runtime) {
        rt.shutdown();
    }
    unsafe {
        DestroyWindow(win);
    }
    result
}

struct UiChild {
    process: Child,
    title: &'static str,
    worker: Option<JoinHandle<io::Result<()>>>,
}

impl UiChild {
    fn launch(
        arg: &str,
        title: &'static str,
        win: H,
        done: u32,
        serve: impl FnOnce(ChildStdout, ChildStdin) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        let process = Command::new(std::env::current_exe()?)
            .arg(arg)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut child = Self {
            process,
            title,
            worker: None,
        };
        let pid = child.process.id();
        unsafe {
            let _ = AllowSetForegroundWindow(pid);
        }
        let input = child.process.stdout.take().unwrap();
        let output = child.process.stdin.take().unwrap();
        child.worker = Some(
            thread::Builder::new()
                .name("tray UI".into())
                .stack_size(128 * 1024)
                .spawn(move || {
                    let result = serve(input, output);
                    post(win, done, pid as usize, 0);
                    result
                })?,
        );
        Ok(child)
    }

    fn window(&self) -> Option<H> {
        let title = wide(self.title);
        let mut hwnd = 0;
        loop {
            hwnd = unsafe { FindWindowExW(0, hwnd, std::ptr::null(), title.as_ptr()) };
            if hwnd == 0 {
                return None;
            }
            let mut pid = 0;
            unsafe {
                GetWindowThreadProcessId(hwnd, &mut pid);
            }
            if pid == self.process.id() {
                return Some(hwnd);
            }
        }
    }

    fn finish(mut self) -> io::Result<ExitStatus> {
        self.worker
            .take()
            .unwrap()
            .join()
            .map_err(|_| io::Error::other("The UI worker stopped unexpectedly."))??;
        self.process.wait()
    }

    fn is_exited(&mut self) -> bool {
        self.worker.as_ref().is_some_and(JoinHandle::is_finished)
            || self.process.try_wait().ok().flatten().is_some()
    }

    fn finished(&mut self, msg: &Msg, done: u32) -> bool {
        (msg.message == done && msg.w == self.process.id() as usize) || self.is_exited()
    }
}

impl Drop for UiChild {
    fn drop(&mut self) {
        if self.process.try_wait().ok().flatten().is_none() {
            if let Some(hwnd) = self.window() {
                post(hwnd, 0x10, 0, 0);
                for _ in 0..20 {
                    if self.process.try_wait().ok().flatten().is_some() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
            }
            if self.process.try_wait().ok().flatten().is_none() {
                let _ = self.process.kill();
            }
            let _ = self.process.wait();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Tray {
    win: H,
    icons: [H; 3],
    pending_tray: Arc<Mutex<(TrayIconKind, String)>>,
    runtime: Arc<Runtime>,
    ui: Option<UiChild>,
    menu: Option<UiChild>,
    icon_added: bool,
    last_kind: TrayIconKind,
    last_tip: String,
}

impl Tray {
    fn icon_handle(&self, kind: TrayIconKind) -> H {
        match kind {
            TrayIconKind::Worn => self.icons[0],
            TrayIconKind::Muted => self.icons[1],
            TrayIconKind::Override => self.icons[2],
        }
    }

    fn close_menu(&mut self) {
        drop(self.menu.take());
    }

    fn reap_dead_ui(&mut self) {
        if self.ui.as_mut().is_some_and(UiChild::is_exited) {
            let result = self.ui.take().unwrap().finish();
            startup::trim_working_set();
            if let Err(e) = result {
                error(&e.to_string());
            }
        }
    }

    fn open_window(&mut self) -> Result<(), String> {
        self.close_menu();
        self.reap_dead_ui();
        if let Some(child) = &self.ui {
            ui_pipe::startup_changed();
            if let Some(hwnd) = child.window() {
                let pid = child.process.id();
                unsafe {
                    let _ = SetForegroundWindow(self.win);
                    let _ = AllowSetForegroundWindow(pid);
                    if IsIconic(hwnd) != 0 {
                        let _ = ShowWindow(hwnd, 9);
                        let _ = ShowWindowAsync(hwnd, 9);
                    } else {
                        let _ = ShowWindow(hwnd, 5);
                    }
                    let _ = SetWindowPos(hwnd, -1, 0, 0, 0, 0, 0x0043);
                    let _ = SetWindowPos(hwnd, -2, 0, 0, 0, 0, 0x0043);
                    let _ = BringWindowToTop(hwnd);
                    let _ = SetForegroundWindow(hwnd);
                }
                return Ok(());
            }
            drop(self.ui.take());
        }
        unsafe {
            let _ = SetForegroundWindow(self.win);
        }
        let runtime = Arc::clone(&self.runtime);
        let tray_hwnd = self.win;
        self.ui = Some(
            UiChild::launch(
                "--window-child",
                native::TITLE,
                self.win,
                WINDOW_CLOSED,
                move |input, output| {
                    ui_pipe::serve_window(input, output, &runtime, move || {
                        post(tray_hwnd, QUIT_APP, 0, 0);
                    })
                },
            )
            .map_err(|e| e.to_string())?,
        );
        Ok(())
    }

    fn open_menu(&mut self) -> Result<(), String> {
        self.close_menu();
        let dpi = unsafe { GetDpiForWindow(self.win) }.max(96);
        let scale = dpi as f32 / 96.0;
        let mut cursor = Point::default();
        unsafe {
            let _ = SetForegroundWindow(self.win);
            GetCursorPos(&mut cursor);
        }
        let mut position = [cursor.x, cursor.y];
        let mut monitor: MonitorInfo = unsafe { zeroed() };
        monitor.size = size_of::<MonitorInfo>() as u32;
        let width = (popup::WIDTH as f32 * scale).round() as i32;
        let height = (popup::HEIGHT as f32 * scale).round() as i32;
        let pad = (8.0 * scale).round() as i32;
        if unsafe { GetMonitorInfoW(MonitorFromPoint(cursor, 2), &mut monitor) } != 0 {
            let [l, t, r, b] = monitor.work;
            position[0] = (position[0] - width / 2).clamp(l + pad, (r - width - pad).max(l));
            position[1] = (position[1] - height - pad).clamp(t + pad, (b - height - pad).max(t));
        }

        let snap = self.runtime.snapshot();
        let badge = match snap.override_mode {
            OverrideMode::ForceOn => "Force On".to_string(),
            OverrideMode::ForceOff => "Force Off".to_string(),
            OverrideMode::Paused => "Paused".to_string(),
            OverrideMode::Auto => match snap.desired_active {
                Some(true) if snap.sensor.hid_streaming => format!("Worn · {}", snap.sensor.avg_prox),
                Some(true) => "Worn · Active".to_string(),
                Some(false) => "Off-Head".to_string(),
                None => "Waiting".to_string(),
            },
        };
        let badge_bytes: Vec<u8> = badge.bytes().take(64).collect();
        let words = [
            std::process::id(),
            position[0] as u32,
            position[1] as u32,
            dpi,
            snap.override_mode as u32,
            badge_bytes.len() as u32,
        ];
        self.menu = Some(
            UiChild::launch(
                "--menu-child",
                popup::TITLE,
                self.win,
                MENU_CLOSED,
                move |mut input, mut output| {
                    output.write_all(words.map(u32::to_le_bytes).as_flattened())?;
                    output.write_all(&badge_bytes)?;
                    output.flush()?;
                    let mut event = [0];
                    while input.read(&mut event)? != 0 {
                        if event[0] == popup::STARTUP_CHANGED {
                            ui_pipe::startup_changed();
                        }
                    }
                    Ok(())
                },
            )
            .map_err(|e| e.to_string())?,
        );
        Ok(())
    }

    fn update_tip(&mut self) {
        let (kind, tip) = self
            .pending_tray
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if self.icon_added && self.last_kind == kind && self.last_tip == tip {
            return;
        }
        let ok = icon_cmd(
            self.win,
            self.icon_handle(kind),
            u32::from(self.icon_added),
            &tip,
        );
        if ok {
            self.icon_added = true;
            self.last_kind = kind;
            self.last_tip = tip;
        }
    }

    fn events(&mut self) -> Result<(), String> {
        let mut msg: Msg = unsafe { zeroed() };
        loop {
            match unsafe { GetMessageW(&mut msg, 0, 0, 0) } {
                -1 => return Err(io::Error::last_os_error().to_string()),
                0 => return Ok(()),
                _ => {}
            }
            if msg.hwnd == self.win {
                if self
                    .ui
                    .as_mut()
                    .is_some_and(|c| c.finished(&msg, WINDOW_CLOSED))
                {
                    let result = self.ui.take().unwrap().finish();
                    startup::trim_working_set();
                    if let Err(e) = result {
                        error(&e.to_string());
                    }
                }
                if self
                    .menu
                    .as_mut()
                    .is_some_and(|c| c.finished(&msg, MENU_CLOSED))
                {
                    match self.menu.take().unwrap().finish() {
                        Ok(status) if status.code() == Some(popup::Action::Open as i32) => {
                            if let Err(e) = self.open_window() {
                                error(&e);
                            }
                        }
                        Ok(status) if status.code() == Some(popup::Action::ModeAuto as i32) => {
                            self.runtime.send(RuntimeCommand::SetOverride(OverrideMode::Auto));
                        }
                        Ok(status) if status.code() == Some(popup::Action::ModeForceOn as i32) => {
                            self.runtime.send(RuntimeCommand::SetOverride(OverrideMode::ForceOn));
                        }
                        Ok(status) if status.code() == Some(popup::Action::ModeForceOff as i32) => {
                            self.runtime.send(RuntimeCommand::SetOverride(OverrideMode::ForceOff));
                        }
                        Ok(status) if status.code() == Some(popup::Action::Quit as i32) => {
                            return Ok(());
                        }
                        Err(e) => error(&e.to_string()),
                        _ => {}
                    }
                }
                match msg.message {
                    QUIT_APP => return Ok(()),
                    TIP_UPDATED => {
                        self.update_tip();
                        continue;
                    }
                    REOPEN => {
                        if let Err(e) = self.open_window() {
                            error(&e);
                        }
                        continue;
                    }
                    WINDOW_CLOSED | MENU_CLOSED => continue,
                    TRAY_EVENT => {
                        let code = (msg.l as u32) & 0xFFFF;
                        if let Err(e) = match code {
                            0x0202 | 0x0203 | 0x0400 | 0x0401 => self.open_window(),
                            0x0205 | 0x007B => self.open_menu(),
                            _ => Ok(()),
                        } {
                            error(&e);
                        }
                        continue;
                    }
                    RESTORE_ICON => {
                        self.icon_added = false;
                        self.update_tip();
                        continue;
                    }
                    _ => {}
                }
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

const WM_SETICON: u32 = 0x0080;
const ICON_SMALL: usize = 0;
const ICON_BIG: usize = 1;

pub fn set_window_icon(handle: *mut std::ffi::c_void) {
    if handle.is_null() {
        return;
    }
    let hwnd = handle as H;
    unsafe {
        let inst = GetModuleHandleW(std::ptr::null());
        let sm_x = GetSystemMetrics(SM_CXSMICON).max(16);
        let sm_y = GetSystemMetrics(SM_CYSMICON).max(16);
        let small = LoadImageW(inst, as_id(1), 1, sm_x, sm_y, 0x8000);
        if small != 0 {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL, small);
        }
        let big = LoadImageW(inst, as_id(1), 1, 32, 32, 0x8000);
        if big != 0 {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG, big);
        }
    }
}
