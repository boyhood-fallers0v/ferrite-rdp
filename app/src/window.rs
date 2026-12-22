use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use egui::{Pos2, Rect, Vec2};
use serde::{Deserialize, Serialize};
use winit::monitor::MonitorHandle;
use winit::window::Window;

/// How often a minimized window asks to be looked at again. The operating system may not
/// deliver a redraw after restoring a window that was minimized from the taskbar; this wake
/// lets the app detect the restored native window and paint again.
const MINIMIZED_RECHECK: Duration = Duration::from_millis(250);

/// The shape of the manager window and the place it took on the screen, kept in
/// `window.json` of the data folder, so the next start opens the window where it was left.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPlace {
    /// The content size, in points.
    pub width: f32,
    pub height: f32,
    /// The outer position of the window in the space of all monitors, in points.
    pub x: f32,
    pub y: f32,
    /// The last normal shape is kept while the window is maximized or full screen, to come
    /// back to it when the window is restored.
    pub maximized: bool,
    pub fullscreen: bool,
}

impl Default for WindowPlace {
    fn default() -> Self {
        Self {
            width: 0.0,
            height: 0.0,
            x: 0.0,
            y: 0.0,
            maximized: false,
            fullscreen: false,
        }
    }
}

impl WindowPlace {
    fn is_usable(&self) -> bool {
        self.width.is_finite()
            && self.height.is_finite()
            && self.x.is_finite()
            && self.y.is_finite()
            && self.width > 0.0
            && self.height > 0.0
    }
}

/// The place written by the last run, if the file is there and says something a window can
/// use.
pub fn load_place(path: &Path) -> Option<WindowPlace> {
    let bytes = fs::read(path).ok()?;
    let place: WindowPlace = serde_json::from_slice(&bytes).ok()?;
    place.is_usable().then_some(place)
}

/// Writes the place for the next start, replaced whole so a crash does not leave half a file.
pub fn save_place(path: &Path, place: WindowPlace) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let bytes = serde_json::to_vec_pretty(&place).map_err(std::io::Error::other)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("window.json");
    let temporary = parent.join(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| {
        fs::write(&temporary, &bytes)?;
        #[cfg(windows)]
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// The maximized and full-screen state straight from the native window. On macOS egui asks
/// the window for it only while the window is created (asking later can deadlock), so the
/// state the user chose afterwards has to come from AppKit. `None` means egui's own report
/// can be trusted, as it can on the other systems.
pub fn native_window_state(window: Option<&Arc<Window>>) -> Option<(bool, bool)> {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::{NSView, NSWindowStyleMask};
        use winit::raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

        let window = window?;
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return None;
        };
        // SAFETY: the view lives as long as the window asked for it, and the calls only read
        // the view's window and its state. This runs on the main thread inside the event loop.
        unsafe {
            let view: &NSView = &*handle.ns_view.cast::<NSView>().as_ptr();
            let window = view.window()?;
            let fullscreen = window.styleMask().contains(NSWindowStyleMask::FullScreen);
            let maximized = window.isZoomed();
            Some((maximized, fullscreen))
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        None
    }
}

/// egui keeps the "minimized" flag it was given when the manager hides itself in the Dock,
/// and on macOS never refreshes it from the window itself. When the window comes back from
/// the Dock the flag still says "minimized", so eframe runs only the logic and leaves the
/// window frozen. The window itself knows that it is back.
pub fn stale_minimized(reported: Option<bool>, actual: Option<bool>) -> bool {
    reported == Some(true) && actual == Some(false)
}

/// Whether a hidden window should keep a slow wake-up scheduled.
pub fn should_recheck_minimized(reported: Option<bool>, actual: Option<bool>) -> bool {
    reported == Some(true) || actual == Some(true)
}

/// Keep a slow watchdog alive while the window is minimized. On Windows eframe runs only
/// `App::logic` for minimized windows, and a missing native restore event otherwise leaves
/// the window with no further frames. The next wake re-reads the real window state.
pub fn wake_while_minimized(ctx: &egui::Context, window: Option<&Arc<Window>>) {
    let reported = ctx.input(|input| input.viewport().minimized);
    let actual = window.and_then(|window| window.is_minimized());
    if should_recheck_minimized(reported, actual) {
        ctx.request_repaint_after(MINIMIZED_RECHECK);
    }
}

/// The saved place fitted into the usable area of the screen it was on. A window that was
/// made taller than the screen it was moved to does not fit there, and macOS then moves it to
/// another screen on the next start; the fitted place keeps it on the screen it was left on.
/// `None` when the saved place is on no screen at all — then it is not touched.
pub fn fit_place_to_screens(
    place: WindowPlace,
    title_bar: f32,
    min_width: f32,
    min_height: f32,
) -> Option<WindowPlace> {
    #[cfg(target_os = "macos")]
    {
        visible_screen_containing(place)
            .map(|visible| fit_place_to_rect(place, visible, title_bar, min_width, min_height))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (title_bar, min_width, min_height);
        Some(place)
    }
}

/// Fits the normal shape and place into `visible`. A maximized or full-screen window keeps
/// its flags and gets a normal shape that fits the screen, to come back to it later.
#[cfg(any(target_os = "macos", test))]
fn fit_place_to_rect(
    place: WindowPlace,
    visible: Rect,
    title_bar: f32,
    min_width: f32,
    min_height: f32,
) -> WindowPlace {
    let title = title_bar.max(0.0);
    let max_width = visible.width().max(min_width);
    let max_inner_height = (visible.height() - title).max(min_height);
    let width = place.width.clamp(min_width, max_width);
    let height = place.height.clamp(min_height, max_inner_height);
    let outer_height = height + title;
    let x = place.x.clamp(
        visible.left(),
        (visible.right() - width).max(visible.left()),
    );
    let y = place.y.clamp(
        visible.top(),
        (visible.bottom() - outer_height).max(visible.top()),
    );
    WindowPlace {
        width: round_place(width),
        height: round_place(height),
        x: round_place(x),
        y: round_place(y),
        maximized: place.maximized,
        fullscreen: place.fullscreen,
    }
}

/// The usable area of the screen whose frame holds the saved outer corner, in the top-left
/// coordinates the places are kept in.
#[cfg(target_os = "macos")]
fn visible_screen_containing(place: WindowPlace) -> Option<Rect> {
    use objc2_app_kit::NSScreen;
    use objc2_foundation::MainThreadMarker;

    let marker = MainThreadMarker::new()?;
    // The AppKit coordinates are relative to the bottom-left of the primary screen, the one
    // with the menu bar; that is the screen whose frame starts at the origin.
    let screens = NSScreen::screens(marker);
    let main_height = screens
        .iter()
        .find(|screen| {
            let frame = screen.frame();
            frame.origin.x == 0.0 && frame.origin.y == 0.0
        })
        .map(|screen| screen.frame().size.height as f32)
        .or_else(|| NSScreen::mainScreen(marker).map(|screen| screen.frame().size.height as f32))?;
    let point = Pos2::new(place.x + 1.0, place.y + 1.0);
    for screen in screens.iter() {
        let frame = screen.frame();
        let full = Rect::from_min_size(
            Pos2::new(
                frame.origin.x as f32,
                main_height - frame.origin.y as f32 - frame.size.height as f32,
            ),
            Vec2::new(frame.size.width as f32, frame.size.height as f32),
        );
        if !full.contains(point) {
            continue;
        }
        let visible = screen.visibleFrame();
        return Some(Rect::from_min_size(
            Pos2::new(
                visible.origin.x as f32,
                main_height - visible.origin.y as f32 - visible.size.height as f32,
            ),
            Vec2::new(visible.size.width as f32, visible.size.height as f32),
        ));
    }
    None
}

/// The place straight from the native window, for the moment the application leaves: egui
/// ignores a move of the window without a redraw, so its last reported place can be the one
/// before the move.
pub fn place_from_window(
    window: Option<&Arc<Window>>,
    previous: Option<WindowPlace>,
) -> Option<WindowPlace> {
    let window = window?;
    let scale = window.scale_factor() as f32;
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let outer = window.outer_position().ok()?;
    let inner = window.inner_size();
    let width = inner.width as f32 / scale;
    let height = inner.height as f32 / scale;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let x = outer.x as f32 / scale;
    let y = outer.y as f32 / scale;
    let (maximized, fullscreen) = match native_window_state(Some(window)) {
        Some(state) => state,
        None => (window.is_maximized(), window.fullscreen().is_some()),
    };
    let normal = if maximized || fullscreen {
        previous.unwrap_or(WindowPlace {
            width,
            height,
            x,
            y,
            maximized: false,
            fullscreen: false,
        })
    } else {
        WindowPlace {
            width,
            height,
            x,
            y,
            maximized: false,
            fullscreen: false,
        }
    };
    let place = WindowPlace {
        width: round_place(normal.width),
        height: round_place(normal.height),
        x: round_place(normal.x),
        y: round_place(normal.y),
        maximized,
        fullscreen,
    };
    place.is_usable().then_some(place)
}

/// The place to save after a frame. A normal window gives its own size and position; a
/// maximized or full-screen one keeps the normal shape it had before, with the new state.
/// A minimized window or one whose rectangles are not known yet says nothing.
pub fn place_from_viewport(
    viewport: &egui::ViewportInfo,
    previous: Option<WindowPlace>,
) -> Option<WindowPlace> {
    if viewport.minimized == Some(true) {
        return None;
    }
    let inner = viewport.inner_rect?;
    let outer = viewport.outer_rect?;
    let maximized = viewport.maximized.unwrap_or(false);
    let fullscreen = viewport.fullscreen.unwrap_or(false);
    let normal = if maximized || fullscreen {
        previous.unwrap_or(WindowPlace {
            width: inner.width(),
            height: inner.height(),
            x: outer.min.x,
            y: outer.min.y,
            maximized: false,
            fullscreen: false,
        })
    } else {
        WindowPlace {
            width: inner.width(),
            height: inner.height(),
            x: outer.min.x,
            y: outer.min.y,
            maximized: false,
            fullscreen: false,
        }
    };
    let place = WindowPlace {
        width: round_place(normal.width),
        height: round_place(normal.height),
        x: round_place(normal.x),
        y: round_place(normal.y),
        maximized,
        fullscreen,
    };
    (place.width > 0.0 && place.height > 0.0 && place.is_usable()).then_some(place)
}

/// Positions and sizes arrive with fractions the window did not choose; a tenth of a point
/// is plenty to tell a real move from a rounding wobble.
fn round_place(value: f32) -> f32 {
    (value * 10.0).round() / 10.0
}

/// Puts the window back on screen when it is not on any monitor.
///
/// A monitor above or left of the primary one gives its windows negative coordinates;
/// that alone is not a reason to move them.
///
/// `offset` is where a lost window goes, relative to the primary monitor's top-left corner.
pub fn keep_on_screen(ctx: &egui::Context, window: Option<&Arc<Window>>, offset: Vec2) {
    let Some(window) = window else {
        return;
    };
    if ctx.input(|input| input.viewport().minimized.unwrap_or(false)) {
        return;
    }
    let Some(rect) = ctx.input(|input| input.viewport().outer_rect.or(input.viewport().inner_rect))
    else {
        return;
    };
    let primary = window
        .primary_monitor()
        .map(|monitor| monitor_rect(&monitor));
    let monitors: Vec<Rect> = window
        .available_monitors()
        .map(|monitor| monitor_rect(&monitor))
        .collect();
    if let Some(position) = restore_position(rect, &monitors, primary, offset) {
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(position));
    }
}

/// Checks that the window is on a monitor only when its rectangle changed. An active
/// session draws many frames, and asking the window system for the monitors on every one
/// of them is needless work.
#[derive(Default)]
pub struct ScreenGuard {
    last: Option<(Option<Rect>, bool)>,
}

impl ScreenGuard {
    pub fn keep(&mut self, ctx: &egui::Context, window: Option<&Arc<Window>>, offset: Vec2) {
        let state = ctx.input(|input| {
            let viewport = input.viewport();
            (
                viewport.outer_rect.or(viewport.inner_rect),
                viewport.minimized.unwrap_or(false),
            )
        });
        if self.last == Some(state) {
            return;
        }
        self.last = Some(state);
        keep_on_screen(ctx, window, offset);
    }
}

type Wake = Arc<dyn Fn() + Send + Sync>;

fn context_wake(ctx: &egui::Context) -> Wake {
    let ctx = ctx.clone();
    Arc::new(move || ctx.request_repaint())
}

fn nudge_while(mut pending: impl FnMut() -> bool, wake: &Wake) {
    while pending() {
        wake();
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Wakes the window when `path` appears, so a file the manager leaves for it is noticed
/// without a timer. Keeps nudging while the file is there, because the frame that first
/// wakes may be inside its own check interval. The thread ends with the process.
pub fn wake_when_file_exists(ctx: &egui::Context, path: PathBuf) {
    let wake = context_wake(ctx);
    let _ = std::thread::Builder::new()
        .name("ferrite-rdp-control".to_owned())
        .spawn(move || file_exists_watcher(path, &wake));
}

fn file_exists_watcher(path: PathBuf, wake: &Wake) {
    nudge_while(|| path.exists(), wake);
    #[cfg(target_os = "macos")]
    if let Some(parent) = path.parent()
        && wait_vnode(parent, vnode_write_flags(), || path.exists())
    {
        nudge_while(|| path.exists(), wake);
        return;
    }
    // The systems without a blocking watch wait quietly between looks.
    while !path.exists() {
        std::thread::sleep(Duration::from_millis(250));
    }
    nudge_while(|| path.exists(), wake);
}

/// Wakes the window while the folder of the window of tabs holds a request to open one
/// more connection (the `.open` file the manager writes). The thread ends with the process.
pub fn wake_when_requests(ctx: &egui::Context, dir: PathBuf) {
    let wake = context_wake(ctx);
    let _ = std::thread::Builder::new()
        .name("ferrite-rdp-requests".to_owned())
        .spawn(move || requests_watcher(dir, &wake));
}

fn has_open_request(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "open")
        })
    })
}

fn requests_watcher(dir: PathBuf, wake: &Wake) {
    loop {
        nudge_while(|| has_open_request(&dir), wake);
        #[cfg(target_os = "macos")]
        if wait_vnode(&dir, vnode_write_flags(), || has_open_request(&dir)) {
            continue;
        }
        loop {
            std::thread::sleep(Duration::from_millis(250));
            if has_open_request(&dir) {
                break;
            }
        }
    }
}

/// Wakes the manager when a folder gets a new entry or a file in it changes. Used for the
/// list of tabs a running window of tabs publishes.
pub fn wake_when_dir_changes(ctx: &egui::Context, dir: PathBuf) {
    let wake = context_wake(ctx);
    let _ = std::thread::Builder::new()
        .name("ferrite-rdp-tabs".to_owned())
        .spawn(move || dir_changes_watcher(dir, &wake));
}

fn dir_changes_watcher(dir: PathBuf, wake: &Wake) {
    #[cfg(target_os = "macos")]
    if watch_dir_forever(&dir, wake) {
        return;
    }
    let mut modified = fs::metadata(&dir).and_then(|meta| meta.modified()).ok();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let now = fs::metadata(&dir).and_then(|meta| meta.modified()).ok();
        if now != modified {
            modified = now;
            wake();
        }
    }
}

/// Wakes the window when the child process ends. The watch blocks in the kernel, so a
/// session left open in the background costs no wakeups until it exits.
pub fn watch_child_exit(ctx: &egui::Context, pid: u32) {
    #[cfg(target_os = "macos")]
    {
        let wake = context_wake(ctx);
        let _ = std::thread::Builder::new()
            .name("ferrite-rdp-child".to_owned())
            .spawn(move || child_exit_watcher(pid, &wake));
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (ctx, pid);
    }
}

#[cfg(target_os = "macos")]
fn vnode_write_flags() -> u32 {
    libc::NOTE_WRITE
        | libc::NOTE_RENAME
        | libc::NOTE_DELETE
        | libc::NOTE_EXTEND
        | libc::NOTE_ATTRIB
        | libc::NOTE_LINK
}

/// Blocks until `condition` holds after a change in `dir`. Returns false when the kernel
/// watch could not be set up, so the caller can fall back to looking now and then.
#[cfg(target_os = "macos")]
fn wait_vnode(dir: &Path, flags: u32, mut condition: impl FnMut() -> bool) -> bool {
    use std::os::unix::io::AsRawFd as _;

    let Ok(file) = fs::File::open(dir) else {
        return false;
    };
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        return false;
    }
    let change = libc::kevent {
        ident: file.as_raw_fd() as libc::uintptr_t,
        filter: libc::EVFILT_VNODE,
        flags: libc::EV_ADD | libc::EV_ENABLE | libc::EV_CLEAR,
        fflags: flags,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    if unsafe { libc::kevent(kq, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) } < 0 {
        unsafe { libc::close(kq) };
        return false;
    }
    if condition() {
        unsafe { libc::close(kq) };
        return true;
    }
    let mut event: libc::kevent = unsafe { std::mem::zeroed() };
    let result = loop {
        let n = unsafe { libc::kevent(kq, std::ptr::null(), 0, &mut event, 1, std::ptr::null()) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break false;
        }
        if n > 0 && condition() {
            break true;
        }
    };
    unsafe { libc::close(kq) };
    result
}

#[cfg(target_os = "macos")]
fn watch_dir_forever(dir: &Path, wake: &Wake) -> bool {
    use std::os::unix::io::AsRawFd as _;

    let Ok(file) = fs::File::open(dir) else {
        return false;
    };
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        return false;
    }
    let change = libc::kevent {
        ident: file.as_raw_fd() as libc::uintptr_t,
        filter: libc::EVFILT_VNODE,
        flags: libc::EV_ADD | libc::EV_ENABLE | libc::EV_CLEAR,
        fflags: vnode_write_flags(),
        data: 0,
        udata: std::ptr::null_mut(),
    };
    if unsafe { libc::kevent(kq, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) } < 0 {
        unsafe { libc::close(kq) };
        return false;
    }
    let mut event: libc::kevent = unsafe { std::mem::zeroed() };
    loop {
        let n = unsafe { libc::kevent(kq, std::ptr::null(), 0, &mut event, 1, std::ptr::null()) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            unsafe { libc::close(kq) };
            return false;
        }
        if n > 0 {
            wake();
        }
    }
}

#[cfg(target_os = "macos")]
fn child_exit_watcher(pid: u32, wake: &Wake) {
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        wake();
        return;
    }
    let change = libc::kevent {
        ident: pid as libc::uintptr_t,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ENABLE | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    if unsafe { libc::kevent(kq, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) } < 0 {
        unsafe { libc::close(kq) };
        // The process already ended (or cannot be watched): let the manager look now.
        wake();
        return;
    }
    let mut event: libc::kevent = unsafe { std::mem::zeroed() };
    let _ = unsafe { libc::kevent(kq, std::ptr::null(), 0, &mut event, 1, std::ptr::null()) };
    unsafe { libc::close(kq) };
    wake();
}

/// Lets the window go to a desktop of its own from the green button. The session and the
/// editor run as an application without a Dock icon, and macOS gives a window of such an
/// application only a zoom from that button, not a full screen.
#[cfg(target_os = "macos")]
pub fn allow_full_screen(window: Option<&Arc<Window>>) {
    use objc2_app_kit::{NSView, NSWindowCollectionBehavior};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Some(window) = window else {
        return;
    };
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    // SAFETY: the view lives as long as the window asked for it, and the calls only read
    // the view's window and set a property of that window.
    unsafe {
        let view: &NSView = &*handle.ns_view.cast::<NSView>().as_ptr();
        if let Some(window) = view.window() {
            window.setCollectionBehavior(NSWindowCollectionBehavior::FullScreenPrimary);
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn allow_full_screen(_window: Option<&Arc<Window>>) {}

/// A monitor's rectangle in points, the space [`egui::ViewportInfo::outer_rect`] is in.
fn monitor_rect(monitor: &MonitorHandle) -> Rect {
    let scale = monitor.scale_factor() as f32;
    let position = monitor.position();
    let size = monitor.size();
    Rect::from_min_size(
        Pos2::new(position.x as f32 / scale, position.y as f32 / scale),
        Vec2::new(size.width as f32 / scale, size.height as f32 / scale),
    )
}

/// Where a window that no monitor shows any part of is put back; `None` leaves it alone.
///
/// Coordinates at or below zero are normal: a second monitor often sits above or to the
/// left of the primary one.
fn restore_position(
    window: Rect,
    monitors: &[Rect],
    primary: Option<Rect>,
    offset: Vec2,
) -> Option<Pos2> {
    if monitors.iter().any(|monitor| monitor.intersects(window)) {
        return None;
    }
    let target = primary.or_else(|| monitors.first().copied())?;
    Some(target.min + offset)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    fn rect(min_x: i32, min_y: i32, width: f32, height: f32) -> Rect {
        Rect::from_min_size(pos2(min_x as f32, min_y as f32), vec2(width, height))
    }

    fn laptop() -> Rect {
        rect(0, 0, 1512.0, 982.0)
    }
    fn monitor_above() -> Rect {
        rect(-1144, -1200, 3840.0, 1200.0)
    }
    fn monitor_left() -> Rect {
        rect(-1920, 0, 1920.0, 1080.0)
    }
    const OFFSET: Vec2 = vec2(120.0, 80.0);

    #[test]
    fn window_stays_on_monitor_above_or_left_of_the_primary() {
        // The desk this was reported on: the wide monitor sits above the laptop display.
        let monitors = [laptop(), monitor_above()];
        let on_wide_monitor = rect(-900, -1000, 700.0, 780.0);
        assert_eq!(
            restore_position(on_wide_monitor, &monitors, Some(laptop()), OFFSET),
            None
        );

        let monitors = [laptop(), monitor_left()];
        let on_left_monitor = rect(-1500, 100, 700.0, 780.0);
        assert_eq!(
            restore_position(on_left_monitor, &monitors, Some(laptop()), OFFSET),
            None
        );
    }

    #[test]
    fn visible_window_is_left_alone() {
        let monitors = [laptop(), monitor_above()];
        for window in [
            rect(100, 100, 700.0, 780.0),
            // Hanging over the edge of two monitors, title bar only.
            rect(1400, 100, 700.0, 780.0),
            rect(100, -200, 700.0, 780.0),
            rect(-20, 960, 700.0, 780.0),
        ] {
            assert_eq!(
                restore_position(window, &monitors, Some(laptop()), OFFSET),
                None,
                "{window:?}"
            );
        }
    }

    #[test]
    fn lost_window_returns_to_the_primary_monitor() {
        let monitors = [laptop(), monitor_above()];
        let lost_above_all = rect(200, -3000, 700.0, 780.0);
        let lost_right_of_all = rect(5000, 100, 700.0, 780.0);
        for window in [lost_above_all, lost_right_of_all] {
            assert_eq!(
                restore_position(window, &monitors, Some(laptop()), OFFSET),
                Some(pos2(120.0, 80.0)),
                "{window:?}"
            );
            // The order winit lists monitors in is not a promise.
            assert_eq!(
                restore_position(window, &[monitor_above(), laptop()], Some(laptop()), OFFSET),
                Some(pos2(120.0, 80.0)),
                "{window:?}"
            );
            // Without a known primary, any monitor will do.
            assert_eq!(
                restore_position(window, &[monitor_above()], None, OFFSET),
                Some(pos2(-1024.0, -1120.0)),
                "{window:?}"
            );
        }
    }

    fn info(
        inner: Option<Rect>,
        outer: Option<Rect>,
        maximized: Option<bool>,
        fullscreen: Option<bool>,
        minimized: Option<bool>,
    ) -> egui::ViewportInfo {
        egui::ViewportInfo {
            inner_rect: inner,
            outer_rect: outer,
            maximized,
            fullscreen,
            minimized,
            ..Default::default()
        }
    }

    #[test]
    fn a_normal_window_gives_its_shape_and_place() {
        let place = place_from_viewport(
            &info(
                Some(rect(100, 80, 500.0, 640.0)),
                Some(rect(100, 50, 500.0, 670.0)),
                Some(false),
                Some(false),
                Some(false),
            ),
            None,
        )
        .expect("place");
        assert_eq!(
            place,
            WindowPlace {
                width: 500.0,
                height: 640.0,
                x: 100.0,
                y: 50.0,
                maximized: false,
                fullscreen: false,
            }
        );

        // A monitor above or left of the primary gives negative coordinates; that is a
        // normal place, not one to refuse.
        let left = place_from_viewport(
            &info(
                Some(rect(-1500, 100, 700.0, 780.0)),
                Some(rect(-1500, 70, 700.0, 810.0)),
                Some(false),
                Some(false),
                None,
            ),
            None,
        )
        .expect("place");
        assert_eq!((left.x, left.y), (-1500.0, 70.0));

        // The fractions the window did not choose are rounded.
        let rounded = place_from_viewport(
            &info(
                Some(rect(100, 80, 500.04, 640.06)),
                Some(rect(100, 50, 500.04, 670.06)),
                Some(false),
                Some(false),
                Some(false),
            ),
            None,
        )
        .expect("place");
        assert_eq!(
            (rounded.width, rounded.height, rounded.x, rounded.y),
            (500.0, 640.1, 100.0, 50.0)
        );
    }

    #[test]
    fn a_maximized_or_full_screen_window_keeps_its_normal_shape() {
        let normal = WindowPlace {
            width: 500.0,
            height: 640.0,
            x: 100.0,
            y: 50.0,
            maximized: false,
            fullscreen: false,
        };
        let screen_inner = rect(0, 0, 1920.0, 1080.0);
        let screen_outer = rect(0, 0, 1920.0, 1100.0);
        let maximized = place_from_viewport(
            &info(
                Some(screen_inner),
                Some(screen_outer),
                Some(true),
                Some(false),
                Some(false),
            ),
            Some(normal),
        )
        .expect("place");
        assert_eq!(
            maximized,
            WindowPlace {
                maximized: true,
                ..normal
            }
        );

        let full = place_from_viewport(
            &info(
                Some(screen_inner),
                Some(screen_outer),
                Some(false),
                Some(true),
                Some(false),
            ),
            Some(normal),
        )
        .expect("place");
        assert_eq!(
            full,
            WindowPlace {
                fullscreen: true,
                ..normal
            }
        );
    }

    #[test]
    fn a_minimized_window_or_unknown_rectangles_say_nothing() {
        let normal = WindowPlace {
            width: 500.0,
            height: 640.0,
            x: 100.0,
            y: 50.0,
            maximized: false,
            fullscreen: false,
        };
        let inner = rect(0, 0, 500.0, 640.0);
        let outer = rect(0, -30, 500.0, 670.0);
        assert_eq!(
            place_from_viewport(
                &info(
                    Some(inner),
                    Some(outer),
                    Some(false),
                    Some(false),
                    Some(true)
                ),
                Some(normal)
            ),
            None
        );
        assert_eq!(
            place_from_viewport(
                &info(None, Some(outer), Some(false), Some(false), Some(false)),
                Some(normal)
            ),
            None
        );
        assert_eq!(
            place_from_viewport(
                &info(Some(inner), None, Some(false), Some(false), Some(false)),
                Some(normal)
            ),
            None
        );
    }

    #[test]
    fn the_place_is_kept_in_a_file_for_the_next_start() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("data").join("window.json");
        assert_eq!(load_place(&path), None);

        let place = WindowPlace {
            width: 520.0,
            height: 680.0,
            x: -900.0,
            y: 40.0,
            maximized: true,
            fullscreen: false,
        };
        save_place(&path, place).expect("save");
        assert_eq!(load_place(&path), Some(place));

        // An older or shorter file has only the shape and the place; the flags are off.
        fs::write(&path, r#"{"width":520,"height":680,"x":-900,"y":40}"#).expect("write");
        let loaded = load_place(&path).expect("loaded");
        assert_eq!(
            loaded,
            WindowPlace {
                maximized: false,
                fullscreen: false,
                ..place
            }
        );

        fs::write(&path, "not json").expect("write");
        assert_eq!(load_place(&path), None);
        fs::write(&path, r#"{"width":0,"height":680,"x":0,"y":0}"#).expect("write");
        assert_eq!(load_place(&path), None);
    }

    #[test]
    fn a_window_back_from_the_dock_is_no_longer_minimized() {
        // The flag is cleared only when the window itself is back.
        assert!(stale_minimized(Some(true), Some(false)));
        assert!(!stale_minimized(Some(true), Some(true)));
        assert!(!stale_minimized(Some(false), Some(false)));
        assert!(!stale_minimized(Some(true), None));
        assert!(!stale_minimized(None, Some(false)));
    }

    #[test]
    fn a_minimized_window_keeps_a_wake_up_scheduled() {
        assert!(should_recheck_minimized(Some(true), None));
        assert!(should_recheck_minimized(Some(false), Some(true)));
        assert!(!should_recheck_minimized(Some(false), Some(false)));
        assert!(!should_recheck_minimized(None, None));
    }

    #[test]
    fn a_minimized_viewport_requests_a_wake_up() {
        let ctx = egui::Context::default();
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0))),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .expect("the window")
            .minimized = Some(true);
        let mut output = ctx.run_ui(input, |ui| wake_while_minimized(ui.ctx(), None));
        output.textures_delta.clear();
        let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert!(delay <= MINIMIZED_RECHECK, "repaint delay was {delay:?}");
    }

    #[test]
    fn a_window_too_large_for_its_screen_is_fitted_into_it() {
        let visible = rect(1203, 1233, 1512.0, 897.0);
        let tall = WindowPlace {
            width: 396.0,
            height: 1142.0,
            x: 1350.0,
            y: 1350.0,
            maximized: false,
            fullscreen: false,
        };
        let fitted = fit_place_to_rect(tall, visible, 28.0, 396.0, 600.0);
        assert_eq!(fitted.width, 396.0);
        assert_eq!(
            fitted.height, 869.0,
            "the visible height minus the title bar"
        );
        assert_eq!(fitted.x, 1350.0);
        assert_eq!(
            fitted.y, 1233.0,
            "the outer bottom stays on the bottom edge"
        );
        assert_eq!(fitted.y + fitted.height + 28.0, visible.bottom());

        // A window that already fits is left alone.
        let fits = WindowPlace {
            width: 650.0,
            height: 620.0,
            x: 1350.0,
            y: 1350.0,
            maximized: false,
            fullscreen: false,
        };
        assert_eq!(fit_place_to_rect(fits, visible, 28.0, 396.0, 600.0), fits);

        // A place past the edge is pulled inside; the flags stay.
        let past = WindowPlace {
            width: 650.0,
            height: 620.0,
            x: 2600.0,
            y: 2100.0,
            maximized: true,
            fullscreen: false,
        };
        let pulled = fit_place_to_rect(past, visible, 28.0, 396.0, 600.0);
        assert_eq!(pulled.x, visible.right() - 650.0);
        assert_eq!(pulled.y, visible.bottom() - 648.0);
        assert!(pulled.maximized);
        assert!(!pulled.fullscreen);
    }

    #[test]
    fn without_monitors_the_window_is_not_moved() {
        let lost = rect(200, -3000, 700.0, 780.0);
        assert_eq!(restore_position(lost, &[], None, OFFSET), None);
    }

    #[cfg(target_os = "macos")]
    fn wait_for(flag: &std::sync::atomic::AtomicBool) -> bool {
        use std::sync::atomic::Ordering;
        use std::time::Instant;

        let deadline = Instant::now() + std::time::Duration::from_secs(3);
        while Instant::now() < deadline {
            if flag.load(Ordering::Acquire) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_control_watch_blocks_until_the_file_appears() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("close");
        let woken = Arc::new(AtomicBool::new(false));
        let flag = woken.clone();
        let wake: Wake = Arc::new(move || {
            flag.store(true, Ordering::Release);
        });
        let watcher_path = path.clone();
        let handle = std::thread::spawn(move || file_exists_watcher(watcher_path, &wake));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!woken.load(Ordering::Acquire));
        fs::write(&path, b"close").expect("write the control file");
        assert!(wait_for(&woken));
        fs::remove_file(&path).expect("remove the control file");
        handle.join().expect("the watcher thread ends");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_child_watch_wakes_when_the_child_ends() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let mut child = std::process::Command::new("sleep")
            .arg("0.2")
            .spawn()
            .expect("a short-lived child");
        let woken = Arc::new(AtomicBool::new(false));
        let flag = woken.clone();
        let wake: Wake = Arc::new(move || {
            flag.store(true, Ordering::Release);
        });
        let pid = child.id();
        let handle = std::thread::spawn(move || child_exit_watcher(pid, &wake));
        assert!(wait_for(&woken));
        let _ = child.wait();
        handle.join().expect("the watcher thread ends");
    }
}
