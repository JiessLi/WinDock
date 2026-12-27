//! Hiding the Windows taskbar, and always being able to bring it back.
//!
//! Before anything is hidden the original state is written to a file. As long as that file
//! exists the taskbar is ours to restore: on exit, by the guard process, or on the next start.
use crate::util::data_dir;
use smooth_core::config::Edge;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

fn note() -> PathBuf {
    data_dir().join("taskbar.txt")
}
fn work_note() -> PathBuf {
    data_dir().join("workarea.txt")
}

/// Explorer's taskbars, primary first. The tray host of this app has the same class name and must not be touched.
pub fn explorer_bars() -> Vec<HWND> {
    unsafe extern "system" fn add(h: HWND, l: LPARAM) -> BOOL {
        let mut buf = [0u16; 64];
        let n = unsafe { GetClassNameW(h, &mut buf) }.max(0) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        if class != "Shell_TrayWnd" && class != "Shell_SecondaryTrayWnd" {
            return BOOL(1);
        }
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        if pid != unsafe { GetCurrentProcessId() } && crate::util::process_path(pid).is_some_and(|p| p.to_lowercase().ends_with("\\explorer.exe")) {
            unsafe { (*(l.0 as *mut Vec<HWND>)).push(h) };
        }
        BOOL(1)
    }
    let mut out = vec![];
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM(&mut out as *mut _ as isize));
    }
    // The primary taskbar is the one whose commands and state belong to the whole shell.
    out.sort_by_key(|h| {
        let mut buf = [0u16; 64];
        let n = unsafe { GetClassNameW(*h, &mut buf) }.max(0) as usize;
        u8::from(String::from_utf16_lossy(&buf[..n]) != "Shell_TrayWnd")
    });
    out
}

// Commands of Explorer's taskbar. Microsoft does not document the numbers. The official ways look for the first taskbar and may find
// ours, or end in a message that no program can open this.
const RUN: usize = 401;
const SHOW_DESKTOP: usize = 407;

fn command(bar: HWND, id: usize) -> bool {
    unsafe { PostMessageW(Some(bar), WM_COMMAND, WPARAM(id), LPARAM(0)).is_ok() }
}
/// Hide all windows, or bring back those that were hidden. Explorer keeps track of them.
pub fn toggle_desktop() -> bool {
    explorer_bars().first().is_some_and(|b| command(*b, SHOW_DESKTOP))
}
/// Open the window that runs a command, and bring it to the front. Waits for it, so not for the interface.
pub fn run_dialog() -> bool {
    let Some(bar) = explorer_bars().first().copied() else { return false };
    let mut explorer = 0;
    unsafe { GetWindowThreadProcessId(bar, Some(&mut explorer)) };
    let dialogs = || {
        let (mut out, mut after) = (vec![], None);
        while let Ok(h) = unsafe { FindWindowExW(None, after, w!("#32770"), None) } {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
            if pid == explorer && unsafe { IsWindowVisible(h) }.as_bool() {
                out.push(h);
            }
            after = Some(h);
        }
        out
    };
    let before = dialogs();
    if !command(bar, RUN) {
        return false;
    }
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(20));
        if let Some(h) = dialogs().into_iter().find(|h| !before.contains(h)) {
            crate::util::foreground(h);
            return true;
        }
    }
    false
}

fn data(h: HWND) -> APPBARDATA {
    APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: h, ..Default::default() }
}
fn set_state(state: u32) {
    if let Some(h) = explorer_bars().first() {
        let mut d = data(*h);
        d.lParam = LPARAM(state as isize);
        unsafe { SHAppBarMessage(ABM_SETSTATE, &mut d) };
    }
}

/// Whoever asks Explorer for something waits for its answer, and on some computers that takes very long. So a thread
/// of its own does the asking, one thing after the other, and the interface never stands still for it.
fn ask(what: impl FnOnce() + Send + 'static) {
    type Job = Box<dyn FnOnce() + Send>;
    static ASKER: OnceLock<Sender<Job>> = OnceLock::new();
    let asker = ASKER.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        crate::util::thread("taskbar", move || rx.into_iter().for_each(|job| job()));
        tx
    });
    let _ = asker.send(Box::new(what));
}
/// Wait until all that was asked so far is done, but not for longer than that.
pub fn finish(time: Duration) -> bool {
    let (tx, rx) = channel();
    ask(move || {
        let _ = tx.send(());
    });
    let since = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(5)) {
            Ok(()) => return true,
            Err(RecvTimeoutError::Timeout) if since.elapsed() < time => unsafe {
                // Explorer may be waiting for one of our windows itself. This lets them answer, and nothing else.
                let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
            },
            Err(_) => return false,
        }
    }
}

/// It is being given back, so nobody may hide it again.
static RETURNED: AtomicBool = AtomicBool::new(false);

pub fn hidden() -> bool {
    note().exists()
}

type WorkRect = (i32, i32, i32, i32);
#[derive(Clone, Copy)]
struct SavedWork {
    monitor: Option<WorkRect>,
    work: WorkRect,
}

/// The work areas WinDock wants on each screen while it replaces the native taskbar.
/// This is kept apart from the callback queue so a redraw can update it without waiting for Explorer.
fn work_targets() -> &'static Mutex<Vec<WorkRect>> {
    static TARGET: OnceLock<Mutex<Vec<WorkRect>>> = OnceLock::new();
    TARGET.get_or_init(|| Mutex::new(Vec::new()))
}
fn valid_rect(r: WorkRect) -> bool {
    r.2 > r.0 && r.3 > r.1
}
fn parse_saved(s: &str) -> Option<SavedWork> {
    let v: Vec<i32> = s.split_whitespace().filter_map(|n| n.parse().ok()).collect();
    if v.len() == 4 {
        let work = (v[0], v[1], v[2], v[3]);
        return valid_rect(work).then_some(SavedWork { monitor: None, work });
    }
    if v.len() == 8 {
        let monitor = (v[0], v[1], v[2], v[3]);
        let work = (v[4], v[5], v[6], v[7]);
        return (valid_rect(monitor) && valid_rect(work)).then_some(SavedWork { monitor: Some(monitor), work });
    }
    None
}
fn saved_line(s: &SavedWork) -> String {
    match s.monitor {
        Some(m) => format!("{} {} {} {} {} {} {} {}\n", m.0, m.1, m.2, m.3, s.work.0, s.work.1, s.work.2, s.work.3),
        None => format!("{} {} {} {}\n", s.work.0, s.work.1, s.work.2, s.work.3),
    }
}
fn read_saved() -> Vec<SavedWork> {
    std::fs::read_to_string(work_note()).map_or_else(|_| vec![], |t| t.lines().filter_map(parse_saved).collect())
}
fn write_saved(saved: &[SavedWork]) -> bool {
    let text: String = saved.iter().map(saved_line).collect();
    smooth_core::store::write_atomic(&work_note(), text.as_bytes()).is_ok()
}
fn current_saved() -> Vec<SavedWork> {
    crate::util::monitors().into_iter().filter_map(|m| work_area(m.id).map(|work| SavedWork { monitor: Some((m.x, m.y, m.x + m.w, m.y + m.h)), work })).collect()
}
/// `SystemParametersInfo(SPI_SETWORKAREA)` changes the monitor that contains the rectangle.
fn set_work_area((left, top, right, bottom): WorkRect) -> bool {
    let mut r = RECT { left, top, right, bottom };
    // SPIF_SENDCHANGE makes Explorer immediately restore the hidden taskbar's strip on Windows 11.
    // Apply the rectangle quietly, then tell ordinary windows ourselves.
    unsafe { SystemParametersInfoW(SPI_SETWORKAREA, 0, Some(&mut r as *mut _ as *mut core::ffi::c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) }.is_ok()
}
unsafe extern "system" fn notify_window(h: HWND, l: LPARAM) -> BOOL {
    if !unsafe { IsWindowVisible(h).as_bool() } {
        return BOOL(1);
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    if pid == unsafe { GetCurrentProcessId() } {
        return BOOL(1);
    }
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut buf) }.max(0) as usize;
    let class = String::from_utf16_lossy(&buf[..n]);
    if matches!(class.as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW" | "WinDockShell" | "WinDockShellHost") {
        return BOOL(1);
    }
    let mut result = 0usize;
    unsafe {
        let _ = SendMessageTimeoutW(h, WM_SETTINGCHANGE, WPARAM(SPI_SETWORKAREA.0 as usize), l, SMTO_ABORTIFHUNG, 80, Some(&mut result));
    }
    BOOL(1)
}
fn notify_work_area() {
    let text = w!("WorkArea");
    unsafe {
        let _ = EnumWindows(Some(notify_window), LPARAM(text.0 as isize));
    }
}
fn apply_work_area() {
    if RETURNED.load(SeqCst) || !hidden() {
        return;
    }
    let targets = work_targets().lock().unwrap_or_else(|e| e.into_inner()).clone();
    if targets.is_empty() {
        return;
    }
    let current = current_saved();
    if current.is_empty() {
        return;
    }
    let mut saved = read_saved();
    if saved.is_empty() {
        saved = current.clone();
        if !write_saved(&saved) {
            return;
        }
    } else {
        let mut added = false;
        for c in &current {
            if let Some(m) = c.monitor {
                if !saved.iter().any(|s| s.monitor == Some(m)) {
                    saved.push(*c);
                    added = true;
                }
            }
        }
        if added && !write_saved(&saved) {
            return;
        }
    }
    let mut changed = false;
    for target in targets {
        let cx = target.0 + (target.2 - target.0) / 2;
        let cy = target.1 + (target.3 - target.1) / 2;
        let current = work_area(crate::util::monitor_at(cx, cy));
        if current != Some(target) && set_work_area(target) {
            changed = true;
        }
    }
    if changed {
        notify_work_area();
    }
}
fn restore_work_area() {
    let saved = read_saved();
    if saved.is_empty() {
        if work_note().exists() {
            let _ = std::fs::remove_file(work_note());
        }
        return;
    }
    let (mut changed, mut failed) = (false, false);
    for s in saved {
        if set_work_area(s.work) {
            changed = true;
        } else {
            failed = true;
        }
    }
    if changed {
        notify_work_area();
    }
    if !failed {
        let _ = std::fs::remove_file(work_note());
    }
}
/// Set the wanted work areas, one per screen, or an empty list to hand Windows's own back.
pub fn plan_work_areas(targets: Vec<WorkRect>) {
    *work_targets().lock().unwrap_or_else(|e| e.into_inner()) = targets.clone();
    ask(move || {
        if targets.is_empty() {
            restore_work_area();
        } else {
            apply_work_area();
        }
    });
}
/// Re-assert the work areas if Explorer or a display change put the old reservation back.
pub fn check_work_area() {
    ask(|| {
        let active = !work_targets().lock().unwrap_or_else(|e| e.into_inner()).is_empty();
        if active {
            apply_work_area();
        }
    });
}

pub fn hide() {
    ask(|| {
        let state = (!hidden()).then(|| unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data(HWND::default())) } as u32);
        if state.is_some_and(|s| smooth_core::store::write_atomic(&note(), s.to_string().as_bytes()).is_err()) {
            return;
        }
        RETURNED.store(false, SeqCst);
        // Out of sight first: that needs no answer.
        cover();
        set_state(ABS_AUTOHIDE);
        cover();
    });
}
/// Hide what Explorer has shown again.
pub fn cover() {
    if RETURNED.load(SeqCst) || !hidden() {
        return;
    }
    for h in explorer_bars() {
        unsafe {
            if IsWindowVisible(h).as_bool() {
                // Secondary taskbars can ignore the posted asynchronous request on Windows 11.
                let _ = ShowWindowAsync(h, SW_HIDE);
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
    }
}
/// After Explorer restarted: its new taskbar knows nothing of the old one.
pub fn cover_again() {
    cover();
    ask(|| {
        if !RETURNED.load(SeqCst) && hidden() {
            set_state(ABS_AUTOHIDE);
            cover();
            apply_work_area();
        }
    });
}
/// Put everything back, without waiting for Explorer longer than that. The guard does what is not done by then.
pub fn give_back(time: Duration) {
    ask(restore);
    if !time.is_zero() {
        finish(time);
    }
}
/// Put everything back. Safe to call at any time, from any process, but it waits for Explorer.
pub fn restore() {
    let taskbar = std::fs::read_to_string(note()).ok();
    if taskbar.is_none() && !work_note().exists() {
        return;
    }
    let bars = explorer_bars();
    if bars.is_empty() {
        // Explorer is not running; it will start with a visible taskbar and the note stays for later.
        return;
    }
    RETURNED.store(true, SeqCst);
    work_targets().lock().unwrap_or_else(|e| e.into_inner()).clear();
    restore_work_area();
    let show = || {
        for h in &bars {
            unsafe {
                let _ = ShowWindowAsync(*h, SW_SHOWNA);
                let _ = ShowWindow(*h, SW_SHOWNA);
            }
        }
    };
    show();
    if let Some(t) = taskbar {
        set_state(t.trim().parse().unwrap_or(ABS_ALWAYSONTOP));
        // Not before Explorer has answered. If it never does, there still is something for the guard to go by.
        let _ = std::fs::remove_file(note());
    }
    // Another copy that is still running may have hidden it in the meantime.
    show();
}

/// A taskbar that hides itself can come back stuck in view, until the pointer passes over it.
/// Called once things have calmed down after `restore`.
pub fn settle() {
    let stuck = || unsafe {
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        explorer_bars().into_iter().any(|h| {
            let mut r = RECT::default();
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let ok = IsWindowVisible(h).as_bool() && GetWindowRect(h, &mut r).is_ok() && GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m).as_bool();
            let s = m.rcMonitor;
            let inside = (r.right.min(s.right) - r.left.max(s.left)).max(0) * (r.bottom.min(s.bottom) - r.top.max(s.top)).max(0);
            // In use, or meant to be there: not stuck.
            ok && inside * 2 > (r.right - r.left) * (r.bottom - r.top) && !PtInRect(&r, p).as_bool()
        })
    };
    let state = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data(HWND::default())) } as u32;
    if state & ABS_AUTOHIDE != 0 && !hidden() && stuck() {
        set_state(ABS_ALWAYSONTOP);
        set_state(state);
    }
}

/// The screen-edge rectangle a strip reserves on `m`.
pub fn strip_rect(m: &crate::util::Monitor, edge: Edge, width: i32) -> RECT {
    let n = width.max(0);
    match edge {
        Edge::Bottom => RECT { left: m.x, top: m.y + m.h - n, right: m.x + m.w, bottom: m.y + m.h },
        Edge::Top => RECT { left: m.x, top: m.y, right: m.x + m.w, bottom: m.y + n },
        Edge::Left => RECT { left: m.x, top: m.y, right: m.x + n, bottom: m.y + m.h },
        Edge::Right => RECT { left: m.x + m.w - n, top: m.y, right: m.x + m.w, bottom: m.y + m.h },
    }
}

/// Work area left after reserving `width` at `edge` on a monitor.
pub fn reserved_work_area(m: &crate::util::Monitor, edge: Edge, width: i32) -> WorkRect {
    let n = width.max(0);
    match edge {
        Edge::Bottom => (m.x, m.y, m.x + m.w, m.y + m.h - n),
        Edge::Top => (m.x, m.y + n, m.x + m.w, m.y + m.h),
        Edge::Left => (m.x + n, m.y, m.x + m.w, m.y + m.h),
        Edge::Right => (m.x, m.y, m.x + m.w - n, m.y + m.h),
    }
}

/// Whether `work` (`left, top, right, bottom`) still overlaps the reserved edge strip.
pub fn strip_uncovered(work: (i32, i32, i32, i32), m: &crate::util::Monitor, edge: Edge, width: i32) -> bool {
    if width <= 0 {
        return false;
    }
    match edge {
        Edge::Bottom => work.3 > m.y + m.h - width,
        Edge::Top => work.1 < m.y + width,
        Edge::Left => work.0 < m.x + width,
        Edge::Right => work.2 > m.x + m.w - width,
    }
}

/// Current work area of `monitor` as `(left, top, right, bottom)`.
pub fn work_area(monitor: isize) -> Option<(i32, i32, i32, i32)> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(HMONITOR(monitor as _), &mut info).as_bool() }.then(|| {
        let r = info.rcWork;
        (r.left, r.top, r.right, r.bottom)
    })
}

/// Reserves a strip along the screen edge, so maximised windows do not go under the bar.
pub struct Strip {
    hwnd: isize,
}
impl Strip {
    pub fn new(hwnd: isize, message: u32) -> Strip {
        ask(move || {
            let mut d = data(crate::util::hwnd(hwnd));
            d.uCallbackMessage = message;
            unsafe { SHAppBarMessage(ABM_NEW, &mut d) };
        });
        Strip { hwnd }
    }
    pub fn set(&self, m: &crate::util::Monitor, edge: Edge, width: i32) {
        let rc = strip_rect(m, edge, width);
        let edge = match edge {
            Edge::Bottom => ABE_BOTTOM,
            Edge::Top => ABE_TOP,
            Edge::Left => ABE_LEFT,
            Edge::Right => ABE_RIGHT,
        };
        let hwnd = self.hwnd;
        ask(move || {
            let mut d = data(crate::util::hwnd(hwnd));
            d.uEdge = edge;
            d.rc = rc;
            // No ABM_QUERYPOS: the bar's place is fixed, only the reservation matters.
            unsafe { SHAppBarMessage(ABM_SETPOS, &mut d) };
        });
    }
}
impl Drop for Strip {
    fn drop(&mut self) {
        let h = self.hwnd;
        ask(move || {
            unsafe { SHAppBarMessage(ABM_REMOVE, &mut data(crate::util::hwnd(h))) };
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "shows the real desktop twice, run with WinDock replacing the taskbar"]
    fn show_desktop_minimizes_and_restores_a_window() {
        unsafe {
            let h = CreateWindowExW(WS_EX_APPWINDOW, w!("STATIC"), w!("WinDock test"), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 80, 80, 240, 100, None, None, None, None).unwrap();
            let settle = || {
                let until = Instant::now() + Duration::from_millis(800);
                while Instant::now() < until {
                    let mut msg = MSG::default();
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            };
            settle();
            for minimized in [true, false] {
                assert!(toggle_desktop());
                settle();
                assert_eq!(IsIconic(h).as_bool(), minimized);
            }
            DestroyWindow(h).unwrap();
        }
    }

    #[test]
    fn reserved_work_area_follows_windocks_own_edge_and_size() {
        let m = crate::util::Monitor { id: 1, name: String::new(), x: -1920, y: 120, w: 1920, h: 1200, scale: 1.0, primary: false };
        assert_eq!(reserved_work_area(&m, Edge::Bottom, 58), (-1920, 120, 0, 1262));
        assert_eq!(reserved_work_area(&m, Edge::Top, 58), (-1920, 178, 0, 1320));
        assert_eq!(reserved_work_area(&m, Edge::Left, 52), (-1868, 120, 0, 1320));
        assert_eq!(reserved_work_area(&m, Edge::Right, 52), (-1920, 120, -52, 1320));
        let legacy = parse_saved("-1920 120 0 1262\n").unwrap().work;
        assert_eq!(legacy, (-1920, 120, 0, 1262));
        let multi = parse_saved("0 0 3440 1440 0 0 3388 1440\n").unwrap();
        assert_eq!(multi.monitor, Some((0, 0, 3440, 1440)));
        assert_eq!(multi.work, (0, 0, 3388, 1440));
        assert!(parse_saved("bad").is_none());
        assert!(parse_saved("0 0 0 10").is_none());
    }
    #[test]
    fn strip_rect_and_work_area_check_all_edges() {
        let m = crate::util::Monitor { id: 1, name: String::new(), x: -1920, y: 120, w: 1920, h: 1200, scale: 1.0, primary: false };
        for (edge, expected, covered) in [
            (Edge::Bottom, (-1920, 1260, 0, 1320), (-1920, 120, 0, 1260)),
            (Edge::Top, (-1920, 120, 0, 180), (-1920, 180, 0, 1320)),
            (Edge::Left, (-1920, 120, -1860, 1320), (-1860, 120, 0, 1320)),
            (Edge::Right, (-60, 120, 0, 1320), (-1920, 120, -60, 1320)),
        ] {
            let r = strip_rect(&m, edge, 60);
            assert_eq!((r.left, r.top, r.right, r.bottom), expected);
            assert!(strip_uncovered((-1920, 120, 0, 1320), &m, edge, 60));
            assert!(!strip_uncovered(covered, &m, edge, 60));
            assert!(!strip_uncovered((-1920, 120, 0, 1320), &m, edge, 0));
        }
    }
    #[test]
    #[ignore = "opens a window of Windows for a moment"]
    fn the_run_window_comes_to_the_front() {
        assert!(run_dialog());
        std::thread::sleep(Duration::from_millis(200));
        unsafe {
            let h = GetForegroundWindow();
            let mut name = [0; 20];
            let n = GetClassNameW(h, &mut name) as usize;
            assert_eq!(String::from_utf16_lossy(&name[..n]), "#32770");
            PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
        }
    }
    #[test]
    fn nobody_waits_for_an_explorer_that_does_not_answer() {
        let (tx, rx) = channel::<()>();
        let (done, order) = channel();
        let first = done.clone();
        ask(move || {
            let _ = rx.recv();
            let _ = first.send(1);
        });
        ask(move || {
            let _ = done.send(2);
        });
        assert!(!finish(Duration::from_millis(30)), "it is still busy, and we go on");
        drop(tx);
        assert!(finish(Duration::from_secs(5)));
        assert_eq!(order.iter().collect::<Vec<_>>(), [1, 2]);
    }
}
