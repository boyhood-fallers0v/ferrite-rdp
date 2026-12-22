use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant, SystemTime};

use eframe::CreationContext;
use egui::{
    Align, Align2, Color32, Context, CornerRadius, CursorIcon, FontId, Frame, Image, Label, Layout,
    Margin, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, TextureOptions,
    Ui, Vec2, vec2,
};
use uuid::Uuid;

use crate::i18n::{Lang, LanguagePreference, T};
use crate::keyboard_lang;
use crate::store::{
    Accent, Appearance, CardColor, Connection, DisplayMode, OpenMode, Store, Theme,
};
use crate::tabs_app::ask_for_tab;
use crate::theme::{self, Palette};
use crate::window;

const PREVIEW_SCAN_INTERVAL: Duration = Duration::from_millis(900);
/// On the systems without a blocking watch of a child process this is how often the
/// manager looks whether a child ended. macOS wakes only when one actually ends.
#[cfg(not(target_os = "macos"))]
const CHILD_REAP_INTERVAL: Duration = Duration::from_secs(1);
const AUTOSAVE_DELAY: Duration = Duration::from_millis(500);
/// The window is written down a little after it stops moving, not on every frame of a drag.
const WINDOW_SAVE_DELAY: Duration = Duration::from_millis(400);
const TOP_BAR_HEIGHT: f32 = 64.0;
/// The narrow strip under the cards that holds the card size slider.
const FOOTER_HEIGHT: f32 = 40.0;
const CARD_SIZE_SLIDER_WIDTH: f32 = 160.0;
/// The gap between the settings panel and the edge of the window, on every side.
const SETTINGS_MARGIN: f32 = 16.0;
const SETTINGS_FRAME_MARGIN: f32 = 8.0;
/// Leaves that gap around the settings in the narrowest window.
const SETTINGS_WIDTH: f32 = MIN_WINDOW_WIDTH - 2.0 * (SETTINGS_MARGIN + SETTINGS_FRAME_MARGIN);
const BRIGHTNESS_SLIDER_WIDTH: f32 = 180.0;

/// The preview picture in a row of the narrow list.
const COMPACT_PREVIEW: Vec2 = vec2(48.0, 27.0);

/// Width of one card at this size, from the smallest tiles to the widest (`100`).
const fn card_width(card_size: u8) -> f32 {
    140.0 + (card_size as f32 - 12.0) / 88.0 * 37.0
}

const CARD_GAP: f32 = 12.0;
const CARD_FRAME_STROKE: f32 = 1.0;

/// Central panel margin on both sides, plus room for the scrollbar that floats over the cards.
const WINDOW_SIDE_PADDING: f32 = 28.0;

/// The two widest cards always fit side by side; the card frame draws its stroke outside the width.
const MIN_WINDOW_WIDTH: f32 =
    2.0 * (card_width(100) + CARD_FRAME_STROKE) + CARD_GAP + WINDOW_SIDE_PADDING;

/// The window the manager opens in: its remembered shape and place, or the first-start one.
fn manager_viewport(place: Option<window::WindowPlace>) -> egui::ViewportBuilder {
    let mut viewport = crate::viewport("Ferrite RDP")
        .with_inner_size([MIN_WINDOW_WIDTH, 780.0])
        .with_min_inner_size([MIN_WINDOW_WIDTH, 600.0]);
    if let Some(place) = place {
        let width = if place.width.is_finite() {
            place.width.clamp(MIN_WINDOW_WIDTH, 7680.0)
        } else {
            MIN_WINDOW_WIDTH
        };
        let height = if place.height.is_finite() {
            place.height.clamp(600.0, 4320.0)
        } else {
            780.0
        };
        viewport = viewport.with_inner_size([width, height]);
        if place.x.is_finite() && place.y.is_finite() {
            viewport = viewport.with_position([place.x, place.y]);
        }
        // A full-screen window keeps the shape it had before it went full screen; both flags
        // restore the state the window was left in.
        if place.fullscreen {
            viewport = viewport.with_fullscreen(true);
        } else if place.maximized {
            viewport = viewport.with_maximized(true);
        }
    }
    viewport
}

pub fn run(store_path: PathBuf, data_dir: PathBuf) -> eframe::Result {
    let window_place = window::load_place(&data_dir.join("window.json"));
    let (store, startup_error) = match Store::load_or_default(store_path.clone(), data_dir.clone())
    {
        Ok(store) => (store, None),
        Err(error) => (
            Store::empty(store_path, data_dir),
            Some(format!("{error:#}")),
        ),
    };

    let options = eframe::NativeOptions {
        viewport: manager_viewport(window_place),
        ..Default::default()
    };

    eframe::run_native(
        "Ferrite RDP",
        options,
        Box::new(move |cc| {
            crate::install_fonts(&cc.egui_ctx);
            Ok(Box::new(ManagerApp::new(cc, store, startup_error)))
        }),
    )
}

struct Notice {
    text: String,
    error: bool,
    expires: Option<Instant>,
}

struct CachedPreview {
    texture: egui::TextureHandle,
    modified: Option<SystemTime>,
}

struct ChildSession {
    connection_id: String,
    child: Child,
    control_path: PathBuf,
}

/// The one window that holds every connection opened as a tab: its process, the folder the
/// manager leaves requests in, and the file that closes it. The window lists the connections
/// it holds in that folder, for the badges of the cards.
struct TabHub {
    child: Child,
    request_dir: PathBuf,
    close_path: PathBuf,
    open: Vec<String>,
}

struct EditorState {
    draft: Connection,
    is_new: bool,
    show_password: bool,
    error: Option<String>,
    lang_guard: Option<keyboard_lang::InputSourceGuard>,
    focus_requested: bool,
}

#[derive(Default)]
struct EditorOutcome {
    save: bool,
    cancel: bool,
}

#[derive(Default)]
struct SettingsOutcome {
    close: bool,
    import: bool,
    export: bool,
    quit: bool,
}

pub struct ManagerApp {
    ctx: Context,
    store: Store,
    palette: Palette,
    applied_look: Appearance,
    lang: Lang,
    t: &'static T,
    search: String,
    previews: HashMap<String, CachedPreview>,
    brand: Option<egui::TextureHandle>,
    children: Vec<ChildSession>,
    tabs_hub: Option<TabHub>,
    /// The card a drag holds, while it holds one. Its place is chosen on release.
    dragging: Option<CardDrag>,
    editor_child: Option<Child>,
    notice: Option<Notice>,
    allow_close: bool,
    editor: Option<EditorState>,
    settings_open: bool,
    confirm_delete: Option<String>,
    import_path: String,
    import_report: Option<String>,
    export_path: String,
    export_report: Option<String>,
    last_save: Instant,
    last_preview_scan: Option<Instant>,
    last_store_mtime: Option<SystemTime>,
    /// The native window of the manager, for the state the UI library does not report.
    native_window: Option<std::sync::Arc<winit::window::Window>>,
    screen_guard: window::ScreenGuard,
    /// The last shape and place of this window, and the one already written down.
    window_place: Option<window::WindowPlace>,
    /// The place the window was started with, fitted to its screen once the window exists.
    window_restore: Option<window::WindowPlace>,
    window_place_saved: Option<window::WindowPlace>,
    /// When the changed place goes to the file, if the window stays put.
    window_save_at: Option<Instant>,
}

impl ManagerApp {
    fn new(cc: &CreationContext<'_>, store: Store, startup_error: Option<String>) -> Self {
        let lang = store.settings().language.resolve();
        let look = store.settings().appearance();
        theme::apply(&cc.egui_ctx, look);
        let palette = theme::palette(look);
        let brand = load_texture_from_png(
            &cc.egui_ctx,
            "ferrite-brand",
            include_bytes!("../assets/AppIcon.png"),
        );
        let import_path = std::env::var_os("HOME")
            .map(|home| {
                let downloads = PathBuf::from(home).join("Downloads");
                let exported = downloads.join("Windows App RDP Export");
                if exported.is_dir() {
                    exported.display().to_string()
                } else {
                    downloads.display().to_string()
                }
            })
            .unwrap_or_else(|| ".".to_owned());
        let export_path = std::env::var_os("HOME")
            .map(|home| {
                PathBuf::from(home)
                    .join("Downloads")
                    .join("Ferrite RDP Export")
                    .display()
                    .to_string()
            })
            .unwrap_or_else(|| "Ferrite RDP Export".to_owned());
        let window_place = window::load_place(&store.data_dir().join("window.json"));
        let mut app = Self {
            ctx: cc.egui_ctx.clone(),
            last_store_mtime: store.modified(),
            store,
            palette,
            applied_look: look,
            lang,
            t: lang.t(),
            search: String::new(),
            previews: HashMap::new(),
            brand,
            children: Vec::new(),
            tabs_hub: None,
            dragging: None,
            editor_child: None,
            notice: None,
            allow_close: false,
            editor: None,
            settings_open: false,
            confirm_delete: None,
            import_path,
            import_report: None,
            export_path,
            export_report: None,
            last_save: Instant::now(),
            last_preview_scan: None,
            native_window: None,
            screen_guard: window::ScreenGuard::default(),
            window_place,
            window_restore: window_place,
            window_place_saved: window_place,
            window_save_at: None,
        };
        if let Some(error) = startup_error {
            app.set_error(error);
        }
        app
    }

    fn set_error(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice {
            text: text.into(),
            error: true,
            expires: None,
        });
    }

    fn set_info(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice {
            text: text.into(),
            error: false,
            expires: Some(Instant::now() + Duration::from_secs(5)),
        });
        self.ctx.request_repaint_after(Duration::from_secs(5));
    }

    fn active_count(&self, id: &str) -> usize {
        let windows = self
            .children
            .iter()
            .filter(|child| child.connection_id == id)
            .count();
        let tabs = self
            .tabs_hub
            .as_ref()
            .map(|hub| hub.open.iter().filter(|open| *open == id).count())
            .unwrap_or(0);
        windows + tabs
    }

    fn open_new_editor(&mut self) {
        self.spawn_editor(None);
    }

    fn open_editor(&mut self, id: &str) {
        self.spawn_editor(Some(id));
    }

    fn spawn_editor(&mut self, id: Option<&str>) {
        if let Some(child) = &mut self.editor_child
            && child.try_wait().ok().flatten().is_none()
        {
            self.set_error("Connection editor is already open");
            return;
        }
        if self.store.is_dirty() && !self.save_store() {
            return;
        }
        let executable = match std::env::current_exe() {
            Ok(executable) => executable,
            Err(error) => {
                self.set_error(format!("{error}"));
                return;
            }
        };
        let mut command = Command::new(executable);
        match id {
            Some(id) => {
                command.arg("--edit").arg(id);
            }
            None => {
                command.arg("--edit-new");
            }
        }
        command.arg("--store").arg(self.store.path());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            command.creation_flags(0x0800_0000);
        }
        match command.spawn() {
            Ok(child) => {
                let pid = child.id();
                self.editor_child = Some(child);
                self.settings_open = false;
                crate::window::watch_child_exit(&self.ctx, pid);
            }
            Err(error) => {
                self.set_error(format!("{error}"));
            }
        }
    }

    fn save_editor(&mut self, editor: &EditorState) -> anyhow::Result<()> {
        let mut draft = editor.draft.clone();
        draft.host = draft.host.trim().to_owned();
        if draft.host.is_empty() {
            anyhow::bail!(self.t.host_required);
        }
        if draft.name.trim().is_empty() {
            draft.name = draft.host.clone();
        }
        self.store.upsert_connection(draft, editor.is_new);
        self.store.save()?;
        self.last_store_mtime = self.store.modified();
        Ok(())
    }

    fn spawn_session(&mut self, id: &str) {
        let Some(connection) = self.store.connection(id) else {
            self.set_error("Connection not found");
            return;
        };
        if connection.host.trim().is_empty() {
            self.set_error(self.t.host_required);
            return;
        }
        if self.store.settings().open_mode == OpenMode::Tab {
            self.open_tab(id);
            return;
        }
        self.spawn_session_window(id);
    }

    fn spawn_session_window(&mut self, id: &str) {
        let executable = match std::env::current_exe() {
            Ok(executable) => executable,
            Err(error) => {
                self.set_error(format!("{error}"));
                return;
            }
        };
        let control_dir = self.store.data_dir().join("control");
        if let Err(error) = fs::create_dir_all(&control_dir) {
            self.set_error(format!("{error}"));
            return;
        }
        let control_path = control_dir.join(format!("{}.close", Uuid::new_v4()));
        let mut command = Command::new(executable);
        command
            .arg("--session")
            .arg(id)
            .arg("--store")
            .arg(self.store.path())
            .arg("--control")
            .arg(&control_path);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            command.creation_flags(0x0800_0000);
        }
        match command.spawn() {
            Ok(child) => {
                let pid = child.id();
                self.children.push(ChildSession {
                    connection_id: id.to_owned(),
                    child,
                    control_path,
                });
                crate::window::watch_child_exit(&self.ctx, pid);
                self.ctx.request_repaint();
            }
            Err(error) => {
                self.set_error(format!("{error}"));
            }
        }
    }

    /// Opens the connection in the window of tabs, starting that window when it is not running
    /// and asking it for one more tab when it is. The window holds every tab of the session
    /// mode, so a connection opened here never gets a process of its own.
    fn open_tab(&mut self, id: &str) {
        let running = self
            .tabs_hub
            .as_mut()
            .is_some_and(|hub| matches!(hub.child.try_wait(), Ok(None)));
        if running {
            let dir = self
                .tabs_hub
                .as_ref()
                .map(|hub| hub.request_dir.clone())
                .expect("the running window of tabs");
            if let Err(error) = ask_for_tab(&dir, id) {
                self.set_error(format!("{error}"));
            }
            self.ctx.request_repaint();
            return;
        }
        if let Some(hub) = self.tabs_hub.take() {
            let _ = fs::remove_dir_all(&hub.request_dir);
        }
        self.spawn_tabs_window(id);
    }

    fn spawn_tabs_window(&mut self, id: &str) {
        let executable = match std::env::current_exe() {
            Ok(executable) => executable,
            Err(error) => {
                self.set_error(format!("{error}"));
                return;
            }
        };
        let request_dir = self
            .store
            .data_dir()
            .join("control")
            .join(format!("tabs-{}", Uuid::new_v4()));
        if let Err(error) = fs::create_dir_all(&request_dir) {
            self.set_error(format!("{error}"));
            return;
        }
        let close_path = request_dir.join("close");
        let mut command = Command::new(executable);
        command
            .arg("--tabs")
            .arg(id)
            .arg("--store")
            .arg(self.store.path())
            .arg("--control")
            .arg(&close_path)
            .arg("--control-dir")
            .arg(&request_dir);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            command.creation_flags(0x0800_0000);
        }
        match command.spawn() {
            Ok(child) => {
                let pid = child.id();
                let watched_dir = request_dir.clone();
                self.tabs_hub = Some(TabHub {
                    child,
                    request_dir,
                    close_path,
                    open: Vec::new(),
                });
                crate::window::watch_child_exit(&self.ctx, pid);
                crate::window::wake_when_dir_changes(&self.ctx, watched_dir);
                self.ctx.request_repaint();
            }
            Err(error) => {
                let _ = fs::remove_dir_all(&request_dir);
                self.set_error(format!("{error}"));
            }
        }
    }

    fn refresh_previews(&mut self) {
        let entries: Vec<(String, PathBuf, Option<SystemTime>)> = self
            .store
            .connections()
            .iter()
            .map(|connection| {
                (
                    connection.id.clone(),
                    self.store.preview_path(&connection.id),
                    self.store.preview_modified(&connection.id),
                )
            })
            .collect();

        let mut loaded = Vec::new();
        for (id, path, modified) in entries {
            let unchanged = self
                .previews
                .get(&id)
                .is_some_and(|cached| cached.modified == modified);
            if unchanged {
                continue;
            }
            if let Some(modified) = modified
                && let Some(texture) =
                    load_texture_from_path(&self.ctx, &format!("preview-{id}"), &path)
            {
                loaded.push((
                    id,
                    CachedPreview {
                        texture,
                        modified: Some(modified),
                    },
                ));
                continue;
            }
            self.previews.remove(&id);
        }
        for (id, preview) in loaded {
            self.previews.insert(id, preview);
        }
        let store = &self.store;
        self.previews.retain(|id, _| store.connection(id).is_some());
        self.last_preview_scan = Some(Instant::now());
    }

    fn reap_children(&mut self) {
        let mut exited = false;
        self.children
            .retain_mut(|session| match session.child.try_wait() {
                Ok(Some(_)) => {
                    exited = true;
                    false
                }
                Ok(None) => true,
                Err(_) => {
                    exited = true;
                    false
                }
            });
        let mut hub_exited = None;
        if let Some(hub) = &mut self.tabs_hub {
            match hub.child.try_wait() {
                Ok(Some(_)) | Err(_) => hub_exited = Some(hub.request_dir.clone()),
                Ok(None) => hub.open = read_open_tabs(&hub.request_dir),
            }
        }
        if let Some(dir) = hub_exited {
            self.tabs_hub = None;
            let _ = fs::remove_dir_all(dir);
            exited = true;
        }
        let mut editor_exited = false;
        if let Some(child) = &mut self.editor_child {
            match child.try_wait() {
                Ok(Some(_)) => {
                    self.editor_child = None;
                    editor_exited = true;
                }
                Ok(None) => {}
                Err(_) => {
                    self.editor_child = None;
                    editor_exited = true;
                }
            }
        }
        if exited || editor_exited {
            self.refresh_store_if_changed();
            self.refresh_previews();
            self.ctx.request_repaint();
        }
    }

    fn refresh_store_if_changed(&mut self) {
        if self.store.is_dirty() {
            return;
        }
        let Some(modified) = self.store.modified() else {
            return;
        };
        if self.last_store_mtime == Some(modified) {
            return;
        }
        let path = self.store.path().to_path_buf();
        let data_dir = self.store.data_dir().to_path_buf();
        if let Ok(store) = Store::load(path, data_dir) {
            self.store = store;
            self.last_store_mtime = self.store.modified();
            self.refresh_previews();
        }
    }

    fn export_connections(&mut self) {
        if self.export_path.trim().is_empty() {
            self.export_report = Some(self.t.folder_required.to_owned());
            self.set_error(self.t.folder_required);
            return;
        }
        let path = PathBuf::from(self.export_path.trim());
        match self.store.export_rdp_dir(&path) {
            Ok(report) => {
                let message = format!("{}: {}", self.t.exported, report.exported);
                self.export_report = Some(format!("{message} · {}", path.display()));
                self.set_info(message);
            }
            Err(error) => {
                self.export_report = Some(format!("{error:#}"));
                self.set_error(format!("{error:#}"));
            }
        }
    }

    /// Writes the shape and place of this window for the next start. Nothing is written when
    /// the place is the one already in the file.
    fn save_window_place(&mut self) {
        let Some(place) = self.window_place else {
            return;
        };
        if self.window_place_saved == Some(place) {
            return;
        }
        let path = self.store.data_dir().join("window.json");
        match window::save_place(&path, place) {
            Ok(()) => self.window_place_saved = Some(place),
            Err(error) => tracing::warn!(%error, "Unable to save the window place"),
        }
    }

    fn save_store(&mut self) -> bool {
        match self.store.save() {
            Ok(()) => {
                self.last_store_mtime = self.store.modified();
                true
            }
            Err(error) => {
                self.set_error(format!("{error:#}"));
                false
            }
        }
    }

    fn shutdown_children(&mut self) {
        if let Some(mut child) = self.editor_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(mut hub) = self.tabs_hub.take() {
            let _ = fs::write(&hub.close_path, b"close");
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match hub.child.try_wait() {
                    Ok(Some(_)) => break,
                    _ if Instant::now() >= deadline => {
                        let _ = hub.child.kill();
                        let _ = hub.child.wait();
                        break;
                    }
                    _ => {}
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = fs::remove_dir_all(&hub.request_dir);
        }
        if self.children.is_empty() {
            return;
        }
        for session in &self.children {
            let _ = fs::write(&session.control_path, b"close");
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let mut all_done = true;
            for session in &mut self.children {
                match session.child.try_wait() {
                    Ok(Some(_)) => {}
                    Ok(None) => all_done = false,
                    Err(_) => {}
                }
            }
            if all_done || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        for session in &mut self.children {
            let _ = session.child.kill();
            let _ = session.child.wait();
        }
        self.children.clear();
    }

    fn import_connections(&mut self) {
        if self.import_path.trim().is_empty() {
            self.import_report = Some(self.t.folder_required.to_owned());
            self.set_error(self.t.folder_required);
            return;
        }
        let path = PathBuf::from(self.import_path.trim());
        match self.store.import_rdp_dir(&path) {
            Ok(report) => {
                if report.imported > 0 {
                    self.save_store();
                }
                let message = format!("{}: {}", self.t.imported, report.imported);
                self.import_report = Some(message.clone());
                self.set_info(message);
            }
            Err(error) => {
                self.import_report = Some(format!("{error:#}"));
                self.set_error(format!("{error:#}"));
            }
        }
    }

    fn render_top_bar(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let t = self.t;
        let connections = self.store.connections().len();

        egui::Panel::top("manager_top")
            .exact_size(TOP_BAR_HEIGHT)
            .frame(Frame::new().fill(p.surface))
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin::symmetric(18, 12))
                    .show(ui, |ui| {
                        ui.horizontal_centered(|ui| {
                            if let Some(brand) = &self.brand {
                                ui.add(
                                    Image::new(brand)
                                        .fit_to_exact_size(vec2(30.0, 30.0))
                                        .corner_radius(CornerRadius::same(7)),
                                );
                            }
                            ui.add_space(4.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new("Ferrite RDP").size(17.0).strong());
                                ui.label(
                                    RichText::new(format!("{}: {}", t.connections, connections))
                                        .size(11.0)
                                        .color(p.text_weak),
                                );
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(theme::accent_button(&p, t.add)).clicked() {
                                    self.open_new_editor();
                                }
                                if ui.add(theme::secondary_button(&p, t.settings)).clicked() {
                                    self.settings_open = !self.settings_open;
                                }
                            });
                        });
                    });
            });
    }

    fn render_footer(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let mut card_size = self.store.settings().card_size;
        egui::Panel::bottom("manager_footer")
            .exact_size(FOOTER_HEIGHT)
            .frame(Frame::new().fill(p.surface))
            .show(ui, |ui| {
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.max_rect().top(),
                    Stroke::new(1.0, p.border),
                );
                ui.horizontal_centered(|ui| {
                    // Centered by hand: the box is far narrower than the footer.
                    let box_width = CARD_SIZE_SLIDER_WIDTH + 16.0;
                    ui.add_space(((ui.available_width() - box_width) / 2.0).max(0.0));
                    slider_box(ui, &p, CARD_SIZE_SLIDER_WIDTH, 28.0, |ui| {
                        ui.add(egui::Slider::new(&mut card_size, 0..=100).show_value(false))
                    })
                    .on_hover_text(self.t.card_size)
                });
            });
        if card_size != self.store.settings().card_size {
            self.store.settings_mut().card_size = card_size;
            self.ctx.request_repaint_after(AUTOSAVE_DELAY);
        }
    }

    fn render_connections(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let t = self.t;
        let default_color = self.store.settings().card_color;
        let card_size = self.store.settings().card_size;
        let mut actions = Vec::new();
        // The cards of this frame, in reading order, and the one a drag took hold of.
        let mut cards: Vec<(String, Rect)> = Vec::new();
        let mut drag_started: Option<(String, bool)> = None;

        egui::CentralPanel::default().show(ui, |ui| {
            ScrollArea::vertical()
                .id_salt("connections_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(14.0);

                    Frame::new()
                        .fill(p.surface_alt)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.search)
                                    .frame(Frame::NONE)
                                    .hint_text(t.search)
                                    .desired_width(f32::INFINITY),
                            );
                        });
                    ui.add_space(14.0);

                    let search = self.search.trim().to_lowercase();
                    let filtered: Vec<Connection> = self
                        .store
                        .connections()
                        .iter()
                        .filter(|connection| {
                            search.is_empty()
                                || format!(
                                    "{} {} {}",
                                    connection.name, connection.host, connection.username
                                )
                                .to_lowercase()
                                .contains(&search)
                        })
                        .cloned()
                        .collect();
                    let active: HashMap<String, usize> = self
                        .store
                        .connections()
                        .iter()
                        .map(|connection| {
                            (connection.id.clone(), self.active_count(&connection.id))
                        })
                        .collect();

                    if filtered.is_empty() {
                        ui.add_space(50.0);
                        ui.vertical_centered(|ui| {
                            ui.heading(if self.store.connections().is_empty() {
                                t.empty_title
                            } else {
                                t.no_results
                            });
                            ui.add_space(6.0);
                            if self.store.connections().is_empty() {
                                ui.label(RichText::new(t.empty_text).size(12.5).color(p.text_weak));
                                ui.add_space(12.0);
                                if ui.add(theme::accent_button(&p, t.create)).clicked() {
                                    actions.push(("".to_owned(), CardAction::Add));
                                }
                            }
                        });
                    } else if card_size <= 12 {
                        for connection in &filtered {
                            let texture = self
                                .previews
                                .get(&connection.id)
                                .map(|preview| preview.texture.clone());
                            let outcome = compact_card(
                                ui,
                                &p,
                                connection,
                                texture.as_ref(),
                                active.get(&connection.id).copied().unwrap_or(0),
                                t,
                                connection.color.unwrap_or(default_color),
                            );
                            if outcome.drag_started && search.is_empty() {
                                drag_started = Some((connection.id.clone(), false));
                            }
                            cards.push((connection.id.clone(), outcome.rect));
                            if let Some(action) = outcome.action {
                                actions.push((connection.id.clone(), action));
                            }
                            ui.add_space(4.0);
                        }
                    } else {
                        let available = ui.available_width();
                        let target = card_width(card_size);
                        let columns = (((available + CARD_GAP) / (target + CARD_GAP)).floor()
                            as usize)
                            .max(1);
                        let columns = columns.min(6);
                        egui::Grid::new("connections_grid")
                            .num_columns(columns)
                            .spacing([CARD_GAP, CARD_GAP])
                            .show(ui, |ui| {
                                for (index, connection) in filtered.iter().enumerate() {
                                    let texture = self
                                        .previews
                                        .get(&connection.id)
                                        .map(|preview| preview.texture.clone());
                                    let outcome = tile_card(
                                        ui,
                                        &p,
                                        connection,
                                        texture.as_ref(),
                                        target,
                                        active.get(&connection.id).copied().unwrap_or(0),
                                        t,
                                        connection.color.unwrap_or(default_color),
                                    );
                                    if outcome.drag_started && search.is_empty() {
                                        drag_started = Some((connection.id.clone(), true));
                                    }
                                    cards.push((connection.id.clone(), outcome.rect));
                                    if let Some(action) = outcome.action {
                                        actions.push((connection.id.clone(), action));
                                    }
                                    if (index + 1) % columns == 0 {
                                        ui.end_row();
                                    }
                                }
                            });
                    }
                    ui.add_space(24.0);
                });
        });

        if let Some((id, grid)) = drag_started {
            self.dragging = Some(CardDrag { id, grid });
        }
        self.advance_card_drag(ui, &cards);

        for (id, action) in actions {
            match action {
                CardAction::Add => self.open_new_editor(),
                CardAction::Connect => {
                    if !id.is_empty() {
                        self.spawn_session(&id);
                    }
                }
                CardAction::Edit => {
                    if !id.is_empty() {
                        self.open_editor(&id);
                    }
                }
                CardAction::Color(color) => {
                    if self.store.set_card_color(&id, color) {
                        self.save_store();
                        self.ctx.request_repaint();
                    }
                }
                CardAction::Duplicate => {
                    if self.store.duplicate_connection(&id).is_some() {
                        self.save_store();
                        self.set_info(self.t.duplicate_created);
                    }
                }
                CardAction::Delete => {
                    if !id.is_empty() {
                        self.confirm_delete = Some(id);
                    }
                }
            }
        }
    }

    /// Follows a dragged card: while the pointer is down it shows where the card would land,
    /// and on release it moves the card there and saves the new order.
    fn advance_card_drag(&mut self, ui: &Ui, cards: &[(String, Rect)]) {
        let Some(drag) = self.dragging.as_ref().map(|drag| CardDrag {
            id: drag.id.clone(),
            grid: drag.grid,
        }) else {
            return;
        };
        let still_there = cards.iter().any(|(id, _)| id == &drag.id);
        let pointer = ui.input(|input| input.pointer.latest_pos());
        let released = ui.input(|input| input.pointer.any_released());
        let down = ui.input(|input| input.pointer.any_down());
        let cancelled = ui.input(|input| input.key_pressed(egui::Key::Escape));
        if !still_there || cancelled || !self.search.trim().is_empty() {
            self.dragging = None;
            return;
        }
        // The button was let go where this window could not see it: the drag ends as it was.
        if !down && !released {
            self.dragging = None;
            return;
        }
        let Some(pointer) = pointer else {
            self.dragging = None;
            return;
        };
        let target = card_drop_target(cards, &drag.id, pointer, drag.grid);

        if released {
            if let Some(target) = target {
                let visible: Vec<&(String, Rect)> =
                    cards.iter().filter(|(id, _)| id != &drag.id).collect();
                let before = visible.get(target.slot).map(|(id, _)| id.as_str());
                if self.store.move_connection_before(&drag.id, before) {
                    self.save_store();
                    self.ctx.request_repaint();
                }
            }
            self.dragging = None;
            return;
        }

        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        if let Some((_, rect)) = cards.iter().find(|(id, _)| id == &drag.id) {
            ui.painter().rect_stroke(
                *rect,
                CornerRadius::same(12),
                Stroke::new(2.0, self.palette.accent),
                StrokeKind::Inside,
            );
        }
        if let Some(target) = target {
            paint_drop_marker(ui, target, drag.grid, self.palette.accent);
        }
    }

    fn render_settings_modal(&mut self, ctx: &Context) -> SettingsOutcome {
        let mut outcome = SettingsOutcome::default();
        if !self.settings_open {
            return outcome;
        }
        let p = self.palette;
        let t = self.t;
        let mut look_changed = false;
        let panel = Frame::new()
            .fill(p.surface)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(CornerRadius::same(10))
            .shadow(p.shadow)
            .inner_margin(Margin::same(SETTINGS_FRAME_MARGIN as i8));
        let modal = egui::Modal::new(egui::Id::unique("settings_modal")).frame(panel);
        modal.show(ctx, |ui| {
            ui.set_width(SETTINGS_WIDTH);
            // The panel keeps its margin to the window, whatever the window's height.
            let height =
                ui.ctx().content_rect().height() - 2.0 * (SETTINGS_MARGIN + SETTINGS_FRAME_MARGIN);
            ui.set_max_height(height.max(200.0));
            theme::header(ui, &p, t.settings, |ui| {
                if ui.add(theme::secondary_button(&p, t.close)).clicked() {
                    outcome.close = true;
                }
            });
            // The body lies on the page background, like the cards of the editor window,
            // and scrolls under the header.
            Frame::new()
                .fill(p.bg)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ScrollArea::vertical()
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            Frame::new()
                                .fill(p.surface)
                                .stroke(Stroke::new(1.0, p.border))
                                .corner_radius(CornerRadius::same(12))
                                .inner_margin(Margin::same(16))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.label(section_title(t.sessions));
                                    ui.add_space(8.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(t.open_mode);
                                        for mode in OpenMode::ALL {
                                            let selected = self.store.settings().open_mode == mode;
                                            let label = match mode {
                                                OpenMode::Window => t.open_window,
                                                OpenMode::Tab => t.open_tab,
                                            };
                                            if ui.selectable_label(selected, label).clicked() {
                                                self.store.settings_mut().open_mode = mode;
                                            }
                                        }
                                    });
                                });
                            ui.add_space(10.0);
                            Frame::new()
                                .fill(p.surface)
                                .stroke(Stroke::new(1.0, p.border))
                                .corner_radius(CornerRadius::same(12))
                                .inner_margin(Margin::same(16))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.label(section_title(t.appearance));
                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        ui.label(t.theme);
                                        for theme in [Theme::Light, Theme::Dark] {
                                            let selected = self.store.settings().theme == theme;
                                            let label =
                                                if theme.is_dark() { t.dark } else { t.light };
                                            if ui.selectable_label(selected, label).clicked() {
                                                self.store.settings_mut().theme = theme;
                                                look_changed = true;
                                            }
                                        }
                                    });
                                    ui.add_space(8.0);
                                    // Wraps in a language with a long label instead of running past the card.
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(t.dark_brightness);
                                        let changed = slider_box(
                                            ui,
                                            &p,
                                            BRIGHTNESS_SLIDER_WIDTH,
                                            28.0,
                                            |ui| {
                                                ui.add(
                                                    egui::Slider::new(
                                                        &mut self
                                                            .store
                                                            .settings_mut()
                                                            .dark_brightness,
                                                        0..=100,
                                                    )
                                                    .show_value(false),
                                                )
                                            },
                                        )
                                        .changed();
                                        if changed {
                                            look_changed = true;
                                        }
                                    });
                                    ui.add_space(8.0);
                                    ui.label(t.accent_color);
                                    let selected_accent = Accent::ALL
                                        .iter()
                                        .position(|accent| *accent == self.store.settings().accent);
                                    let accent_colors =
                                        Accent::ALL.map(|accent| accent.color(p.dark));
                                    if let Some(index) = theme::swatch_row(
                                        ui,
                                        &p,
                                        &accent_colors,
                                        selected_accent,
                                        p.text,
                                    ) {
                                        self.store.settings_mut().accent = Accent::ALL[index];
                                        look_changed = true;
                                    }
                                    ui.add_space(8.0);
                                    ui.label(t.default_card_color);
                                    let selected_card = CardColor::ALL.iter().position(|color| {
                                        *color == self.store.settings().card_color
                                    });
                                    let card_colors =
                                        CardColor::ALL.map(|color| theme::card_fill(&p, color));
                                    if let Some(index) = theme::swatch_row(
                                        ui,
                                        &p,
                                        &card_colors,
                                        selected_card,
                                        p.accent,
                                    ) {
                                        self.store.settings_mut().card_color =
                                            CardColor::ALL[index];
                                    }
                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        ui.label(t.language);
                                        egui::ComboBox::from_id_salt("language_select")
                                            .selected_text(self.store.settings().language.label(t))
                                            .show_ui(ui, |ui| {
                                                for preference in LanguagePreference::ALL {
                                                    let selected = self.store.settings().language
                                                        == preference;
                                                    if ui
                                                        .selectable_label(
                                                            selected,
                                                            preference.label(t),
                                                        )
                                                        .clicked()
                                                    {
                                                        self.store.settings_mut().language =
                                                            preference;
                                                    }
                                                }
                                            });
                                    });
                                    ui.add_space(10.0);
                                    Frame::new()
                                        .fill(p.surface)
                                        .stroke(Stroke::new(1.0, p.border))
                                        .corner_radius(CornerRadius::same(12))
                                        .inner_margin(Margin::same(16))
                                        .show(ui, |ui| {
                                            ui.set_min_width(ui.available_width());
                                            ui.label(section_title(t.clipboard));
                                            ui.add_space(6.0);
                                            let settings = self.store.settings_mut();
                                            ui.checkbox(
                                                &mut settings.clipboard_enabled,
                                                t.clipboard_sync,
                                            );
                                            ui.add_enabled_ui(cfg!(target_os = "macos"), |ui| {
                                                ui.checkbox(
                                                    &mut settings.map_cmd_to_ctrl,
                                                    t.cmd_ctrl,
                                                );
                                            });
                                        });
                                    ui.add_space(10.0);
                                    Frame::new()
                                        .fill(p.surface)
                                        .stroke(Stroke::new(1.0, p.border))
                                        .corner_radius(CornerRadius::same(12))
                                        .inner_margin(Margin::same(16))
                                        .show(ui, |ui| {
                                            ui.set_min_width(ui.available_width());
                                            ui.label(section_title(t.transfer));
                                            ui.add_space(4.0);
                                            ui.label(
                                                RichText::new(t.import_hint)
                                                    .size(11.0)
                                                    .color(p.text_weak),
                                            );
                                            ui.add_space(8.0);
                                            ui.label(
                                                RichText::new(t.import_from)
                                                    .size(12.0)
                                                    .color(p.text_weak),
                                            );
                                            ui.add_space(4.0);
                                            // The button first, so the field takes what is left
                                            // of the narrow window. A fixed height keeps the
                                            // card from stretching down the whole panel.
                                            ui.allocate_ui_with_layout(
                                                vec2(ui.available_width(), 28.0),
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if ui
                                                        .add(theme::accent_button(&p, t.import))
                                                        .clicked()
                                                    {
                                                        outcome.import = true;
                                                    }
                                                    ui.add(
                                                        TextEdit::singleline(&mut self.import_path)
                                                            .desired_width(f32::INFINITY),
                                                    );
                                                },
                                            );
                                            if let Some(report) = &self.import_report {
                                                ui.add_space(4.0);
                                                ui.label(
                                                    RichText::new(report)
                                                        .size(11.0)
                                                        .color(p.text_weak),
                                                );
                                            }
                                            ui.add_space(10.0);
                                            ui.label(
                                                RichText::new(t.export_to)
                                                    .size(12.0)
                                                    .color(p.text_weak),
                                            );
                                            ui.add_space(4.0);
                                            ui.allocate_ui_with_layout(
                                                vec2(ui.available_width(), 28.0),
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if ui
                                                        .add(theme::secondary_button(&p, t.export))
                                                        .clicked()
                                                    {
                                                        outcome.export = true;
                                                    }
                                                    ui.add(
                                                        TextEdit::singleline(&mut self.export_path)
                                                            .desired_width(f32::INFINITY),
                                                    );
                                                },
                                            );
                                            if let Some(report) = &self.export_report {
                                                ui.add_space(4.0);
                                                ui.label(
                                                    RichText::new(report)
                                                        .size(11.0)
                                                        .color(p.text_weak),
                                                );
                                            }
                                        });
                                });
                            ui.add_space(10.0);
                            Frame::new()
                                .fill(p.surface)
                                .stroke(Stroke::new(1.0, p.border))
                                .corner_radius(CornerRadius::same(12))
                                .inner_margin(Margin::same(16))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.label(section_title(t.application));
                                    ui.add_space(8.0);
                                    ui.label(
                                        RichText::new(format!(
                                            "{} {} · {}",
                                            t.version,
                                            env!("CARGO_PKG_VERSION"),
                                            self.store.path().display()
                                        ))
                                        .size(11.0)
                                        .color(p.text_weak),
                                    );
                                    ui.add_space(8.0);
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(t.quit_app).color(p.danger),
                                            )
                                            .fill(p.surface)
                                            .stroke(Stroke::new(1.0, p.border)),
                                        )
                                        .clicked()
                                    {
                                        outcome.quit = true;
                                    }
                                });
                        });
                });
        });
        // The new look is applied at the start of the next frame.
        if look_changed {
            self.ctx.request_repaint();
        }
        outcome
    }

    fn render_delete_modal(&mut self, ctx: &Context) {
        let Some(id) = self.confirm_delete.clone() else {
            return;
        };
        let p = self.palette;
        let t = self.t;
        let name = self
            .store
            .connection(&id)
            .map(|connection| connection.display_name().to_owned())
            .unwrap_or_default();
        let mut close = false;
        let mut delete = false;
        egui::Modal::new(egui::Id::unique("delete_connection")).show(ctx, |ui| {
            ui.heading(t.delete_title);
            ui.add_space(6.0);
            ui.label(format!("{}: {}", t.delete_named, name));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new(t.delete).color(p.danger))
                            .fill(p.surface)
                            .stroke(Stroke::new(1.0, p.border)),
                    )
                    .clicked()
                {
                    delete = true;
                    close = true;
                }
                if ui.add(theme::secondary_button(&p, t.cancel)).clicked() {
                    close = true;
                }
            });
        });
        if delete {
            self.store.remove_connection(&id);
            self.save_store();
            self.set_info(t.deleted);
        }
        if close {
            self.confirm_delete = None;
        }
    }

    fn show_editor(&mut self, ctx: &Context) {
        let Some(mut editor) = self.editor.take() else {
            return;
        };
        let p = self.palette;
        let t = self.t;
        let title = format!(
            "{} — Ferrite RDP",
            if editor.is_new {
                t.new_connection
            } else {
                editor.draft.display_name()
            }
        );
        let id = egui::ViewportId::from_hash_of(("connection_editor", editor.draft.id.clone()));
        let builder = egui::ViewportBuilder::default()
            .with_title(title)
            .with_active(true)
            .with_inner_size([580.0, 760.0])
            .with_min_inner_size([500.0, 600.0]);

        let outcome = ctx.show_viewport_immediate(id, builder, |ui, _| {
            let mut outcome = EditorOutcome::default();
            if ui.ctx().input(|input| input.viewport().close_requested()) {
                outcome.cancel = true;
            }
            if editor.focus_requested {
                let focused = ui
                    .ctx()
                    .input(|input| input.viewport().focused.unwrap_or(false));
                if focused {
                    editor.focus_requested = false;
                } else {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
                }
            }
            egui::Panel::top("editor_header")
                .exact_size(64.0)
                .show(ui, |ui| {
                    Frame::new()
                        .fill(p.surface)
                        .inner_margin(Margin::symmetric(16, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(if editor.is_new {
                                        t.new_connection
                                    } else {
                                        t.edit_connection
                                    })
                                    .size(20.0)
                                    .strong(),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(theme::accent_button(&p, t.save)).clicked() {
                                        outcome.save = true;
                                    }
                                    if ui.add(theme::secondary_button(&p, t.cancel)).clicked() {
                                        outcome.cancel = true;
                                    }
                                });
                            });
                        });
                });
            egui::CentralPanel::default().show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin::symmetric(16, 8))
                    .show(ui, |ui| {
                        ScrollArea::vertical()
                            .id_salt("editor_scroll")
                            .max_height(ui.available_height())
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_max_width((ui.available_width() - 10.0).max(320.0));
                                Frame::new()
                                    .fill(p.surface)
                                    .stroke(Stroke::new(1.0, p.border))
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(Margin::same(16))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.label(section_title(t.main_section));
                                        ui.add_space(8.0);
                                        egui::Grid::new("editor_main")
                                            .num_columns(2)
                                            .spacing([14.0, 9.0])
                                            .show(ui, |ui| {
                                                ui.label(t.name);
                                                ui.add(
                                                    TextEdit::singleline(&mut editor.draft.name)
                                                        .desired_width(f32::INFINITY),
                                                );
                                                ui.end_row();
                                                ui.label(t.server);
                                                ui.horizontal(|ui| {
                                                    ui.add(
                                                        TextEdit::singleline(
                                                            &mut editor.draft.host,
                                                        )
                                                        .hint_text("host / IP")
                                                        .desired_width(220.0),
                                                    );
                                                    ui.label(t.port);
                                                    ui.add(
                                                        egui::DragValue::new(
                                                            &mut editor.draft.port,
                                                        )
                                                        .range(1..=65535),
                                                    );
                                                });
                                                ui.end_row();
                                                ui.label(t.username);
                                                ui.add(
                                                    TextEdit::singleline(
                                                        &mut editor.draft.username,
                                                    )
                                                    .desired_width(f32::INFINITY),
                                                );
                                                ui.end_row();
                                                ui.label(t.domain);
                                                ui.add(
                                                    TextEdit::singleline(&mut editor.draft.domain)
                                                        .desired_width(f32::INFINITY),
                                                );
                                                ui.end_row();
                                                ui.label(t.password);
                                                ui.horizontal_wrapped(|ui| {
                                                    let response = ui.add(
                                                        TextEdit::singleline(
                                                            &mut editor.draft.password,
                                                        )
                                                        .password(!editor.show_password)
                                                        .hint_text(t.password_hint)
                                                        .desired_width(220.0),
                                                    );
                                                    keyboard_lang::ensure_english(
                                                        &mut editor.lang_guard,
                                                        response.has_focus(),
                                                    );
                                                    ui.checkbox(
                                                        &mut editor.show_password,
                                                        t.show_password,
                                                    );
                                                    if ui.button(t.paste).clicked()
                                                        && let Ok(mut clipboard) =
                                                            arboard::Clipboard::new()
                                                        && let Ok(text) = clipboard.get_text()
                                                    {
                                                        editor.draft.password = text;
                                                    }
                                                });
                                                ui.end_row();
                                            });
                                        ui.add_space(6.0);
                                        ui.label(
                                            RichText::new(t.password_saved)
                                                .size(11.0)
                                                .color(p.text_weak),
                                        );
                                    });

                                ui.add_space(10.0);
                                Frame::new()
                                    .fill(p.surface)
                                    .stroke(Stroke::new(1.0, p.border))
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(Margin::same(16))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.label(section_title(t.display));
                                        ui.add_space(8.0);
                                        ui.horizontal(|ui| {
                                            for mode in [DisplayMode::Dynamic, DisplayMode::Fixed] {
                                                let label = match mode {
                                                    DisplayMode::Dynamic => t.dynamic,
                                                    DisplayMode::Fixed => t.fixed,
                                                };
                                                if ui
                                                    .selectable_label(
                                                        editor.draft.display_mode == mode,
                                                        label,
                                                    )
                                                    .clicked()
                                                {
                                                    editor.draft.display_mode = mode;
                                                }
                                            }
                                        });
                                        ui.add_space(8.0);
                                        if editor.draft.display_mode == DisplayMode::Dynamic {
                                            ui.horizontal(|ui| {
                                                ui.label(t.start_size);
                                                ui.add(
                                                    egui::DragValue::new(
                                                        &mut editor.draft.window_width,
                                                    )
                                                    .range(640.0..=3840.0)
                                                    .speed(1.0),
                                                );
                                                ui.label("×");
                                                ui.add(
                                                    egui::DragValue::new(
                                                        &mut editor.draft.window_height,
                                                    )
                                                    .range(480.0..=2160.0)
                                                    .speed(1.0),
                                                );
                                            });
                                        } else {
                                            ui.horizontal(|ui| {
                                                ui.label(t.resolution);
                                                ui.add(
                                                    egui::DragValue::new(
                                                        &mut editor.draft.desktop_width,
                                                    )
                                                    .range(640..=7680)
                                                    .speed(1.0),
                                                );
                                                ui.label("×");
                                                ui.add(
                                                    egui::DragValue::new(
                                                        &mut editor.draft.desktop_height,
                                                    )
                                                    .range(480..=4320)
                                                    .speed(1.0),
                                                );
                                            });
                                        }
                                    });

                                ui.add_space(10.0);
                                Frame::new()
                                    .fill(p.surface)
                                    .stroke(Stroke::new(1.0, p.border))
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(Margin::same(16))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.label(section_title(t.security));
                                        ui.add_space(6.0);
                                        ui.checkbox(
                                            &mut editor.draft.allow_invalid_cert,
                                            t.allow_invalid,
                                        );
                                        ui.label(
                                            RichText::new(t.invalid_hint)
                                                .size(11.0)
                                                .color(p.warning),
                                        );
                                    });

                                ui.add_space(10.0);
                                Frame::new()
                                    .fill(p.surface)
                                    .stroke(Stroke::new(1.0, p.border))
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(Margin::same(16))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.label(section_title(t.notes));
                                        ui.add_space(6.0);
                                        ui.add(
                                            TextEdit::multiline(&mut editor.draft.notes)
                                                .desired_width(f32::INFINITY)
                                                .desired_rows(4),
                                        );
                                    });
                                if let Some(error) = &editor.error {
                                    ui.add_space(8.0);
                                    ui.colored_label(p.danger, error);
                                }
                            });
                    });
            });
            outcome
        });

        if outcome.cancel {
            self.editor = None;
            return;
        }
        if outcome.save {
            match self.save_editor(&editor) {
                Ok(()) => {
                    self.editor = None;
                    self.set_info(t.saved);
                }
                Err(error) => {
                    editor.error = Some(format!("{error:#}"));
                    self.editor = Some(editor);
                }
            }
        } else {
            self.editor = Some(editor);
        }
    }

    fn render_notice(&mut self, ui: &Ui) {
        let Some(notice) = &self.notice else {
            return;
        };
        let mut dismiss = false;
        egui::Area::new(egui::Id::unique("manager_notice"))
            .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -(FOOTER_HEIGHT + 12.0)])
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                Frame::new()
                    .fill(self.palette.surface)
                    .stroke(Stroke::new(
                        1.0,
                        if notice.error {
                            self.palette.danger
                        } else {
                            self.palette.border
                        },
                    ))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(14, 10))
                    .shadow(self.palette.shadow)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&notice.text).size(12.5).color(
                                if notice.error {
                                    self.palette.danger
                                } else {
                                    self.palette.text
                                },
                            ));
                            if ui.small_button("×").clicked() {
                                dismiss = true;
                            }
                        });
                    });
            });
        if dismiss {
            self.notice = None;
        }
    }
}

/// The connections the window of tabs holds, as it wrote them down for the manager.
fn read_open_tabs(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("tabs"))
        .map(|text| {
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

impl eframe::App for ManagerApp {
    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        let now = Instant::now();
        let notice_expires = self.notice.as_ref().and_then(|notice| notice.expires);
        if let Some(expires) = notice_expires {
            if now >= expires {
                self.notice = None;
            } else {
                ctx.request_repaint_after(expires.saturating_duration_since(now));
            }
        }

        self.screen_guard
            .keep(ctx, frame.winit_window(), vec2(120.0, 80.0));
        window::wake_while_minimized(ctx, frame.winit_window());
        self.native_window = frame.winit_window().cloned();
        // egui does not see the window come back from the Dock on macOS; its "minimized" flag
        // stays true and eframe then runs only the logic, leaving the window frozen.
        if window::stale_minimized(
            ctx.input(|input| input.viewport().minimized),
            frame
                .winit_window()
                .and_then(|window| window.is_minimized()),
        ) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.request_repaint();
        }

        // A window that was made taller than the screen it was left on does not fit there, and
        // macOS then opens it on another screen. Fit the saved place into the screen it was
        // on and put the window there again.
        let mut restored_now = false;
        if let Some(restore) = self.window_restore
            && let Some(window) = self.native_window.as_ref()
        {
            self.window_restore = None;
            if !restore.maximized && !restore.fullscreen {
                let scale = window.scale_factor() as f32;
                if scale.is_finite() && scale > 0.0 {
                    let title_bar = ((window.outer_size().height as f32
                        - window.inner_size().height as f32)
                        / scale)
                        .max(0.0);
                    if let Some(fitted) =
                        window::fit_place_to_screens(restore, title_bar, MIN_WINDOW_WIDTH, 600.0)
                    {
                        let inner = window.inner_size();
                        let outer = window.outer_position().ok();
                        let matches = outer.is_some_and(|outer| {
                            (outer.x as f32 / scale - fitted.x).abs() < 1.0
                                && (outer.y as f32 / scale - fitted.y).abs() < 1.0
                                && (inner.width as f32 / scale - fitted.width).abs() < 1.0
                                && (inner.height as f32 / scale - fitted.height).abs() < 1.0
                        });
                        if !matches {
                            let _ = window.request_inner_size(winit::dpi::LogicalSize::new(
                                fitted.width as f64,
                                fitted.height as f64,
                            ));
                            window.set_outer_position(winit::dpi::LogicalPosition::new(
                                fitted.x as f64,
                                fitted.y as f64,
                            ));
                            restored_now = true;
                            ctx.request_repaint_after(Duration::from_millis(100));
                        }
                        self.window_place = Some(fitted);
                        if self.window_place != self.window_place_saved {
                            self.window_save_at = Some(Instant::now() + WINDOW_SAVE_DELAY);
                        }
                    }
                }
            }
        }

        let mut viewport = ctx.input(|input| input.viewport().clone());
        // On macOS egui reports the maximized and full-screen state only while the window is
        // created; what the user chose since has to come from the native window.
        if let Some((maximized, fullscreen)) = window::native_window_state(frame.winit_window()) {
            viewport.maximized = Some(maximized);
            viewport.fullscreen = Some(fullscreen);
        }
        if !restored_now
            && let Some(place) = window::place_from_viewport(&viewport, self.window_place)
            && self.window_place != Some(place)
        {
            self.window_place = Some(place);
            self.window_save_at = Some(now + WINDOW_SAVE_DELAY);
        }
        if let Some(at) = self.window_save_at {
            if now >= at {
                self.window_save_at = None;
                self.save_window_place();
            } else {
                // eframe drops a repaint request whose pass number is too old by the time it
                // fires; asking again each frame keeps the wait alive until the deadline.
                ctx.request_repaint_after(at.saturating_duration_since(now));
            }
        }

        if ctx.input(|input| input.viewport().close_requested()) && !self.allow_close {
            self.save_window_place();
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            // On macOS egui never refreshes its "minimized" flag after window creation, so a
            // window hidden with that command stays "minimized" for egui after coming back from
            // the Dock and stops accepting the ui. Hiding the window itself leaves the flag
            // alone; eframe notices the window is back through its occlusion state.
            #[cfg(target_os = "macos")]
            if let Some(window) = frame.winit_window() {
                window.set_minimized(true);
            }
            #[cfg(not(target_os = "macos"))]
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            self.set_info("Dock");
        }

        let resolved_language = self.store.settings().language.resolve();
        if resolved_language != self.lang {
            self.lang = resolved_language;
            self.t = resolved_language.t();
        }
        let look = self.store.settings().appearance();
        if look != self.applied_look {
            self.applied_look = look;
            theme::apply(ctx, look);
            self.palette = theme::palette(look);
        }

        if self.store.is_dirty() && self.last_save.elapsed() >= AUTOSAVE_DELAY && self.save_store()
        {
            self.last_save = Instant::now();
        }

        // A child that ends or a tab that opens wakes the window through its watch; the
        // list is looked at only when a frame happens for a real reason.
        let waits_for_child =
            !self.children.is_empty() || self.tabs_hub.is_some() || self.editor_child.is_some();
        if waits_for_child {
            self.reap_children();
        }
        if self
            .last_preview_scan
            .is_none_or(|last| last.elapsed() >= PREVIEW_SCAN_INTERVAL)
        {
            self.refresh_previews();
            self.refresh_store_if_changed();
        }

        #[cfg(not(target_os = "macos"))]
        if waits_for_child {
            ctx.request_repaint_after(CHILD_REAP_INTERVAL);
        }
        #[cfg(target_os = "macos")]
        let _ = waits_for_child;
        if self.store.is_dirty() {
            ctx.request_repaint_after(AUTOSAVE_DELAY);
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.render_top_bar(ui);
        self.render_footer(ui);
        self.render_connections(ui);
        let settings_outcome = self.render_settings_modal(ui.ctx());
        if settings_outcome.import {
            self.import_connections();
        }
        if settings_outcome.export {
            self.export_connections();
        }
        if settings_outcome.close {
            self.settings_open = false;
        }
        if settings_outcome.quit {
            self.save_store();
            self.allow_close = true;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.render_delete_modal(ui.ctx());
        self.show_editor(ui.ctx());
        self.render_notice(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // The last frame may have come before the last move of the window, so the place is
        // read from the window itself here.
        if let Some(place) =
            window::place_from_window(self.native_window.as_ref(), self.window_place)
        {
            self.window_place = Some(place);
        }
        self.save_window_place();
        self.save_store();
        self.shutdown_children();
    }
}

#[derive(Clone, Copy)]
enum CardAction {
    Add,
    Connect,
    Edit,
    /// Gives the card its own color, or `None` for the default one.
    Color(Option<CardColor>),
    Duplicate,
    Delete,
}

/// A card being dragged to another place in the list.
struct CardDrag {
    id: String,
    /// The grid, where a card is dropped to the left or right of another; the narrow list,
    /// where it is dropped above or below.
    grid: bool,
}

/// Where a dragged card would land: next to `card`, before or after it. `slot` counts the
/// cards without the dragged one, so it is the index the card would have among them.
struct DropTarget {
    slot: usize,
    card: Rect,
    after: bool,
}

/// What a card says to the page around it.
struct CardOutcome {
    action: Option<CardAction>,
    rect: Rect,
    drag_started: bool,
}

fn section_title(text: &str) -> RichText {
    RichText::new(text).size(13.5).strong()
}

/// A block on the page background, for sliders that sit on a surface of the same color
/// as their rail and handle: the footer and the settings card.
fn slider_box<R>(
    ui: &mut Ui,
    p: &Palette,
    width: f32,
    height: f32,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    ui.allocate_ui_with_layout(
        vec2(width + 16.0, height),
        Layout::top_down(Align::Min),
        |ui| {
            Frame::new()
                .fill(p.bg)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.spacing_mut().slider_width = width;
                    ui.spacing_mut().interact_size.y = 22.0;
                    add_contents(ui)
                })
                .inner
        },
    )
    .inner
}

fn active_dot(ui: &mut Ui, p: &Palette, count: usize) {
    let (rect, response) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, p.success);
    if count > 0 {
        response.on_hover_text(format!("{count}"));
    }
}

fn compact_card(
    ui: &mut Ui,
    p: &Palette,
    connection: &Connection,
    texture: Option<&egui::TextureHandle>,
    active: usize,
    t: &T,
    card_color: CardColor,
) -> CardOutcome {
    let inner = theme::card_frame(p, false, card_color)
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                match texture {
                    Some(texture) => {
                        ui.add(
                            Image::new(texture)
                                .fit_to_exact_size(COMPACT_PREVIEW)
                                .corner_radius(CornerRadius::same(7)),
                        );
                    }
                    None => placeholder(ui, p, connection, COMPACT_PREVIEW),
                }
                card_title(ui, p, connection, active, 13.0, |ui| {
                    ui.label(
                        RichText::new(connection.endpoint())
                            .size(11.0)
                            .color(p.text_weak),
                    )
                });
            });
        });
    let id = ui.make_persistent_id(("connection-compact", &connection.id));
    let response = ui.interact(inner.response.rect, id, Sense::click_and_drag());
    let drag_started = response.drag_started();
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
        ui.painter().rect_stroke(
            inner.response.rect,
            CornerRadius::same(12),
            Stroke::new(1.0, p.accent),
            StrokeKind::Inside,
        );
    }
    CardOutcome {
        action: card_action(&response, p, connection, t),
        rect: inner.response.rect,
        drag_started,
    }
}

#[allow(clippy::too_many_arguments)]
fn tile_card(
    ui: &mut Ui,
    p: &Palette,
    connection: &Connection,
    texture: Option<&egui::TextureHandle>,
    width: f32,
    active: usize,
    t: &T,
    card_color: CardColor,
) -> CardOutcome {
    let inner = theme::card_frame(p, false, card_color).show(ui, |ui| {
        ui.vertical(|ui| {
            ui.set_width((width - 20.0).max(100.0));
            let preview_width = (width - 20.0).max(100.0);
            let preview_height = preview_width * 9.0 / 16.0;
            match texture {
                Some(texture) => {
                    ui.add(
                        Image::new(texture)
                            .fit_to_exact_size(vec2(preview_width, preview_height))
                            .corner_radius(CornerRadius::same(8)),
                    );
                }
                None => placeholder(ui, p, connection, vec2(preview_width, preview_height)),
            }
            ui.add_space(6.0);
            card_title(ui, p, connection, active, 14.0, |_| {});
            ui.label(
                RichText::new(connection.endpoint())
                    .size(11.0)
                    .color(p.text_weak),
            );
            // The note in one line under the address, the whole of it on hover. A card without
            // a note keeps the empty line: a row of cards is all of one height.
            let note = connection
                .notes
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if note.is_empty() {
                // Measured like a painted line, so both cards come out the same height.
                let text = FontId::proportional(11.0);
                let line = ui
                    .painter()
                    .layout_no_wrap("x".to_owned(), text, Color32::PLACEHOLDER)
                    .rect
                    .height();
                ui.add_space(line);
            } else {
                ui.add(Label::new(RichText::new(note).size(11.0).color(p.text_weak)).truncate())
                    .on_hover_text(&connection.notes);
            }
        });
    });
    let id = ui.make_persistent_id(("connection-tile", &connection.id));
    let response = ui.interact(inner.response.rect, id, Sense::click_and_drag());
    let drag_started = response.drag_started();
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
        ui.painter().rect_stroke(
            inner.response.rect,
            CornerRadius::same(12),
            Stroke::new(1.2, p.accent),
            StrokeKind::Inside,
        );
    }
    CardOutcome {
        action: card_action(&response, p, connection, t),
        rect: inner.response.rect,
        drag_started,
    }
}

/// The title row of a card: what `trailing` puts at the right end, the dot of the running
/// sessions, then the connection's name in the width that is left, cut short when it is long.
fn card_title<R>(
    ui: &mut Ui,
    p: &Palette,
    connection: &Connection,
    active: usize,
    text_size: f32,
    trailing: impl FnOnce(&mut Ui) -> R,
) -> R {
    let name = connection.display_name();
    // One text line tall, however much room the grid cell around the card leaves: with room
    // to spare, the name would drift to the middle of it and push the rest of the card down.
    let text = FontId::proportional(text_size);
    let line = ui
        .painter()
        .layout_no_wrap(name.to_owned(), text, Color32::PLACEHOLDER)
        .rect
        .height();
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), line),
        Layout::right_to_left(Align::Center),
        |ui| {
            let trailing = trailing(ui);
            if active > 0 {
                active_dot(ui, p, active);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(Label::new(RichText::new(name).size(text_size).strong()).truncate());
            });
            trailing
        },
    )
    .inner
}

/// Where a card dragged by `drag_id` would go when it is let go at `pointer`.
///
/// The nearest card to the pointer is the neighbour, and the pointer decides the side: in the
/// grid, left or right of the card, above or below it; in the narrow list, above or below.
/// `None` means the pointer is not near the cards or is over the dragged card itself.
fn card_drop_target(
    cards: &[(String, Rect)],
    drag_id: &str,
    pointer: Pos2,
    grid: bool,
) -> Option<DropTarget> {
    let (_, drag_rect) = cards.iter().find(|(id, _)| id == drag_id)?;
    if drag_rect.contains(pointer) {
        return None;
    }
    let visible: Vec<&(String, Rect)> = cards.iter().filter(|(id, _)| id != drag_id).collect();
    if visible.is_empty() {
        return None;
    }
    let area = visible
        .iter()
        .fold(Rect::NOTHING, |area, (_, rect)| area.union(*rect));
    if !area.expand(16.0).contains(pointer) {
        return None;
    }
    let (index, (_, rect)) =
        visible
            .iter()
            .enumerate()
            .min_by(|(_, (_, left)), (_, (_, right))| {
                distance_to_rect(pointer, *left).total_cmp(&distance_to_rect(pointer, *right))
            })?;
    let after = if grid {
        if pointer.x > rect.right() {
            true
        } else if pointer.x < rect.left() {
            false
        } else if pointer.y > rect.bottom() {
            true
        } else if pointer.y < rect.top() {
            false
        } else {
            pointer.x > rect.center().x
        }
    } else {
        pointer.y > rect.center().y
    };
    Some(DropTarget {
        slot: index + usize::from(after),
        card: *rect,
        after,
    })
}

fn distance_to_rect(point: Pos2, rect: Rect) -> f32 {
    let dx = (rect.left() - point.x).max(point.x - rect.right()).max(0.0);
    let dy = (rect.top() - point.y).max(point.y - rect.bottom()).max(0.0);
    (dx * dx + dy * dy).sqrt()
}

/// The line between the cards where the dragged one would go.
fn paint_drop_marker(ui: &Ui, target: DropTarget, grid: bool, color: Color32) {
    let rect = if grid {
        let x = if target.after {
            target.card.right() + 1.0
        } else {
            target.card.left() - 3.0
        };
        Rect::from_min_size(
            Pos2::new(x, target.card.top()),
            vec2(2.0, target.card.height()),
        )
    } else {
        let y = if target.after {
            target.card.bottom() + 1.0
        } else {
            target.card.top() - 3.0
        };
        Rect::from_min_size(
            Pos2::new(target.card.left(), y),
            vec2(target.card.width(), 2.0),
        )
    };
    ui.painter().rect_filled(rect, CornerRadius::same(1), color);
}

fn card_action(
    response: &egui::Response,
    p: &Palette,
    connection: &Connection,
    t: &T,
) -> Option<CardAction> {
    let mut action = None;
    if response.double_clicked() {
        action = Some(CardAction::Connect);
    }
    response.context_menu(|ui| {
        if ui.button(t.connect).clicked() {
            action = Some(CardAction::Connect);
            ui.close();
        }
        if ui.button(t.edit).clicked() {
            action = Some(CardAction::Edit);
            ui.close();
        }
        ui.menu_button(t.card_color, |ui| {
            if ui
                .selectable_label(connection.color.is_none(), t.color_default)
                .clicked()
            {
                action = Some(CardAction::Color(None));
                ui.close();
            }
            let colors = CardColor::ALL.map(|color| theme::card_fill(p, color));
            let selected = CardColor::ALL
                .iter()
                .position(|color| Some(*color) == connection.color);
            if let Some(index) = theme::swatch_row(ui, p, &colors, selected, p.accent) {
                action = Some(CardAction::Color(Some(CardColor::ALL[index])));
                ui.close();
            }
        });
        ui.separator();
        if ui.button(t.duplicate).clicked() {
            action = Some(CardAction::Duplicate);
            ui.close();
        }
        if ui
            .button(RichText::new(t.delete).color(Color32::from_rgb(217, 48, 37)))
            .clicked()
        {
            action = Some(CardAction::Delete);
            ui.close();
        }
    });
    action
}

fn placeholder(ui: &mut Ui, p: &Palette, connection: &Connection, size: Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(7), p.preview_bg);
    let initial = connection
        .display_name()
        .chars()
        .next()
        .unwrap_or('R')
        .to_uppercase()
        .to_string();
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        initial,
        FontId::proportional((size.y * 0.34).clamp(14.0, 46.0)),
        p.accent,
    );
}

fn load_texture_from_png(
    ctx: &egui::Context,
    name: &str,
    bytes: &[u8],
) -> Option<egui::TextureHandle> {
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
    Some(ctx.load_texture(name.to_owned(), color, TextureOptions::LINEAR))
}

fn load_texture_from_path(
    ctx: &egui::Context,
    name: &str,
    path: &std::path::Path,
) -> Option<egui::TextureHandle> {
    let bytes = fs::read(path).ok()?;
    load_texture_from_png(ctx, name, &bytes)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::LanguagePreference;
    use crate::store::Settings;
    use crate::uitest::{
        click, click_with, drag, fill_at, frame, frame_raw, is_click_target, pictures, text_rect,
        texts, widget_rects,
    };
    use eframe::App as _;
    use egui::{
        Event, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, RawInput, Rect, Shape,
        TouchPhase, pos2,
    };
    use std::path::Path;

    const WINDOW: Vec2 = vec2(MIN_WINDOW_WIDTH, 600.0);
    /// Where the cards stop and the footer begins.
    const FOOTER_TOP: f32 = 600.0 - FOOTER_HEIGHT;

    /// A manager with three connections, built the way eframe builds it.
    fn manager(dir: &Path, language: LanguagePreference, card_size: u8) -> (Context, ManagerApp) {
        let ctx = Context::default();
        crate::install_fonts(&ctx);
        let mut store = Store::empty(dir.join("connections.json"), dir.join("data"));
        for name in ["One", "Two", "Three"] {
            let id = store.add_connection();
            let connection = store.connection_mut(&id).expect("connection");
            connection.name = name.to_owned();
            connection.host = format!("{}.example.com", name.to_lowercase());
        }
        let settings = store.settings_mut();
        settings.language = language;
        settings.card_size = card_size;
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        (ctx, ManagerApp::new(&creation, store, None))
    }

    /// The cards at `card_size`, left to right, top to bottom. A card takes a click and a
    /// drag, so it is not the click-only target of a button.
    fn card_rects(ctx: &Context, card_size: u8) -> Vec<Rect> {
        // The card frame paints its stroke outside the content, on both sides.
        let width = card_width(card_size) + 2.0;
        widget_rects(ctx, |widget| {
            (widget.sense.senses_click() || widget.sense.senses_drag())
                && (widget.rect.width() - width).abs() < 1.0
                && widget.rect.height() > 40.0
        })
    }

    /// The rail of the slider that is `width` wide.
    fn slider_rect(ctx: &Context, width: f32) -> Rect {
        let mut sliders = widget_rects(ctx, |widget| {
            widget.sense.senses_drag()
                && !widget.sense.senses_click()
                && (widget.rect.width() - width).abs() < 1.0
        });
        assert_eq!(sliders.len(), 1, "{sliders:?}");
        sliders.remove(0)
    }

    /// The color squares of the painted frame.
    fn swatches(ctx: &Context) -> Vec<Rect> {
        widget_rects(ctx, |widget| {
            is_click_target(widget) && widget.rect.width() == 26.0 && widget.rect.height() == 26.0
        })
    }

    /// A point on a card that no child of the card covers.
    fn card_corner(card: Rect) -> Pos2 {
        pos2(card.left() + 5.0, card.bottom() - 5.0)
    }

    /// The swatches on the first row below `top`.
    fn row_under(squares: &[Rect], top: f32) -> Vec<Rect> {
        let first = squares
            .iter()
            .map(|rect| rect.top())
            .filter(|rect_top| *rect_top > top)
            .reduce(f32::min)
            .expect("a swatch row below the label");
        squares
            .iter()
            .copied()
            .filter(|rect| rect.top() == first)
            .collect()
    }

    /// The rows of the narrow list, top to bottom.
    fn compact_rows(ctx: &Context) -> Vec<Rect> {
        widget_rects(ctx, |widget| {
            (widget.sense.senses_click() || widget.sense.senses_drag())
                && widget.rect.width() > 300.0
                && widget.rect.height() >= 40.0
                && widget.rect.top() > TOP_BAR_HEIGHT
                && widget.rect.bottom() < FOOTER_TOP
        })
    }

    /// One frame of the manager with the window the way the system reports it.
    #[allow(clippy::too_many_arguments)]
    fn frame_with_window(
        ctx: &Context,
        app: &mut ManagerApp,
        inner: Option<Rect>,
        outer: Option<Rect>,
        maximized: bool,
        fullscreen: bool,
        minimized: bool,
    ) {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1024.0, 768.0))),
            ..Default::default()
        };
        let viewport = input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .expect("the window");
        viewport.inner_rect = inner;
        viewport.outer_rect = outer;
        viewport.maximized = Some(maximized);
        viewport.fullscreen = Some(fullscreen);
        viewport.minimized = Some(minimized);
        frame_raw(ctx, app, input);
    }

    /// The names of the manager's connections, in the order they are listed.
    fn connection_names(app: &ManagerApp) -> Vec<String> {
        app.store
            .connections()
            .iter()
            .map(|connection| connection.name.clone())
            .collect()
    }

    /// The ids of the manager's connections, in the order they are listed.
    fn connection_ids(app: &ManagerApp) -> Vec<String> {
        app.store
            .connections()
            .iter()
            .map(|connection| connection.id.clone())
            .collect()
    }

    /// What `draw` paints in a box of `size` at the top left of an empty window.
    fn painted_in(size: Vec2, draw: impl FnOnce(&mut Ui)) -> Vec<Shape> {
        let ctx = Context::default();
        crate::install_fonts(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            ..Default::default()
        };
        // `run_ui` takes a closure it may call more than once; `draw` runs once.
        let mut draw = Some(draw);
        let mut output = ctx.run_ui(input, |ui| {
            if let Some(draw) = draw.take() {
                ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), draw);
            }
        });
        output.textures_delta.clear();
        output
            .shapes
            .into_iter()
            .map(|clipped| clipped.shape)
            .collect()
    }

    /// Whether the text painted at `rect` is cut short with an ellipsis.
    fn is_elided(shapes: &[Shape], rect: Rect) -> bool {
        fn walk(shape: &Shape, rect: Rect, found: &mut Option<bool>) {
            match shape {
                Shape::Text(text) => {
                    if text.galley.rect.translate(text.pos.to_vec2()) == rect {
                        *found = Some(text.galley.elided);
                    }
                }
                Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, rect, found)),
                _ => {}
            }
        }
        let mut found = None;
        shapes
            .iter()
            .for_each(|shape| walk(shape, rect, &mut found));
        found.unwrap_or(false)
    }

    /// The circles and rectangles painted in `color`.
    fn filled(shapes: &[Shape], color: Color32) -> Vec<Rect> {
        fn walk(shape: &Shape, color: Color32, found: &mut Vec<Rect>) {
            match shape {
                Shape::Circle(circle) if circle.fill == color => {
                    found.push(Rect::from_center_size(
                        circle.center,
                        vec2(circle.radius * 2.0, circle.radius * 2.0),
                    ))
                }
                Shape::Rect(rect) if rect.fill == color => found.push(rect.rect),
                Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, color, found)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        shapes
            .iter()
            .for_each(|shape| walk(shape, color, &mut found));
        found
    }

    /// The texts painted inside `rect`, in the order they were painted.
    fn texts_in(painted: &[(String, Rect)], rect: Rect) -> Vec<(String, Rect)> {
        painted
            .iter()
            .filter(|(_, text)| rect.contains(text.center()))
            .cloned()
            .collect()
    }

    #[test]
    fn window_is_a_quarter_narrower_than_before() {
        // The window was 704 pt wide, then 528; the widest card 330 pt, then 243.
        assert_eq!(MIN_WINDOW_WIDTH, 528.0 * 0.75);
        assert_eq!(card_width(100), 177.0);
    }

    #[test]
    fn the_preview_in_a_row_stays_small() {
        // A small picture beside the name, not a second tile view.
        assert_eq!(COMPACT_PREVIEW, vec2(48.0, 27.0));
    }

    #[test]
    fn count_is_in_the_header_and_slider_in_the_footer() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::Ru, 55);
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));

        let count = text_rect(&painted, "Подключения: 3").expect("connection count");
        assert!(count.bottom() <= TOP_BAR_HEIGHT, "{count:?}");
        // A lone control in the middle of the footer: no label under it or above it.
        let rail = slider_rect(&ctx, CARD_SIZE_SLIDER_WIDTH);
        assert!(
            rail.top() >= FOOTER_TOP && rail.bottom() <= WINDOW.y,
            "{rail:?}"
        );
        assert!((rail.center().x - WINDOW.x / 2.0).abs() < 1.0, "{rail:?}");
        assert!(text_rect(&painted, "Размер карточек").is_none());
        assert!(text_rect(&painted, "Все подключения").is_none());
    }

    #[test]
    fn two_largest_cards_fit_at_minimum_width_in_every_language() {
        for language in LanguagePreference::ALL {
            if language == LanguagePreference::System {
                continue;
            }
            let dir = tempfile::tempdir().expect("tempdir");
            let (ctx, mut app) = manager(dir.path(), language, 100);
            let t = language.resolve().t();
            let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));

            // The header keeps its left and right halves apart.
            let title = text_rect(&painted, "Ferrite RDP").expect("title");
            let settings = text_rect(&painted, t.settings).expect("settings button");
            let add = text_rect(&painted, t.add).expect("add button");
            for rect in [title, settings, add] {
                assert!(
                    rect.left() >= 0.0 && rect.right() <= MIN_WINDOW_WIDTH,
                    "{language:?}: {rect:?}"
                );
            }
            assert!(title.right() <= settings.left(), "{language:?}");
            assert!(settings.right() <= add.left(), "{language:?}");

            // Two widest cards share a row above the footer, the third wraps.
            let cards = card_rects(&ctx, 100);
            assert_eq!(cards.len(), 3, "{language:?}: {cards:?}");
            assert!((cards[0].top() - cards[1].top()).abs() < 0.5, "{cards:?}");
            assert!(cards[1].right() <= MIN_WINDOW_WIDTH, "{cards:?}");
            assert!(cards[1].bottom() <= FOOTER_TOP, "{cards:?}");
            assert!(cards[2].top() > cards[0].top(), "{cards:?}");

            let rail = slider_rect(&ctx, CARD_SIZE_SLIDER_WIDTH);
            assert!(
                rail.top() >= FOOTER_TOP && rail.bottom() <= WINDOW.y,
                "{language:?}: {rail:?}"
            );
        }
    }

    #[test]
    fn notices_show_above_the_footer() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::Ru, 55);
        app.set_info("Сохранено");
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        let notice = text_rect(&painted, "Сохранено").expect("notice");
        assert!(notice.bottom() <= FOOTER_TOP, "{notice:?}");
    }

    #[test]
    fn footer_slider_resizes_cards() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::En, 55);
        frame(&ctx, &mut app, WINDOW, Vec::new());
        let before = card_rects(&ctx, 55);
        assert_eq!(before.len(), 3, "{before:?}");
        let rail = slider_rect(&ctx, CARD_SIZE_SLIDER_WIDTH);
        assert!(rail.top() >= FOOTER_TOP, "{rail:?}");

        drag(
            &ctx,
            &mut app,
            WINDOW,
            rail.center(),
            pos2(rail.right(), rail.center().y),
        );

        let card_size = app.store.settings().card_size;
        assert!(card_size > 55, "{card_size}");
        frame(&ctx, &mut app, WINDOW, Vec::new());
        let after = card_rects(&ctx, card_size);
        assert_eq!(after.len(), 3, "{after:?}");
        assert!(after[0].width() > before[0].width());
    }

    #[test]
    fn settings_fit_the_narrowest_window_in_every_language() {
        for language in LanguagePreference::ALL {
            if language == LanguagePreference::System {
                continue;
            }
            let dir = tempfile::tempdir().expect("tempdir");
            let (ctx, mut app) = manager(dir.path(), language, 55);
            app.settings_open = true;
            // A long real path would stick out of its field, which scrolls it; the test is
            // about the labels and the buttons, not about the text inside the field.
            app.import_path = "/rdp/in".to_owned();
            app.export_path = "/rdp/out".to_owned();
            // Tall enough for every card, including the files and the application at the end.
            let window = vec2(MIN_WINDOW_WIDTH, 1800.0);
            let painted = texts(&frame(&ctx, &mut app, window, Vec::new()));
            let t = language.resolve().t();

            // The brightness slider is beside its label or under it, never on it.
            let brightness = text_rect(&painted, t.dark_brightness).expect("brightness label");
            let rail = slider_rect(&ctx, BRIGHTNESS_SLIDER_WIDTH);
            assert!(
                brightness.bottom() <= rail.top() || brightness.right() <= rail.left(),
                "{language:?}: {brightness:?} {rail:?}"
            );
            for (text, rect) in &painted {
                assert!(
                    rect.left() >= 0.0 && rect.right() <= window.x,
                    "{language:?}: {text:?} {rect:?}"
                );
            }
        }
    }

    #[test]
    fn settings_customize_the_theme_live() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::En, 55);
        app.settings_open = true;
        // Tall enough for the look card, which the sessions card above it no longer fits under.
        let window = vec2(MIN_WINDOW_WIDTH, 1000.0);

        let painted = texts(&frame(&ctx, &mut app, window, Vec::new()));
        let dark = text_rect(&painted, "Dark").expect("dark theme option");
        let brightness = text_rect(&painted, "Dark theme brightness").expect("brightness label");
        let accent = text_rect(&painted, "Accent color").expect("accent label");
        let card_color = text_rect(&painted, "Default card color").expect("card color label");
        assert!(
            dark.bottom() < brightness.top()
                && brightness.bottom() < accent.top()
                && accent.bottom() < card_color.top()
        );

        // Dark theme.
        click(&ctx, &mut app, window, dark.center());
        assert_eq!(app.store.settings().theme, Theme::Dark);
        frame(&ctx, &mut app, window, Vec::new());
        assert!(app.palette.dark);
        assert!(app.palette.bg.r() >= 40, "{:?}", app.palette.bg);

        // Brightness all the way down, then all the way up.
        let rail = slider_rect(&ctx, BRIGHTNESS_SLIDER_WIDTH);
        let from = rail.center();
        drag(&ctx, &mut app, window, from, pos2(0.0, from.y));
        assert_eq!(app.store.settings().dark_brightness, 0);
        frame(&ctx, &mut app, window, Vec::new());
        assert_eq!(app.palette.bg, Color32::from_rgb(16, 17, 20));
        drag(&ctx, &mut app, window, from, pos2(window.x, from.y));
        assert_eq!(app.store.settings().dark_brightness, 100);
        frame(&ctx, &mut app, window, Vec::new());
        assert_eq!(app.palette.bg, Color32::from_rgb(64, 65, 68));

        // The swatch rows, each right under its label: the accent, then the card color.
        let squares = swatches(&ctx);
        let accents = row_under(&squares, accent.bottom());
        assert_eq!(accents.len(), Accent::ALL.len(), "{squares:?}");
        click(&ctx, &mut app, window, accents[2].center());
        assert_eq!(app.store.settings().accent, Accent::Teal);
        frame(&ctx, &mut app, window, Vec::new());
        assert_eq!(app.palette.accent, Accent::Teal.color(true));

        let colors = row_under(&squares, card_color.bottom());
        assert_eq!(colors.len(), CardColor::ALL.len(), "{squares:?}");
        click(&ctx, &mut app, window, colors[2].center());
        assert_eq!(app.store.settings().card_color, CardColor::Green);
    }

    #[test]
    fn a_card_gets_its_own_color_from_the_context_menu() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::Ru, 55);
        frame(&ctx, &mut app, WINDOW, Vec::new());
        let cards = card_rects(&ctx, 55);
        let second = app.store.connections()[1].id.clone();

        // Right-click the second card, open "Card color", take the third color.
        click_with(
            &ctx,
            &mut app,
            WINDOW,
            cards[1].center(),
            PointerButton::Secondary,
        );
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        let color_item = text_rect(&painted, "Цвет карточки").expect("color menu item");
        click(&ctx, &mut app, WINDOW, color_item.center());
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        let option = text_rect(&painted, "По умолчанию").expect("default color option");
        let colors = swatches(&ctx);
        assert_eq!(colors.len(), CardColor::ALL.len(), "{colors:?}");
        // The squares come in a row under the option.
        assert!(colors[0].top() >= option.bottom(), "{option:?} {colors:?}");
        click(&ctx, &mut app, WINDOW, colors[2].center());

        // Only that card changed, and it is saved right away like the other card actions.
        let connection = app.store.connection(&second).expect("connection");
        assert_eq!(connection.color, Some(CardColor::Green));
        assert_eq!(app.store.settings().card_color, CardColor::Neutral);
        let saved = Store::load(dir.path().join("connections.json"), dir.path().join("data"))
            .expect("saved store");
        assert_eq!(
            saved.connection(&second).expect("connection").color,
            Some(CardColor::Green)
        );
        // The pick closes the whole menu.
        let painted = frame(&ctx, &mut app, WINDOW, Vec::new());
        assert!(
            text_rect(&texts(&painted), "Удалить").is_none(),
            "menu still open"
        );
        let green = theme::card_fill(&app.palette, CardColor::Green);
        let neutral = theme::card_fill(&app.palette, CardColor::Neutral);
        assert!(fill_at(&painted, card_corner(cards[1]), green));
        assert!(!fill_at(&painted, card_corner(cards[1]), neutral));
        assert!(fill_at(&painted, card_corner(cards[0]), neutral));
        assert!(!fill_at(&painted, card_corner(cards[0]), green));

        // The narrow list draws its row in the card's color too.
        app.search = "two".to_owned();
        app.store.settings_mut().card_size = 8;
        let painted = frame(&ctx, &mut app, WINDOW, Vec::new());
        let rows = widget_rects(&ctx, |widget| {
            (widget.sense.senses_click() || widget.sense.senses_drag())
                && widget.rect.width() > 300.0
                && widget.rect.height() >= 40.0
                && widget.rect.top() > TOP_BAR_HEIGHT
                && widget.rect.bottom() < FOOTER_TOP
        });
        let row = rows.last().copied().expect("the compact card");
        assert!(row.bottom() <= FOOTER_TOP, "{rows:?}");
        assert!(fill_at(&painted, card_corner(row), green));
        app.search.clear();
        app.store.settings_mut().card_size = 55;

        // "Default" returns the card to the shared color.
        click_with(
            &ctx,
            &mut app,
            WINDOW,
            cards[1].center(),
            PointerButton::Secondary,
        );
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        let color_item = text_rect(&painted, "Цвет карточки").expect("color menu item");
        click(&ctx, &mut app, WINDOW, color_item.center());
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        let option = text_rect(&painted, "По умолчанию").expect("default color option");
        click(&ctx, &mut app, WINDOW, option.center());
        assert_eq!(
            app.store.connection(&second).expect("connection").color,
            None
        );
        click(
            &ctx,
            &mut app,
            WINDOW,
            pos2(WINDOW.x / 2.0, FOOTER_TOP - 20.0),
        );
        let painted = frame(&ctx, &mut app, WINDOW, Vec::new());
        assert!(fill_at(&painted, card_corner(cards[1]), neutral));
    }

    #[test]
    fn a_card_shows_its_note() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::En, 100);
        let ids = connection_ids(&app);
        app.store.connection_mut(&ids[1]).expect("connection").notes =
            "  Accountants, floor 2  ".to_owned();
        app.store.connection_mut(&ids[2]).expect("connection").notes =
            "A note that is far too long for one line of the card\nand goes on".to_owned();

        // Tall enough for the second row of cards, with the note under the address.
        let painted_shapes = frame(&ctx, &mut app, vec2(MIN_WINDOW_WIDTH, 780.0), Vec::new());
        let painted = texts(&painted_shapes);
        let cards = card_rects(&ctx, 100);
        assert_eq!(cards.len(), 3, "{cards:?}");
        let lines = |card: Rect| -> Vec<String> {
            texts_in(&painted, card)
                .into_iter()
                .map(|(text, _)| text)
                .collect()
        };

        // Without a note: the letter of the picture, the name, the address, and nothing more.
        assert_eq!(lines(cards[0]), ["O", "One", "one.example.com"]);
        // The empty line stays, so the two cards of the row are the same height.
        assert_eq!(cards[0].height(), cards[1].height(), "{cards:?}");
        assert_eq!(
            texts_in(&painted, cards[0])[2].1.top(),
            texts_in(&painted, cards[1])[2].1.top()
        );
        // The note is one trimmed line under the address.
        assert_eq!(
            lines(cards[1]),
            ["T", "Two", "two.example.com", "Accountants, floor 2"]
        );
        // A note that does not fit is cut short with an ellipsis, inside its card.
        let long = texts_in(&painted, cards[2]);
        assert_eq!(long.len(), 4, "{long:?}");
        assert!(long[3].0.starts_with("A note that"), "{long:?}");
        assert!(is_elided(&painted_shapes, long[3].1), "{long:?}");
        assert!(long[3].1.right() <= cards[2].right(), "{long:?}");
    }

    #[test]
    fn cards_are_the_same_height_whatever_their_name_and_note() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::En, 100);
        app.store.add_connection();
        let ids = connection_ids(&app);
        let long_name = "A name far too long for the card it is drawn in";
        let long_note = "A note that is far too long for one line of the card\nand goes on";
        for (id, (name, note)) in ids.iter().zip([
            ("One", ""),
            (long_name, ""),
            ("Three", long_note),
            (long_name, long_note),
        ]) {
            let connection = app.store.connection_mut(id).expect("connection");
            connection.name = name.to_owned();
            connection.notes = note.to_owned();
        }
        app.store.connection_mut(&ids[3]).expect("connection").host = "four.example.com".to_owned();

        // Two rows of two cards, with every combination of a long name and a note.
        let size = vec2(MIN_WINDOW_WIDTH, 780.0);
        frame(&ctx, &mut app, size, Vec::new());
        let cards = card_rects(&ctx, 100);
        assert_eq!(cards.len(), 4, "{cards:?}");
        let shapes = frame(&ctx, &mut app, size, Vec::new());
        for card in &cards[1..] {
            assert!(
                (card.height() - cards[0].height()).abs() < 0.01,
                "{cards:?}"
            );
        }
        // The names of a row start on one line, and so do the addresses.
        let painted = texts(&shapes);
        for pair in [&cards[..2], &cards[2..]] {
            let first = texts_in(&painted, pair[0]);
            let second = texts_in(&painted, pair[1]);
            assert_eq!(first[1].1.top(), second[1].1.top(), "{first:?} {second:?}");
            assert_eq!(first[2].1.top(), second[2].1.top(), "{first:?} {second:?}");
        }
        // The long names are really cut short, ellipsis and all.
        for card in [&cards[1], &cards[3]] {
            let name = texts_in(&painted, *card).remove(1);
            assert!(is_elided(&shapes, name.1), "{name:?}");
        }
    }

    #[test]
    fn compact_rows_show_a_preview_left_of_the_name() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::En, 10);
        let ids = connection_ids(&app);
        app.store.connection_mut(&ids[2]).expect("connection").name =
            "A name far too long for the row".to_owned();
        // A saved preview of the first connection, where the manager looks for it.
        let path = app.store.preview_path(&ids[0]);
        fs::create_dir_all(path.parent().expect("previews dir")).expect("previews dir");
        image::RgbaImage::from_pixel(160, 90, image::Rgba([200, 32, 64, 255]))
            .save(&path)
            .expect("preview");

        let painted_shapes = frame(&ctx, &mut app, WINDOW, Vec::new());
        let painted_texts = texts(&painted_shapes);
        let rows = compact_rows(&ctx);
        assert_eq!(rows.len(), 3, "{rows:?}");
        let preview = app
            .previews
            .get(&ids[0])
            .expect("the preview is loaded")
            .texture
            .id();
        let addresses = ["one.example.com", "two.example.com", "three.example.com"];

        for (index, row) in rows.iter().copied().enumerate() {
            // One small picture at the left of the row: the preview, or the letter tile.
            let thumb = if index == 0 {
                let mut found: Vec<Rect> = pictures(&painted_shapes)
                    .into_iter()
                    .filter(|(_, texture)| *texture == preview)
                    .map(|(rect, _)| rect)
                    .collect();
                assert_eq!(found.len(), 1, "{found:?}");
                found.remove(0)
            } else {
                let mut found: Vec<Rect> = filled(&painted_shapes, app.palette.preview_bg)
                    .into_iter()
                    .filter(|rect| row.contains_rect(*rect))
                    .collect();
                assert_eq!(found.len(), 1, "row {index}: {found:?}");
                found.remove(0)
            };
            assert!((thumb.size() - COMPACT_PREVIEW).length() < 1.0, "{thumb:?}");
            assert!(row.contains_rect(thumb), "row {index}: {thumb:?} {row:?}");
            // Small: the picture leaves the row as high as it was without it.
            assert!(row.height() <= 48.0, "row {index}: {row:?}");
            // The name comes after the picture, the address after the name. The address is
            // painted first, so the texts are read from the left.
            let mut after: Vec<Rect> = painted_texts
                .iter()
                .filter(|(_, rect)| {
                    rect.left() >= thumb.right()
                        && rect.top() >= row.top()
                        && row.contains_rect(*rect)
                })
                .map(|(_, rect)| *rect)
                .collect();
            assert_eq!(after.len(), 2, "row {index}: {after:?}");
            after.sort_by(|left, right| left.left().total_cmp(&right.left()));
            assert!(
                after[0].right() <= after[1].left(),
                "row {index}: {after:?}"
            );
            assert_eq!(text_rect(&painted_texts, addresses[index]), Some(after[1]));
        }
        // The long name is cut short instead of running into its address.
        let long = texts_in(&painted_texts, rows[2]);
        let name = long
            .iter()
            .find(|(text, _)| text.starts_with("A name"))
            .expect("the long name");
        assert!(is_elided(&painted_shapes, name.1), "{long:?}");
    }

    #[test]
    fn a_long_name_leaves_room_for_the_sessions_dot() {
        let p = theme::palette(Settings::default().appearance());
        let t = Lang::En.t();
        let connection = Connection {
            name: "A name far too long for the card it is drawn in".to_owned(),
            host: "10.0.0.1".to_owned(),
            ..Connection::default()
        };
        // A tile and a row of the narrow list, each with one session running.
        let card = theme::card_fill(&p, CardColor::Neutral);
        let tile = painted_in(vec2(card_width(100) + 2.0, 400.0), |ui| {
            tile_card(
                ui,
                &p,
                &connection,
                None,
                card_width(100),
                1,
                t,
                CardColor::Neutral,
            );
        });
        let row = painted_in(vec2(368.0, 60.0), |ui| {
            compact_card(ui, &p, &connection, None, 1, t, CardColor::Neutral);
        });
        for (shapes, kind) in [(&tile, "the tile"), (&row, "the row")] {
            let dots = filled(shapes, p.success);
            assert_eq!(dots.len(), 1, "{kind}: {dots:?}");
            let dot = dots[0];
            assert!(
                filled(shapes, card)
                    .iter()
                    .any(|rect| rect.contains_rect(dot)),
                "{kind}: the dot left the card: {dot:?}"
            );
            let name = texts(shapes)
                .into_iter()
                .find(|(text, _)| text.starts_with("A name"))
                .expect("the name");
            assert!(is_elided(shapes, name.1), "{kind}: {name:?}");
            assert!(name.1.right() <= dot.left(), "{kind}: {name:?} {dot:?}");
        }
    }

    #[test]
    fn settings_choose_where_a_connection_opens() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::En, 55);
        app.settings_open = true;
        // Tall enough to see the whole panel; the setting is in the first card of it.
        let window = vec2(MIN_WINDOW_WIDTH, 900.0);
        let painted = texts(&frame(&ctx, &mut app, window, Vec::new()));
        let mode = text_rect(&painted, "Open connections").expect("the setting");
        let window_choice = text_rect(&painted, "In a new window").expect("the window choice");
        let tab = text_rect(&painted, "In a tab").expect("the tab choice");
        assert!(
            window_choice.left() > mode.right() || window_choice.top() > mode.bottom(),
            "{mode:?} {window_choice:?}"
        );

        // Every store opens a window until the user says otherwise.
        assert_eq!(app.store.settings().open_mode, OpenMode::Window);
        click(&ctx, &mut app, window, tab.center());
        assert_eq!(app.store.settings().open_mode, OpenMode::Tab);
        click(&ctx, &mut app, window, window_choice.center());
        assert_eq!(app.store.settings().open_mode, OpenMode::Window);

        // The setting is above the blocks about files and the application: a user sees it
        // without scrolling through them.
        let transfer = text_rect(&painted, "Import and export").expect("the transfer block");
        assert!(
            mode.bottom() < transfer.top() || mode.top() < transfer.top(),
            "{mode:?} {transfer:?}"
        );
    }

    /// A running window of tabs is asked for one more tab instead of getting a window of its
    /// own. The window here is a process that lives long enough to be seen running; the
    /// request is the file protocol the window of tabs reads.
    #[cfg(unix)]
    #[test]
    fn a_connection_in_tab_mode_goes_to_the_running_window_of_tabs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (_ctx, mut app) = manager(dir.path(), LanguagePreference::En, 55);
        app.store.settings_mut().open_mode = OpenMode::Tab;
        let hub_dir = dir.path().join("hub");
        fs::create_dir_all(&hub_dir).expect("hub folder");
        let child = Command::new("sleep")
            .arg("5")
            .spawn()
            .expect("a running window");
        app.tabs_hub = Some(TabHub {
            child,
            request_dir: hub_dir.clone(),
            close_path: hub_dir.join("close"),
            open: Vec::new(),
        });
        let id = connection_ids(&app)[0].clone();

        app.spawn_session(&id);

        assert!(app.children.is_empty(), "no window of its own");
        let requests: Vec<PathBuf> = fs::read_dir(&hub_dir)
            .expect("hub folder")
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "open")
            })
            .collect();
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert_eq!(fs::read_to_string(&requests[0]).expect("request"), id);
        assert!(app.tabs_hub.is_some(), "the window is still the one it was");

        // What the window lists as open counts for the badges of the cards.
        fs::write(hub_dir.join("tabs"), &id).expect("state");
        app.reap_children();
        assert_eq!(app.active_count(&id), 1);
    }

    #[test]
    fn the_settings_move_connections_between_rdp_files_and_the_app() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::En, 55);
        app.settings_open = true;
        let window = vec2(MIN_WINDOW_WIDTH, 1600.0);

        // A file of another client comes in by the import field.
        let other = dir.path().join("from another client");
        fs::create_dir_all(&other).expect("folder");
        fs::write(
            other.join("From other.rdp"),
            "full address:s:other.example.com:3391\r\nusername:s:alice\r\ndynamic resolution:i:1\r\n",
        )
        .expect("write");
        app.import_path = other.display().to_string();
        let painted = texts(&frame(&ctx, &mut app, window, Vec::new()));
        let import = text_rect(&painted, "Import").expect("import button");
        click(&ctx, &mut app, window, import.center());
        assert!(
            app.store
                .connections()
                .iter()
                .any(|connection| connection.host == "other.example.com")
        );
        let painted = texts(&frame(&ctx, &mut app, window, Vec::new()));
        assert!(
            painted.iter().any(|(text, _)| text == "Imported: 1"),
            "{painted:?}"
        );

        // Everything goes out as .rdp files by the export field, the imported one too.
        let export = dir.path().join("for another client");
        app.export_path = export.display().to_string();
        let painted = texts(&frame(&ctx, &mut app, window, Vec::new()));
        let button = text_rect(&painted, "Export").expect("export button");
        click(&ctx, &mut app, window, button.center());
        let mut files: Vec<String> = fs::read_dir(&export)
            .expect("export folder")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        assert_eq!(files.len(), 4, "{files:?}");
        assert!(files.contains(&"From other.rdp".to_owned()), "{files:?}");
        let painted = texts(&frame(&ctx, &mut app, window, Vec::new()));
        assert!(
            painted
                .iter()
                .any(|(text, _)| text.starts_with("Exported: 4")),
            "{painted:?}"
        );
        let exported = fs::read_to_string(export.join("One.rdp")).expect("file");
        assert!(
            exported.contains("full address:s:one.example.com:3389\r\n"),
            "{exported}"
        );
    }

    #[test]
    fn the_manager_window_opens_where_it_was_left() {
        let place = window::WindowPlace {
            width: 560.0,
            height: 700.0,
            x: -1200.0,
            y: 40.0,
            maximized: false,
            fullscreen: false,
        };
        let viewport = manager_viewport(Some(place));
        assert_eq!(viewport.inner_size, Some(vec2(560.0, 700.0)));
        assert_eq!(viewport.position, Some(pos2(-1200.0, 40.0)));
        assert_eq!(viewport.min_inner_size, Some(vec2(MIN_WINDOW_WIDTH, 600.0)));
        assert_ne!(viewport.maximized, Some(true));
        assert_ne!(viewport.fullscreen, Some(true));

        // Maximized keeps the normal shape and asks to open maximized; full screen wins
        // over maximized.
        let maximized = manager_viewport(Some(window::WindowPlace {
            maximized: true,
            ..place
        }));
        assert_eq!(maximized.maximized, Some(true));
        assert_eq!(maximized.inner_size, Some(vec2(560.0, 700.0)));
        assert_eq!(maximized.position, Some(pos2(-1200.0, 40.0)));
        let full = manager_viewport(Some(window::WindowPlace {
            fullscreen: true,
            maximized: true,
            ..place
        }));
        assert_eq!(full.fullscreen, Some(true));
        assert_ne!(full.maximized, Some(true));

        // The first start, and a file with values a window cannot use.
        let first = manager_viewport(None);
        assert_eq!(first.inner_size, Some(vec2(MIN_WINDOW_WIDTH, 780.0)));
        assert_eq!(first.position, None);
        let tiny = manager_viewport(Some(window::WindowPlace {
            width: 50.0,
            height: 100.0,
            ..place
        }));
        assert_eq!(tiny.inner_size, Some(vec2(MIN_WINDOW_WIDTH, 600.0)));
        let unknown = manager_viewport(Some(window::WindowPlace {
            width: f32::NAN,
            height: f32::NAN,
            x: f32::NAN,
            y: f32::NAN,
            ..place
        }));
        assert_eq!(unknown.inner_size, Some(vec2(MIN_WINDOW_WIDTH, 780.0)));
        assert_eq!(unknown.position, None);
    }

    #[test]
    fn the_window_place_is_remembered_and_saved() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::En, 55);
        let inner = Rect::from_min_size(pos2(140.0, 120.0), vec2(520.0, 680.0));
        let outer = Rect::from_min_size(pos2(140.0, 90.0), vec2(520.0, 710.0));
        frame_with_window(
            &ctx,
            &mut app,
            Some(inner),
            Some(outer),
            false,
            false,
            false,
        );
        let expected = window::WindowPlace {
            width: 520.0,
            height: 680.0,
            x: 140.0,
            y: 90.0,
            maximized: false,
            fullscreen: false,
        };
        assert_eq!(app.window_place, Some(expected));

        // Maximized keeps the normal shape it had; minimized changes nothing.
        let screen_inner = Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1080.0));
        let screen_outer = Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1100.0));
        frame_with_window(
            &ctx,
            &mut app,
            Some(screen_inner),
            Some(screen_outer),
            true,
            false,
            false,
        );
        let maximized = window::WindowPlace {
            maximized: true,
            ..expected
        };
        assert_eq!(app.window_place, Some(maximized));
        frame_with_window(
            &ctx,
            &mut app,
            Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 630.0))),
            false,
            false,
            true,
        );
        assert_eq!(app.window_place, Some(maximized));

        // The place is in the data folder and the next start reads it before its first frame.
        app.save_window_place();
        let path = dir.path().join("data").join("window.json");
        assert_eq!(window::load_place(&path), Some(maximized));
        let (_ctx2, app2) = manager(dir.path(), LanguagePreference::En, 55);
        assert_eq!(app2.window_place, Some(maximized));
    }

    /// With no session, editor or tabs window of its own, nothing needs the manager
    /// window until something happens; it asks for no frame of its own.
    #[test]
    fn an_idle_manager_asks_for_no_repaint() {
        use eframe::App as _;

        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::En, 55);
        let mut delays = Vec::new();
        for _ in 0..20 {
            let mut runner = eframe::Frame::_new_kittest();
            let mut output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, WINDOW)),
                    ..Default::default()
                },
                |ui| {
                    app.logic(ui.ctx(), &mut runner);
                    app.ui(ui, &mut runner);
                },
            );
            output.textures_delta.clear();
            delays.push(output.viewport_output[&egui::ViewportId::ROOT].repaint_delay);
            if delays
                .last()
                .is_some_and(|delay| *delay > Duration::from_secs(1))
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("an idle manager never stopped asking for a repaint: {delays:?}");
    }

    /// A session left open in the background wakes the manager when it ends, not once a
    /// second; nothing else needs a frame either.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_manager_with_a_running_child_asks_for_no_repaint_either() {
        use eframe::App as _;

        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::En, 55);
        let child = Command::new("sleep").arg("5").spawn().expect("a child");
        app.children.push(ChildSession {
            connection_id: "test".to_owned(),
            child,
            control_path: dir.path().join("close"),
        });
        let mut delays = Vec::new();
        let mut quiet = false;
        for _ in 0..20 {
            let mut runner = eframe::Frame::_new_kittest();
            let mut output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, WINDOW)),
                    ..Default::default()
                },
                |ui| {
                    app.logic(ui.ctx(), &mut runner);
                    app.ui(ui, &mut runner);
                },
            );
            output.textures_delta.clear();
            let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            delays.push(delay);
            if delay > Duration::from_secs(1) {
                quiet = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        for session in &mut app.children {
            let _ = session.child.kill();
            let _ = session.child.wait();
        }
        assert!(
            quiet,
            "a manager with a child kept asking for frames: {delays:?}"
        );
    }

    #[test]
    fn a_tile_takes_a_new_place_by_dragging() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::En, 55);
        frame(&ctx, &mut app, WINDOW, Vec::new());
        let cards = card_rects(&ctx, 55);
        assert_eq!(cards.len(), 3, "{cards:?}");
        assert_eq!(connection_names(&app), ["One", "Two", "Three"]);

        // Drag the third card to the left half of the first one: it goes first.
        drag(
            &ctx,
            &mut app,
            WINDOW,
            cards[2].center(),
            pos2(cards[0].left() + 6.0, cards[0].center().y),
        );
        assert_eq!(connection_names(&app), ["Three", "One", "Two"]);
        assert!(
            app.children.is_empty() && app.editor_child.is_none(),
            "a drag is not a connection"
        );

        // The new order is in the store, so the next start shows it too.
        let store = Store::load(
            app.store.path().to_path_buf(),
            app.store.data_dir().to_path_buf(),
        )
        .expect("reload");
        assert_eq!(
            store
                .connections()
                .iter()
                .map(|connection| connection.name.clone())
                .collect::<Vec<_>>(),
            ["Three", "One", "Two"]
        );
    }

    #[test]
    fn a_card_can_be_dragged_to_the_end() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::En, 55);
        frame(&ctx, &mut app, WINDOW, Vec::new());
        let cards = card_rects(&ctx, 55);
        drag(
            &ctx,
            &mut app,
            WINDOW,
            cards[0].center(),
            pos2(cards[2].center().x, cards[2].bottom() + 6.0),
        );
        assert_eq!(connection_names(&app), ["Two", "Three", "One"]);
    }

    #[test]
    fn a_row_of_the_narrow_list_takes_a_new_place_by_dragging() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::En, 8);
        frame(&ctx, &mut app, WINDOW, Vec::new());
        let rows = compact_rows(&ctx);
        assert_eq!(rows.len(), 3, "{rows:?}");
        // The last row goes above the first one.
        drag(
            &ctx,
            &mut app,
            WINDOW,
            rows[2].center(),
            pos2(rows[0].center().x, rows[0].top() + 5.0),
        );
        assert_eq!(connection_names(&app), ["Three", "One", "Two"]);
    }

    #[test]
    fn a_drag_does_not_reorder_a_filtered_list() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::En, 55);
        app.search = "Two".to_owned();
        frame(&ctx, &mut app, WINDOW, Vec::new());
        let cards = card_rects(&ctx, 55);
        assert_eq!(cards.len(), 1, "{cards:?}");
        drag(
            &ctx,
            &mut app,
            WINDOW,
            cards[0].center(),
            pos2(cards[0].center().x, cards[0].top()),
        );
        assert_eq!(connection_names(&app), ["One", "Two", "Three"]);
    }

    #[test]
    fn the_settings_close_button_works_after_the_window_was_minimized() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::Ru, 55);
        app.settings_open = true;
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        let close = text_rect(&painted, "Закрыть").expect("the close button");
        let window = |minimized: bool, close: bool| {
            let mut input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, WINDOW)),
                ..Default::default()
            };
            let viewport = input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .expect("the window");
            viewport.inner_rect = Some(Rect::from_min_size(Pos2::ZERO, WINDOW));
            viewport.outer_rect = Some(Rect::from_min_size(Pos2::ZERO, WINDOW));
            viewport.minimized = Some(minimized);
            viewport.maximized = Some(false);
            viewport.fullscreen = Some(false);
            if close {
                viewport.events.push(egui::ViewportEvent::Close);
            }
            input
        };

        // The red button asks the window to close; the manager hides itself in the Dock.
        frame_raw(&ctx, &mut app, window(false, true));
        assert!(app.settings_open);
        // While the window is hidden, eframe leaves the ui alone and runs only the logic.
        for _ in 0..2 {
            let mut frame = eframe::Frame::_new_kittest();
            let _ = ctx.run_logic(&window(true, false), |ctx| {
                app.logic(ctx, &mut frame);
            });
        }
        frame_raw(&ctx, &mut app, window(false, false));

        click(&ctx, &mut app, WINDOW, close.center());
        assert!(
            !app.settings_open,
            "the settings must close after the window comes back"
        );
    }

    #[test]
    fn the_settings_close_button_is_in_the_header() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ctx, mut app) = manager(dir.path(), LanguagePreference::Ru, 55);
        app.settings_open = true;
        frame(&ctx, &mut app, WINDOW, Vec::new());
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));

        // One "Close": in the header, right of the title and above the sections.
        let closes: Vec<Rect> = painted
            .iter()
            .filter(|(text, _)| text == "Закрыть")
            .map(|(_, rect)| *rect)
            .collect();
        assert_eq!(closes.len(), 1, "{painted:?}");
        let close = closes[0];
        // The panel is nearly as tall as the window: its title is "Settings" at the left.
        let mut titles: Vec<Rect> = painted
            .iter()
            .filter(|(text, _)| text == "Настройки")
            .map(|(_, rect)| *rect)
            .collect();
        assert_eq!(titles.len(), 2, "{painted:?}");
        titles.sort_by(|left, right| left.left().total_cmp(&right.left()));
        let title = titles[0];
        let section = text_rect(&painted, "Внешний вид").expect("the first section");
        assert!(title.right() <= close.left(), "{title:?} {close:?}");
        assert!(
            (title.center().y - close.center().y).abs() < 3.0,
            "{title:?} {close:?}"
        );
        assert!(close.bottom() < section.top(), "{close:?} {section:?}");
        assert!(
            close.top() >= SETTINGS_MARGIN && close.right() <= WINDOW.x - SETTINGS_MARGIN,
            "{close:?}"
        );
        // The title at the left end of the header, the button at its right end, as in the editor.
        let inset = SETTINGS_MARGIN + SETTINGS_FRAME_MARGIN;
        assert!((title.left() - inset - 16.0).abs() < 2.0, "{title:?}");
        let buttons = widget_rects(&ctx, |widget| {
            is_click_target(widget) && widget.rect.contains_rect(close)
        });
        assert_eq!(buttons.len(), 1, "{buttons:?}");
        assert!(
            (WINDOW.x - inset - buttons[0].right() - 16.0).abs() < 2.0,
            "{buttons:?}"
        );

        // The body scrolls under the header, which stays where it is.
        let on_body = pos2(WINDOW.x / 2.0, section.bottom() + 60.0);
        frame(&ctx, &mut app, WINDOW, vec![Event::PointerMoved(on_body)]);
        frame(
            &ctx,
            &mut app,
            WINDOW,
            vec![Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: vec2(0.0, -240.0),
                phase: TouchPhase::Move,
                source: MouseWheelSource::Wheel,
                modifiers: Default::default(),
            }],
        );
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        assert_eq!(text_rect(&painted, "Закрыть"), Some(close));
        assert_ne!(text_rect(&painted, "Внешний вид"), Some(section));

        // The button closes the settings.
        click(&ctx, &mut app, WINDOW, close.center());
        assert!(!app.settings_open);
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        assert!(text_rect(&painted, "Внешний вид").is_none());
    }
}
