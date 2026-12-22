use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::CreationContext;
use egui::{
    Align, Color32, Context, Layout, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, pos2, vec2,
};
use zeroize::Zeroize as _;

use crate::i18n::T;
use crate::keyboard_lang;
use crate::session::Session;
use crate::store::{Connection, DisplayMode, Settings, Store};
use crate::theme::{self, Palette};

const TOOLBAR_HEIGHT: f32 = 52.0;
const RESIZE_DEBOUNCE: Duration = Duration::from_millis(280);

enum Phase {
    Password,
    Active,
    Error(String),
}

pub struct SessionApp {
    ctx: Context,
    store_path: PathBuf,
    connection: Connection,
    settings: Settings,
    t: &'static T,
    palette: Palette,
    preview_path: PathBuf,
    control_path: Option<PathBuf>,
    /// A session that a window of tabs hosts: it draws its content, but the window around
    /// it is not this app's to size, to close or to keep on screen.
    hosted: bool,
    phase: Phase,
    session: Option<Session>,
    username: String,
    password: String,
    show_password: bool,
    username_focus: bool,
    password_focus: bool,
    lang_guard: Option<keyboard_lang::InputSourceGuard>,
    error: Option<String>,
    credentials_dirty: bool,
    credentials_saved_until: Option<Instant>,
    /// Whether the keys go to the session. It is the window's choice, not the session's, so
    /// it is still there after a reconnection.
    keyboard_capture: bool,
    /// Copies files to the clipboard of this computer. Tests put their own here.
    copy_files: fn(&[PathBuf]) -> Result<(), arboard::Error>,
    /// The note about the files dropped on the window: whether they reached the clipboard, and
    /// until when the note stays.
    dropped_files: Option<(bool, Instant)>,
    preview_saved: bool,
    allow_close: bool,
    window_sized: bool,
    pending_resize: Option<(u16, u16, u32)>,
    resize_deadline: Option<Instant>,
    last_canvas: Option<(u16, u16)>,
    last_control_check: Instant,
    screen_guard: crate::window::ScreenGuard,
}

pub fn run(
    store_path: PathBuf,
    data_dir: PathBuf,
    connection_id: &str,
    control_path: Option<PathBuf>,
) -> eframe::Result {
    let loaded = Store::load_or_default(store_path.clone(), data_dir.clone()).and_then(|store| {
        let connection = store
            .connection(connection_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("connection not found"))?;
        Ok((store, connection))
    });

    let (connection, settings, preview_path, startup_error) = match loaded {
        Ok((store, connection)) => {
            let preview_path = store.preview_path(&connection.id);
            (connection, store.settings().clone(), preview_path, None)
        }
        Err(error) => (
            Connection::default(),
            Settings::default(),
            data_dir.join("previews").join("missing.png"),
            Some(format!("{error:#}")),
        ),
    };

    let title = if connection.display_name().is_empty() {
        "Ferrite RDP".to_owned()
    } else {
        format!("{} — Ferrite RDP", connection.display_name())
    };
    let (initial_width, initial_height) = connection.initial_window_size();
    let initial_width = if startup_error.is_some() {
        520.0
    } else if connection.display_mode == DisplayMode::Fixed {
        (initial_width / 2.0).clamp(640.0, 1920.0)
    } else {
        initial_width
    };
    let initial_height = if startup_error.is_some() {
        360.0
    } else if connection.display_mode == DisplayMode::Fixed {
        (initial_height / 2.0).clamp(480.0, 1200.0) + TOOLBAR_HEIGHT
    } else {
        initial_height
    };

    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        viewport: crate::viewport(title)
            .with_inner_size([initial_width, initial_height])
            .with_min_inner_size([640.0, 480.0]),
        ..Default::default()
    };

    #[cfg(target_os = "macos")]
    {
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS as _};
            builder
                .with_activation_policy(ActivationPolicy::Accessory)
                .with_activate_ignoring_other_apps(true);
        }));
    }

    eframe::run_native(
        "Ferrite RDP",
        options,
        Box::new(move |cc| {
            crate::install_fonts(&cc.egui_ctx);
            Ok(Box::new(SessionApp::new(
                cc,
                store_path,
                connection,
                settings,
                preview_path,
                control_path,
                startup_error,
            )))
        }),
    )
}

/// Copies files to the system clipboard the way the file manager of this computer does. The
/// files stay where they are.
fn copy_files_to_clipboard(files: &[PathBuf]) -> Result<(), arboard::Error> {
    let mut clipboard = arboard::Clipboard::new()?;
    clipboard.set().file_list(files)
}

impl SessionApp {
    #[allow(clippy::too_many_arguments)]
    fn new(
        cc: &CreationContext<'_>,
        store_path: PathBuf,
        connection: Connection,
        settings: Settings,
        preview_path: PathBuf,
        control_path: Option<PathBuf>,
        startup_error: Option<String>,
    ) -> Self {
        let app = Self::view(
            &cc.egui_ctx,
            store_path,
            connection,
            settings,
            preview_path,
            control_path,
            startup_error,
            false,
        );
        // A fixed session's window is locked to the remote screen and has no room for more.
        if app.connection.display_mode == DisplayMode::Dynamic {
            crate::window::allow_full_screen(cc.winit_window());
        }
        app
    }

    /// One session, drawn either in a window of its own or as a tab of the window of tabs.
    /// The saved password connects at once; a connection without one asks for it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn view(
        ctx: &Context,
        store_path: PathBuf,
        connection: Connection,
        settings: Settings,
        preview_path: PathBuf,
        control_path: Option<PathBuf>,
        startup_error: Option<String>,
        hosted: bool,
    ) -> Self {
        let ctx = ctx.clone();
        let lang = settings.language.resolve();
        theme::apply(&ctx, settings.appearance());
        let palette = theme::palette(settings.appearance());
        let username = connection.username.clone();
        let password = connection.password.clone();
        let phase = match startup_error {
            Some(error) => Phase::Error(error),
            None => Phase::Password,
        };
        let mut app = Self {
            ctx,
            store_path,
            connection,
            settings,
            t: lang.t(),
            palette,
            preview_path,
            control_path,
            hosted,
            phase,
            session: None,
            username,
            password,
            show_password: false,
            username_focus: false,
            password_focus: false,
            lang_guard: None,
            error: None,
            credentials_dirty: false,
            credentials_saved_until: None,
            keyboard_capture: true,
            copy_files: copy_files_to_clipboard,
            dropped_files: None,
            preview_saved: false,
            allow_close: false,
            window_sized: false,
            pending_resize: None,
            resize_deadline: None,
            last_canvas: None,
            last_control_check: Instant::now(),
            screen_guard: crate::window::ScreenGuard::default(),
        };
        if !matches!(app.phase, Phase::Error(_)) {
            if !app.username.trim().is_empty() && !app.password.is_empty() {
                app.submit_credentials(true);
            } else if app.username.trim().is_empty() {
                app.username_focus = true;
            } else {
                app.password_focus = true;
            }
        }
        if let Some(path) = app.control_path.clone() {
            crate::window::wake_when_file_exists(&app.ctx, path);
        }
        app
    }

    fn submit_credentials(&mut self, auto_connect: bool) {
        self.error = None;
        let username = self.username.trim().to_owned();
        if username.is_empty() || self.password.is_empty() {
            self.error = Some(self.t.credentials_required.to_owned());
            return;
        }
        let mut connection = self.connection.clone();
        connection.username = username.clone();
        match Session::start(&connection, &self.password, &self.settings, &self.ctx) {
            Ok(mut session) => {
                session.set_keyboard_capture(self.keyboard_capture);
                self.session = Some(session);
                self.phase = Phase::Active;
                self.connection.username = username;
                self.credentials_dirty = !auto_connect;
                self.lang_guard = None;
                self.password_focus = false;
                self.ctx.request_repaint();
            }
            Err(error) => {
                self.phase = Phase::Password;
                self.error = Some(format!("{error:#}"));
            }
        }
    }

    fn save_preview(&mut self) {
        if self.preview_saved {
            return;
        }
        if let Some(session) = &self.session
            && let Err(error) = session.save_preview(&self.preview_path)
        {
            tracing::warn!(%error, "Unable to save session preview");
        }
        self.preview_saved = true;
    }

    fn save_credentials_if_needed(&mut self) {
        if !self.credentials_dirty {
            return;
        }
        let Some(session) = &self.session else {
            return;
        };
        if !session.login_complete {
            return;
        }
        let username = self.username.trim().to_owned();
        match Store::save_credentials(
            &self.store_path,
            &self.connection.id,
            &username,
            &self.password,
        ) {
            Ok(()) => {
                self.connection.username = username;
                self.connection.password = self.password.clone();
                self.credentials_dirty = false;
                self.credentials_saved_until = Some(Instant::now() + Duration::from_secs(4));
            }
            Err(error) => {
                tracing::warn!(%error, "Unable to save credentials");
            }
        }
    }

    /// The window of a dynamic connection opens next time as large as it is left now, whether
    /// it got to the session or not. A window that is maximized or full screen keeps the size
    /// it had before.
    ///
    /// On macOS the window reports maximized only while it opens, so there it is the full
    /// screen that keeps the size — and the full screen is what the green button gives.
    fn save_window_size(&self) {
        if self.connection.display_mode != DisplayMode::Dynamic
            || self.ctx.input(|input| {
                let viewport = input.viewport();
                viewport.maximized.unwrap_or(false) || viewport.fullscreen.unwrap_or(false)
            })
        {
            return;
        }
        let Some(size) = self.ctx.input(|input| {
            input
                .viewport()
                .inner_rect
                .or(input.raw.screen_rect)
                .map(|rect| rect.size())
        }) else {
            return;
        };
        if let Err(error) =
            Store::save_window_size(&self.store_path, &self.connection.id, size.x, size.y)
        {
            tracing::warn!(%error, "Unable to save the window size");
        }
    }

    fn render_error(&mut self, ui: &mut Ui, message: &str) -> ViewOutcome {
        let t = self.t;
        let mut outcome = ViewOutcome::default();
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.15).clamp(20.0, 120.0));
            egui::Frame::new()
                .fill(self.palette.surface)
                .stroke(egui::Stroke::new(1.0, self.palette.border))
                .corner_radius(egui::CornerRadius::same(14))
                .inner_margin(egui::Margin::same(24))
                .shadow(self.palette.shadow)
                .show(ui, |ui| {
                    ui.set_max_width(420.0);
                    ui.heading(t.session_ended);
                    ui.add_space(6.0);
                    ui.label(RichText::new(message).color(self.palette.danger));
                    ui.add_space(14.0);
                    outcome.close = ui
                        .add(theme::accent_button(&self.palette, t.close))
                        .clicked();
                });
        });
        outcome
    }

    fn render_password(&mut self, ui: &mut Ui) -> ViewOutcome {
        let t = self.t;
        let mut outcome = ViewOutcome::default();
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.10).clamp(20.0, 90.0));
            let mut submit = ui.input(|input| input.key_pressed(egui::Key::Enter));
            egui::Frame::new()
                .fill(self.palette.surface)
                .stroke(egui::Stroke::new(1.0, self.palette.border))
                .corner_radius(egui::CornerRadius::same(16))
                .inner_margin(egui::Margin::same(28))
                .shadow(self.palette.shadow)
                .show(ui, |ui| {
                    ui.set_width(360.0);
                    ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                        ui.label(
                            RichText::new("FERRITE RDP")
                                .size(11.0)
                                .strong()
                                .color(self.palette.accent),
                        );
                        ui.add_space(8.0);
                        ui.heading(RichText::new(self.connection.display_name()).size(24.0));
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(self.connection.endpoint())
                                .color(self.palette.text_weak)
                                .size(12.5),
                        );
                        ui.add_space(18.0);
                        ui.label(RichText::new(t.username).strong());
                        ui.add_space(4.0);
                        let username_response = ui.add(
                            TextEdit::singleline(&mut self.username)
                                .hint_text(t.username)
                                .desired_width(f32::INFINITY),
                        );
                        if std::mem::take(&mut self.username_focus) {
                            username_response.request_focus();
                        }
                        ui.add_space(8.0);
                        ui.label(RichText::new(t.password).strong());
                        ui.add_space(4.0);
                        let password_response = ui.add(
                            TextEdit::singleline(&mut self.password)
                                .password(!self.show_password)
                                .hint_text(t.password_hint)
                                .desired_width(f32::INFINITY),
                        );
                        if std::mem::take(&mut self.password_focus) {
                            password_response.request_focus();
                        }
                        keyboard_lang::ensure_english(
                            &mut self.lang_guard,
                            password_response.has_focus(),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut self.show_password, t.show_password);
                            if ui.button(t.paste).clicked()
                                && let Ok(mut clipboard) = arboard::Clipboard::new()
                                && let Ok(text) = clipboard.get_text()
                            {
                                self.password = text;
                            }
                        });
                        if let Some(error) = &self.error {
                            ui.add_space(4.0);
                            ui.colored_label(self.palette.danger, error);
                        }
                        ui.add_space(16.0);
                        if ui
                            .add_sized(
                                [ui.available_width(), 38.0],
                                theme::accent_button(&self.palette, t.connect),
                            )
                            .clicked()
                        {
                            submit = true;
                        }
                        ui.add_space(6.0);
                        if ui
                            .add_sized(
                                [ui.available_width(), 34.0],
                                theme::secondary_button(&self.palette, t.cancel),
                            )
                            .clicked()
                        {
                            outcome.close = true;
                        }
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new(t.password_note_prompt)
                                .color(self.palette.text_weak)
                                .size(11.0),
                        );
                    });
                });
            if submit {
                self.submit_credentials(false);
            }
        });
        outcome
    }

    /// The toolbar of a session window: the connection, how it is doing, and the buttons
    /// of the session. Only a window of its own draws it; as a tab, the strip of tabs of the
    /// window of tabs shows the name and the dot, and its right end the same buttons.
    fn render_toolbar(&mut self, ui: &mut Ui) -> ToolbarActions {
        let t = self.t;
        let palette = self.palette;
        let mut actions = ToolbarActions::default();
        let status = self.status_text();
        let dot = self.dot_color();
        let note = self.transient_note();
        let clipboard = self.clipboard_note();
        egui::Panel::top("session_toolbar")
            .exact_size(TOOLBAR_HEIGHT)
            .show(ui, |ui| {
                egui::Frame::new()
                    .fill(palette.surface)
                    .inner_margin(egui::Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if let Some(session) = &self.session {
                                status_dot(ui, dot, status);
                                ui.add_space(2.0);
                                ui.label(RichText::new(&session.name).size(14.5).strong());
                                ui.label(
                                    RichText::new(&session.host_label)
                                        .size(11.5)
                                        .color(palette.text_weak),
                                );
                            }
                            if let Some(note) = note {
                                ui.label(RichText::new(note).size(10.5).color(palette.text_weak));
                            }
                            if let Some(note) = clipboard {
                                clipboard_icon(ui, &palette, note);
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(theme::secondary_button(&palette, t.disconnect))
                                    .clicked()
                                {
                                    actions.disconnect = true;
                                }
                                if ui
                                    .add(theme::secondary_button(&palette, t.ctrl_alt_del))
                                    .clicked()
                                {
                                    actions.send_cad = true;
                                }
                                let keyboard_label = if self.keyboard_capture {
                                    t.keyboard_session
                                } else {
                                    t.keyboard_local
                                };
                                if ui
                                    .add(theme::secondary_button(&palette, keyboard_label))
                                    .on_hover_text(t.keyboard_hint)
                                    .clicked()
                                {
                                    actions.toggle_keyboard = true;
                                }
                            });
                        });
                    });
            });
        actions
    }

    /// The session in a window of its own: its toolbar above, its desktop below.
    fn render_active(&mut self, ui: &mut Ui) -> ViewOutcome {
        let actions = self.render_toolbar(ui);
        let mut outcome = egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(self.palette.bg))
            .show(ui, |ui| self.view_ui(ui))
            .inner;
        if actions.disconnect {
            // The window goes now; closing it ends the session.
            self.disconnect();
            outcome.close = true;
        }
        if actions.toggle_keyboard {
            self.toggle_keyboard();
        }
        if actions.send_cad {
            self.send_ctrl_alt_del();
        }
        outcome
    }

    /// The desktop of the session, filling the area the caller leaves for it. A window of
    /// its own wraps it in a central panel; the window of tabs draws it below its tab strip.
    fn render_active_content(&mut self, ui: &mut Ui) -> ViewOutcome {
        let t = self.t;
        let ppp = ui.ctx().pixels_per_point();
        let mut outcome = ViewOutcome::default();
        let focused = ui
            .ctx()
            .input(|input| input.viewport().focused.unwrap_or(true));
        let Some(session) = &mut self.session else {
            return outcome;
        };
        session.set_clipboard_active(focused);
        let dropped: Vec<PathBuf> = ui.ctx().input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() && session.is_active() && self.settings.clipboard_enabled {
            // A drop is a copy: the files go to the clipboard, and the session takes them
            // from there on a paste. Nothing is sent by itself; a paste lands in whichever
            // window of the session has the keys, and that is not known here.
            let copied = (self.copy_files)(&dropped).is_ok();
            self.dropped_files = Some((copied, Instant::now() + Duration::from_secs(4)));
        }
        if self.connection.display_mode == DisplayMode::Fixed && !self.window_sized && !self.hosted
        {
            let width = (f32::from(self.connection.desktop_width) / ppp).max(320.0);
            let height =
                (f32::from(self.connection.desktop_height) / ppp).max(240.0) + TOOLBAR_HEIGHT;
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(width, height)));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Resizable(false));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(
                    width, height,
                )));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::MaxInnerSize(egui::vec2(
                    width, height,
                )));
            self.window_sized = true;
        }

        let canvas = ui.available_size();
        session.show_canvas(ui);
        if self.connection.display_mode == DisplayMode::Dynamic
            && session.is_active()
            && !session.resize_fallback
            && canvas.x > 1.0
            && canvas.y > 1.0
        {
            let width = (canvas.x * ppp).round().clamp(640.0, 7680.0) as u16;
            let height = (canvas.y * ppp).round().clamp(480.0, 4320.0) as u16;
            let resize = (width, height, (ppp * 100.0).round() as u32);
            // The request goes out once the canvas has held this size for a while.
            // The wait restarts when the size changes, not on every frame.
            if self.last_canvas != Some((width, height)) && self.pending_resize != Some(resize) {
                self.pending_resize = Some(resize);
                self.resize_deadline = Some(Instant::now() + RESIZE_DEBOUNCE);
            }
        }

        // A session that ended the proper way, on the remote side, takes its window with it.
        // Only a failure stays to say what happened.
        if session.ended.is_some() && session.ended_gracefully {
            outcome.close = true;
        }
        if let Some(error) = session.ended.as_ref().filter(|_| !session.ended_gracefully) {
            egui::Modal::new(egui::Id::unique("session_ended")).show(ui.ctx(), |ui| {
                ui.heading(t.session_ended);
                ui.add_space(6.0);
                ui.label(error);
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    // In a window of tabs, the button takes the tab, not the whole window.
                    let close_label = if self.hosted { t.close } else { t.close_window };
                    if ui.button(close_label).clicked() {
                        outcome.close = true;
                    }
                    if ui.button(t.reconnect).clicked() {
                        outcome.back_to_login = true;
                    }
                    if ui.button(t.copy_error).clicked() {
                        ui.ctx().copy_text(error.clone());
                    }
                });
            });
        }
        outcome
    }

    /// What the session shows, wherever it is drawn: the password of a connection that has
    /// none saved, the desktop, or the reason a session could not start.
    pub(crate) fn view_ui(&mut self, ui: &mut Ui) -> ViewOutcome {
        let error = match &self.phase {
            Phase::Error(message) => Some(message.clone()),
            _ => None,
        };
        if let Some(message) = error {
            return self.render_error(ui, &message);
        }
        if matches!(self.phase, Phase::Password) {
            self.render_password(ui)
        } else {
            self.render_active_content(ui)
        }
    }

    fn back_to_login(&mut self) {
        self.save_preview();
        self.session = None;
        self.phase = Phase::Password;
        self.password_focus = true;
        self.error = None;
        self.credentials_dirty = true;
        self.lang_guard = None;
        self.window_sized = false;
        self.pending_resize = None;
        self.resize_deadline = None;
        self.last_canvas = None;
        self.preview_saved = false;
    }

    fn close_now(&mut self, ctx: &Context) {
        self.save_preview();
        self.allow_close = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// The status of the session as one line, for the tooltip of its dot.
    fn status_text(&self) -> &'static str {
        let t = self.t;
        if matches!(self.phase, Phase::Error(_)) {
            return t.session_ended;
        }
        match &self.session {
            Some(session) if session.ended.is_some() => t.session_ended,
            Some(session) if session.connected => t.connected,
            Some(_) => t.connecting,
            None => t.connect,
        }
    }

    fn dot_color(&self) -> Color32 {
        let palette = self.palette;
        if matches!(self.phase, Phase::Error(_)) {
            return palette.danger;
        }
        match &self.session {
            Some(session) if session.ended.is_some() => palette.danger,
            Some(session) if session.connected => palette.success,
            _ => palette.warning,
        }
    }

    /// What the session says for a while: the files that reached the clipboard, the saved
    /// credentials, a resolution that changes only on reconnection, or that it is connecting.
    fn transient_note(&self) -> Option<&'static str> {
        let t = self.t;
        if self
            .credentials_saved_until
            .is_some_and(|until| Instant::now() < until)
        {
            return Some(t.credentials_saved);
        }
        if let Some((copied, until)) = self.dropped_files
            && Instant::now() < until
        {
            return Some(if copied {
                t.files_copied
            } else {
                t.files_copy_failed
            });
        }
        let session = self.session.as_ref()?;
        if session.resize_fallback {
            return Some(t.resize_on_reconnect);
        }
        if !session.connected && session.ended.is_none() {
            return Some(t.connecting);
        }
        None
    }

    /// What the session has to say for a while, as the window of tabs shows it over the
    /// desktop: the note of the toolbar of a window of its own.
    pub(crate) fn note(&self) -> Option<&'static str> {
        self.transient_note()
    }

    /// The clipboard of this session, when it is on: its state in the tooltip of its mark.
    fn clipboard_note(&self) -> Option<String> {
        if !self.settings.clipboard_enabled {
            return None;
        }
        let t = self.t;
        let detail = self
            .session
            .as_ref()
            .map(|session| session.clipboard_note.as_str())
            .unwrap_or_default();
        if detail.is_empty() {
            Some(t.buffer.to_owned())
        } else {
            Some(format!("{}: {detail}", t.buffer))
        }
    }

    /// Everything the strip of tabs says about this session.
    pub(crate) fn tab_info(&self) -> TabInfo {
        let (name, host) = match &self.session {
            Some(session) => (session.name.clone(), session.host_label.clone()),
            None => (
                self.connection.display_name().to_owned(),
                self.connection.endpoint(),
            ),
        };
        let clipboard = self.clipboard_note();
        let mut tooltip = format!("{name}\n{host}\n{}", self.status_text());
        if let Some(note) = &clipboard {
            tooltip.push('\n');
            tooltip.push_str(note);
        }
        TabInfo {
            name,
            dot: self.dot_color(),
            tooltip,
            clipboard,
        }
    }

    /// One frame of the session, whether or not it shows: a session in the background keeps
    /// receiving its picture and its clipboard, and only a session that shows asks for a
    /// resolution of the size of the window.
    pub(crate) fn tick(&mut self, ctx: &Context, visible: bool) {
        if let Some(session) = &mut self.session {
            session.poll(ctx);
            if let Some(wait) = session.next_wakeup() {
                ctx.request_repaint_after(wait);
            }
        }
        if visible && let Some(deadline) = self.resize_deadline {
            if Instant::now() >= deadline {
                if let Some((width, height, scale)) = self.pending_resize.take() {
                    if let Some(session) = &mut self.session {
                        session.request_resize(width, height, scale);
                    }
                    self.last_canvas = Some((width, height));
                }
                self.resize_deadline = None;
            } else {
                ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
            }
        }
        // A note that says something for a while disappears on its own: wake the window
        // when it does instead of repainting on a timer until then.
        let now = Instant::now();
        for until in [
            self.credentials_saved_until,
            self.dropped_files.map(|(_, until)| until),
        ]
        .into_iter()
        .flatten()
        {
            if until > now {
                ctx.request_repaint_after(until.saturating_duration_since(now));
            }
        }
        self.save_credentials_if_needed();
        if !matches!(self.phase, Phase::Password) {
            self.lang_guard = None;
        }
    }

    /// Only the session whose tab shows tells this computer what its clipboard holds.
    pub(crate) fn set_focused(&mut self, focused: bool) {
        if let Some(session) = &mut self.session {
            session.set_clipboard_active(focused);
        }
    }

    pub(crate) fn has_session(&self) -> bool {
        self.session.is_some()
    }

    pub(crate) fn ended_gracefully(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.ended.is_some() && session.ended_gracefully)
    }

    pub(crate) fn window_title(&self) -> String {
        let name = self.connection.display_name();
        if name.is_empty() {
            "Ferrite RDP".to_owned()
        } else {
            format!("{name} — Ferrite RDP")
        }
    }

    pub(crate) fn keyboard_capture(&self) -> bool {
        self.keyboard_capture
    }

    pub(crate) fn toggle_keyboard(&mut self) {
        self.keyboard_capture = !self.keyboard_capture;
        if let Some(session) = &mut self.session {
            session.set_keyboard_capture(self.keyboard_capture);
        }
    }

    pub(crate) fn send_ctrl_alt_del(&mut self) {
        if let Some(session) = &mut self.session {
            session.send_ctrl_alt_del();
        }
    }

    pub(crate) fn disconnect(&mut self) {
        if let Some(session) = &mut self.session {
            session.disconnect();
        }
    }

    /// The end of the tab of this session: its preview for the cards, and the session down.
    pub(crate) fn finish(&mut self) {
        self.save_preview();
        self.disconnect();
    }

    /// Asks for the password again, as the button of a failed session does.
    pub(crate) fn reconnect(&mut self) {
        self.back_to_login();
    }

    pub(crate) fn connection_id(&self) -> &str {
        &self.connection.id
    }

    #[cfg(test)]
    pub(crate) fn is_connected(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.connected && session.ended.is_none())
    }

    #[cfg(test)]
    pub(crate) fn session_for_test(&mut self) -> Option<&mut Session> {
        self.session.as_mut()
    }
}

/// What the buttons of the toolbar of a window of its own asked for.
#[derive(Clone, Copy, Default)]
struct ToolbarActions {
    disconnect: bool,
    toggle_keyboard: bool,
    send_cad: bool,
}

/// What the content of a session asked for: the window or the tab to go, or the session to
/// ask for its password again.
#[derive(Clone, Copy, Default)]
pub(crate) struct ViewOutcome {
    pub(crate) close: bool,
    pub(crate) back_to_login: bool,
}

/// What the strip of tabs says about one session.
#[derive(Clone, Debug)]
pub(crate) struct TabInfo {
    pub name: String,
    pub dot: Color32,
    pub tooltip: String,
    pub clipboard: Option<String>,
}

/// The dot of the state of a session: green while it is connected, yellow while it is
/// connecting, red when it is over. The words are in its tooltip.
fn status_dot(ui: &mut Ui, color: Color32, status: &str) {
    let (rect, response) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
    response.on_hover_text(status);
}

/// The mark of the clipboard of a session, where the word "Clipboard" used to be; what it holds
/// is in its tooltip.
pub(crate) fn clipboard_icon(ui: &mut Ui, palette: &Palette, note: String) {
    let (rect, response) = ui.allocate_exact_size(vec2(14.0, 16.0), Sense::hover());
    let color = palette.accent;
    let painter = ui.painter();
    let sheet = egui::Rect::from_min_max(
        pos2(rect.left() + 2.0, rect.top() + 4.0),
        pos2(rect.right() - 2.0, rect.bottom() - 1.0),
    );
    painter.rect_stroke(sheet, 2.0, Stroke::new(1.2, color), StrokeKind::Inside);
    let clip =
        egui::Rect::from_center_size(pos2(rect.center().x, rect.top() + 3.0), vec2(6.0, 3.0));
    painter.rect_filled(clip, 1.0, color);
    response.on_hover_text(note);
}

impl eframe::App for SessionApp {
    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.screen_guard
            .keep(ctx, frame.winit_window(), egui::vec2(140.0, 90.0));
        crate::window::wake_while_minimized(ctx, frame.winit_window());

        if ctx.input(|input| input.viewport().close_requested()) && !self.allow_close {
            self.save_preview();
            if let Some(session) = &mut self.session {
                session.disconnect();
            }
            self.allow_close = true;
        }

        if let Some(path) = &self.control_path
            && self.last_control_check.elapsed() > Duration::from_millis(250)
        {
            self.last_control_check = Instant::now();
            if path.exists() && !self.allow_close {
                self.save_preview();
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }

        self.tick(ctx, true);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let outcome = if matches!(self.phase, Phase::Active) {
            self.render_active(ui)
        } else {
            egui::CentralPanel::default()
                .show(ui, |ui| self.view_ui(ui))
                .inner
        };
        if outcome.back_to_login {
            self.back_to_login();
        }
        if outcome.close {
            self.close_now(ui.ctx());
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_preview();
        self.save_window_size();
        self.password.zeroize();
        self.username.zeroize();
    }
}

impl Drop for SessionApp {
    fn drop(&mut self) {
        self.password.zeroize();
        self.username.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Lang, LanguagePreference};
    use crate::rdptest::{self, shows_the_square};
    use crate::uitest::{click, frame, frame_raw, pictures, text_rect, texts, wait_for_tooltip};
    use eframe::App as _;
    use egui::{Event, Modifiers, Pos2, RawInput, Rect, Vec2, pos2, vec2};
    use std::path::Path;

    const CTRL: u8 = 0x1D;

    /// Frames of a window of `size` until the remote desktop is as large as the canvas and
    /// shows its picture again. `None` when the session ends or 20 seconds pass.
    fn settled(ctx: &Context, app: &mut SessionApp, size: Vec2) -> Option<(u16, u16)> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            frame(ctx, app, size, Vec::new());
            // A canvas size still waiting to go out keeps `pending_resize` set.
            let shown = app.pending_resize.is_none()
                && app.last_canvas.is_some_and(|canvas| {
                    app.session
                        .as_ref()
                        .is_some_and(|session| shows_the_square(session, canvas))
                });
            if shown {
                return app.last_canvas;
            }
            let session = app.session.as_ref().map(|session| {
                (
                    &session.status,
                    &session.ended,
                    session.remote_size,
                    session.frame_size(),
                )
            });
            if session
                .as_ref()
                .is_some_and(|(_, ended, _, _)| ended.is_some())
                || Instant::now() >= deadline
            {
                eprintln!(
                    "canvas {:?}, pending {:?}, session {session:?}",
                    app.last_canvas, app.pending_resize
                );
                return None;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// A session window for a connection to `server`; the saved password connects at once.
    fn session_window(
        server: &rdptest::TestServer,
        language: LanguagePreference,
    ) -> (Context, SessionApp, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("tempdir");
        let connection = Connection {
            name: "Test".to_owned(),
            host: "127.0.0.1".to_owned(),
            port: server.port(),
            username: "user".to_owned(),
            password: "pass".to_owned(),
            allow_invalid_cert: true,
            ..Connection::default()
        };
        let settings = Settings {
            clipboard_enabled: false,
            language,
            ..Settings::default()
        };
        let ctx = Context::default();
        crate::install_fonts(&ctx);
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        let app = SessionApp::new(
            &creation,
            dir.path().join("connections.json"),
            connection,
            settings,
            dir.path().join("preview.png"),
            None,
            None,
        );
        assert!(
            matches!(app.phase, Phase::Active),
            "the saved password connects at once"
        );
        (ctx, app, dir)
    }

    /// A session window for a connection saved in a store of its own, the way the manager
    /// leaves it. Returns the window with the store's folder and the connection's id.
    fn saved_session_window(
        server: &rdptest::TestServer,
        mode: DisplayMode,
        startup_error: Option<&str>,
    ) -> (Context, SessionApp, tempfile::TempDir, String) {
        let dir = tempfile::tempdir().expect("tempdir");
        let store_path = dir.path().join("connections.json");
        let mut store =
            Store::load_or_default(store_path.clone(), dir.path().to_path_buf()).expect("store");
        let id = store.add_connection();
        let connection = store.connection_mut(&id).expect("connection");
        connection.name = "Test".to_owned();
        connection.host = "127.0.0.1".to_owned();
        connection.port = server.port();
        connection.username = "user".to_owned();
        connection.password = "pass".to_owned();
        connection.allow_invalid_cert = true;
        connection.display_mode = mode;
        store.save().expect("save");
        let connection = store.connection(&id).expect("connection").clone();
        let settings = Settings {
            clipboard_enabled: false,
            language: LanguagePreference::System,
            ..Settings::default()
        };
        let ctx = Context::default();
        crate::install_fonts(&ctx);
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        let app = SessionApp::new(
            &creation,
            store_path,
            connection,
            settings,
            dir.path().join("preview.png"),
            None,
            startup_error.map(str::to_owned),
        );
        (ctx, app, dir, id)
    }

    /// The size the store keeps for the window of the connection, and the size its next
    /// session opens with.
    fn saved_window_size(dir: &Path, id: &str) -> ((f32, f32), (f32, f32)) {
        let store = Store::load(dir.join("connections.json"), dir.to_path_buf()).expect("load");
        let connection = store.connection(id).expect("connection");
        (
            (connection.window_width, connection.window_height),
            connection.initial_window_size(),
        )
    }

    /// Frames until the session has sent its pointer shape; says whether it did.
    fn pointer_arrived(ctx: &Context, app: &mut SessionApp, size: Vec2) -> bool {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            let arrived = app
                .session
                .as_ref()
                .is_some_and(|session| session.pointer_shape().is_some());
            if arrived {
                return true;
            }
            frame(ctx, app, size, Vec::new());
            std::thread::sleep(Duration::from_millis(30));
        }
        false
    }

    #[test]
    fn remote_resolution_follows_the_window_size() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir) = session_window(&server, LanguagePreference::System);

        // One remote pixel per pixel of the canvas, which is the whole window below its
        // toolbar; the picture is whole after every change.
        assert_eq!(
            settled(&ctx, &mut app, vec2(1024.0, 768.0)),
            Some((1024, 716))
        );
        assert_eq!(
            settled(&ctx, &mut app, vec2(1280.0, 900.0)),
            Some((1280, 848))
        );
        assert_eq!(
            settled(&ctx, &mut app, vec2(900.0, 700.0)),
            Some((900, 648))
        );

        // All of it in one session.
        let session = app.session.as_ref().expect("session");
        assert!(session.is_active());
        assert!(server.graphics_negotiated());
        assert!(session.connected);
        assert!(!session.resize_fallback, "{}", session.status);
        assert_eq!(server.requested_sizes().last(), Some(&(900, 648)));
    }

    /// A session that is merely being read asks for no frame of its own: the next frame
    /// comes from the session thread, the input, the clipboard, or a deadline that is due.
    #[test]
    fn an_idle_session_asks_for_no_repaint() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir) = session_window(&server, LanguagePreference::System);
        let size = vec2(1024.0, 768.0);
        assert!(settled(&ctx, &mut app, size).is_some());

        let mut delays = Vec::new();
        for _ in 0..10 {
            let mut runner = eframe::Frame::_new_kittest();
            let mut output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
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
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("an idle session never stopped asking for a repaint: {delays:?}");
    }

    /// Windows applies a layout by restarting the graphics pipeline alone, and the client
    /// gives a resize three seconds to be confirmed before it reconnects. The window keeps
    /// following the canvas after that, resize after resize.
    #[test]
    fn remote_resolution_follows_the_window_when_the_server_restarts_the_pipeline() {
        let server = rdptest::start_pipeline_reset_server();
        let (ctx, mut app, _dir) = session_window(&server, LanguagePreference::System);
        let window = vec2(1024.0, 768.0);
        assert_eq!(settled(&ctx, &mut app, window), Some((1024, 716)));

        // Three and a half seconds of frames at the same size.
        let until = Instant::now() + Duration::from_millis(3500);
        while Instant::now() < until {
            frame(&ctx, &mut app, window, Vec::new());
            std::thread::sleep(Duration::from_millis(20));
        }
        let session = app.session.as_ref().expect("session");
        assert!(session.is_active());
        assert!(!session.resize_fallback, "{}", session.status);

        assert_eq!(
            settled(&ctx, &mut app, vec2(1280.0, 900.0)),
            Some((1280, 848))
        );
        assert_eq!(server.requested_sizes(), vec![(1024, 716), (1280, 848)]);
    }

    /// A server that cannot resize inside the session gets one reconnection at the new size
    /// and keeps it; the status then says so.
    #[test]
    fn the_status_says_when_the_server_resizes_only_on_reconnect() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir) = session_window(&server, LanguagePreference::Ru);
        let window = vec2(1024.0, 768.0);
        assert_eq!(settled(&ctx, &mut app, window), Some((1024, 716)));
        app.credentials_saved_until = None;
        let status_texts = |app: &mut SessionApp| {
            texts(&frame(&ctx, app, window, Vec::new()))
                .into_iter()
                .map(|(text, _)| text)
                .collect::<Vec<_>>()
        };
        // A connected session says nothing: its dot is green, and the words are in its
        // tooltip only. The toolbar is left for the notes that are worth reading.
        let painted = status_texts(&mut app);
        assert!(
            !painted.iter().any(|text| text == "Подключено"),
            "{painted:?}"
        );
        assert!(
            !painted
                .iter()
                .any(|text| text == "Разрешение меняется при переподключении"),
            "{painted:?}"
        );

        app.session.as_mut().expect("session").resize_fallback = true;
        let painted = status_texts(&mut app);
        assert!(
            painted
                .iter()
                .any(|text| text == "Разрешение меняется при переподключении"),
            "{painted:?}"
        );
    }

    /// A file dropped on the window is copied to the clipboard for the session, the status
    /// says so, and nothing goes to the session by itself.
    #[test]
    fn a_file_dropped_on_the_window_is_copied_for_the_session() {
        #[derive(Debug)]
        struct Dropped(PathBuf);

        impl egui::DroppedFile for Dropped {
            fn path(&self) -> &Path {
                &self.0
            }

            fn bytes(&self) -> Result<Vec<u8>, String> {
                Ok(Vec::new())
            }
        }

        // Stands in for the clipboard of this computer, which the test leaves alone.
        thread_local! {
            static COPIED: std::cell::RefCell<(Vec<Vec<PathBuf>>, bool)> =
                const { std::cell::RefCell::new((Vec::new(), true)) };
        }
        fn copy_files(files: &[PathBuf]) -> Result<(), arboard::Error> {
            let takes = COPIED.with_borrow_mut(|state| {
                state.0.push(files.to_vec());
                state.1
            });
            if takes {
                Ok(())
            } else {
                Err(arboard::Error::ClipboardOccupied)
            }
        }

        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir) = session_window(&server, LanguagePreference::Ru);
        let window = vec2(1024.0, 768.0);
        settled(&ctx, &mut app, window);
        app.credentials_saved_until = None;
        app.copy_files = copy_files;
        app.settings.clipboard_enabled = true;
        let status = |app: &mut SessionApp| {
            texts(&frame(&ctx, app, window, Vec::new()))
                .into_iter()
                .map(|(text, _)| text)
                .collect::<Vec<_>>()
        };
        let drop = |app: &mut SessionApp, files: &[PathBuf]| {
            let mut input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, window)),
                ..Default::default()
            };
            input.dropped_files = files
                .iter()
                .cloned()
                .map(|file| std::sync::Arc::new(Dropped(file)) as egui::DroppedFileHandle)
                .collect();
            frame_raw(&ctx, app, input);
        };

        // The files of the drop reach the clipboard together, and the status says where they
        // are and what to do with them.
        let files = vec![
            PathBuf::from("/Users/someone/Report.pdf"),
            PathBuf::from("/Users/someone/Photos"),
        ];
        drop(&mut app, &files);
        let copied = COPIED.with_borrow(|state| state.0.clone());
        assert_eq!(copied, vec![files.clone()]);
        let painted = status(&mut app);
        assert!(
            painted
                .iter()
                .any(|text| text == "Скопировано — вставьте в сеансе"),
            "{painted:?}"
        );
        assert!(
            !painted.iter().any(|text| text == "Подключено"),
            "{painted:?}"
        );

        // In the narrowest window the note leaves the buttons where they are with the
        // ordinary status: on the toolbar.
        {
            let session = app.session.as_mut().expect("session");
            session.name = "Office workstation R&D".to_owned();
            session.host_label = "192.168.1.100:3389".to_owned();
        }
        let narrow = vec2(640.0, 480.0);
        frame(&ctx, &mut app, narrow, Vec::new());
        frame(&ctx, &mut app, narrow, Vec::new());
        let toolbar = crate::uitest::widget_rects(&ctx, |widget| {
            crate::uitest::is_click_target(widget) && widget.rect.top() < TOOLBAR_HEIGHT
        });
        assert_eq!(
            toolbar.len(),
            3,
            "the three buttons are on the toolbar: {toolbar:?}"
        );
        assert!(
            toolbar.iter().all(|rect| rect.bottom() <= TOOLBAR_HEIGHT),
            "{toolbar:?}"
        );
        frame(&ctx, &mut app, window, Vec::new());

        // The note leaves after a few seconds; the toolbar is the session's again.
        app.dropped_files = Some((true, Instant::now() - Duration::from_secs(1)));
        let painted = status(&mut app);
        assert!(
            !painted
                .iter()
                .any(|text| text == "Скопировано — вставьте в сеансе"),
            "{painted:?}"
        );

        // A clipboard that would not take the files is said, too.
        COPIED.with_borrow_mut(|state| state.1 = false);
        drop(&mut app, &files);
        assert_eq!(COPIED.with_borrow(|state| state.0.len()), 2);
        let painted = status(&mut app);
        assert!(
            painted
                .iter()
                .any(|text| text == "Не удалось скопировать файлы"),
            "{painted:?}"
        );

        // The paste is the user's: a paste lands in whichever window of the session has the
        // keys, and the window cannot know which one it is.
        assert!(server.keys().is_empty());

        // Without the clipboard there is nothing to copy for.
        app.settings.clipboard_enabled = false;
        drop(&mut app, &files);
        assert_eq!(COPIED.with_borrow(|state| state.0.len()), 2);

        // Nor after the session is over: there is no folder left to paste into.
        app.settings.clipboard_enabled = true;
        app.dropped_files = None;
        app.session.as_mut().expect("session").ended = Some("over".to_owned());
        drop(&mut app, &files);
        assert_eq!(COPIED.with_borrow(|state| state.0.len()), 2);
        let painted = status(&mut app);
        assert!(
            !painted
                .iter()
                .any(|text| text == "Скопировано — вставьте в сеансе"),
            "{painted:?}"
        );
    }

    /// The toolbar of the session window is one row of a fixed height. A status longer than the
    /// longest one there takes the buttons off it in a narrow window, so the notes about
    /// dropped files keep to the length of the others in every language.
    #[test]
    fn the_notes_about_dropped_files_are_no_longer_than_the_other_statuses() {
        let ctx = Context::default();
        crate::install_fonts(&ctx);
        let font = egui::FontId::proportional(10.5);
        let width = |text: &str| {
            ctx.fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
                    .rect
                    .width()
            })
        };
        for lang in [Lang::En, Lang::Ru, Lang::Es, Lang::Fr, Lang::Zh, Lang::Ar] {
            let t = lang.t();
            let longest = width(t.resize_on_reconnect).max(width(t.credentials_saved));
            assert!(
                width(t.files_copied) <= longest,
                "{lang:?}: {:?} is wider than {:?}",
                t.files_copied,
                t.resize_on_reconnect
            );
            assert!(
                width(t.files_copy_failed) <= longest,
                "{lang:?}: {:?}",
                t.files_copy_failed
            );
        }
    }

    #[test]
    fn clipboard_shortcuts_reach_the_session_as_ctrl_keys() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir) = session_window(&server, LanguagePreference::System);
        let window = vec2(1024.0, 768.0);
        settled(&ctx, &mut app, window);

        // The window reports Cmd+C (Ctrl+C where Ctrl is the command key) as a command, not
        // as keys: the modifier comes in one frame, the command in the next. The modifier
        // is what the window reports for the key: Cmd on a Mac, Ctrl elsewhere.
        let command = if cfg!(target_os = "macos") {
            Modifiers::MAC_CMD.plus(Modifiers::COMMAND)
        } else {
            Modifiers::CTRL.plus(Modifiers::COMMAND)
        };
        let typed = |app: &mut SessionApp, events: Vec<Event>| frame(&ctx, app, window, events);
        typed(&mut app, vec![Event::ModifiersChanged(command)]);
        typed(&mut app, vec![Event::Copy]);
        typed(&mut app, vec![Event::Cut]);
        typed(&mut app, vec![Event::Paste(String::new())]);
        typed(&mut app, vec![Event::ModifiersChanged(Modifiers::NONE)]);

        // The Ctrl key itself works the same way on every system.
        typed(&mut app, vec![Event::ModifiersChanged(Modifiers::CTRL)]);
        typed(&mut app, vec![Event::Copy]);
        typed(&mut app, vec![Event::ModifiersChanged(Modifiers::NONE)]);

        // Ctrl held, C, X and V tapped, Ctrl let go; then once more with the Ctrl key
        // for a copy. C is 0x2E, X 0x2D, V 0x2F.
        let expected = vec![
            (true, CTRL),
            (true, 0x2E),
            (false, 0x2E),
            (true, 0x2D),
            (false, 0x2D),
            (true, 0x2F),
            (false, 0x2F),
            (false, CTRL),
            (true, CTRL),
            (true, 0x2E),
            (false, 0x2E),
            (false, CTRL),
        ];
        let deadline = Instant::now() + Duration::from_secs(20);
        while server.keys().len() < expected.len() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(server.keys(), expected);

        // With no command key held, the shortcut is this computer's and stays here.
        frame(&ctx, &mut app, window, vec![Event::Copy]);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(server.keys().len(), expected.len());
    }

    #[test]
    fn the_keyboard_choice_stays_when_the_desktop_is_clicked() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir) = session_window(&server, LanguagePreference::En);
        let window = vec2(1024.0, 768.0);
        settled(&ctx, &mut app, window);
        let t = Lang::En.t();
        let label = |app: &mut SessionApp, text: &str| {
            text_rect(&texts(&frame(&ctx, app, window, Vec::new())), text)
        };
        // A is 0x1E.
        let key = |app: &mut SessionApp, pressed| {
            frame(
                &ctx,
                app,
                window,
                vec![Event::Key {
                    key: egui::Key::A,
                    physical_key: Some(egui::Key::A),
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
            )
        };

        // "Keyboard: session" turns into "Keyboard: Mac"...
        let button = label(&mut app, t.keyboard_session).expect("the button");
        click(&ctx, &mut app, window, button.center());
        assert!(
            label(&mut app, t.keyboard_local).is_some(),
            "the Mac keyboard is chosen"
        );

        // ...and stays so when the desktop is clicked — the keys stay here, too — and
        // through a new session.
        click(&ctx, &mut app, window, pos2(window.x / 2.0, window.y / 2.0));
        assert!(
            label(&mut app, t.keyboard_local).is_some(),
            "a click on the desktop does not take the keyboard back"
        );
        key(&mut app, true);
        key(&mut app, false);
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            server.keys().is_empty(),
            "a click on the desktop does not take the keyboard back: {:?}",
            server.keys()
        );
        app.submit_credentials(false);
        assert!(
            label(&mut app, t.keyboard_local).is_some(),
            "a new session starts with the same choice"
        );

        // The new session goes by that choice, too.
        let deadline = Instant::now() + Duration::from_secs(20);
        while !app
            .session
            .as_ref()
            .is_some_and(|session| session.connected)
            && Instant::now() < deadline
        {
            frame(&ctx, &mut app, window, Vec::new());
            std::thread::sleep(Duration::from_millis(20));
        }
        key(&mut app, true);
        key(&mut app, false);
        std::thread::sleep(Duration::from_millis(300));
        assert!(server.keys().is_empty(), "the Mac keyboard keeps its keys");

        let button = label(&mut app, t.keyboard_local).expect("the button");
        click(&ctx, &mut app, window, button.center());
        key(&mut app, true);
        key(&mut app, false);
        let deadline = Instant::now() + Duration::from_secs(20);
        while server.keys().len() < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(server.keys(), vec![(true, 0x1E), (false, 0x1E)]);
    }

    #[test]
    fn the_keyboard_switch_shows_a_tooltip() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir) = session_window(&server, LanguagePreference::En);
        let window = vec2(1024.0, 768.0);
        settled(&ctx, &mut app, window);
        let t = Lang::En.t();
        let painted = texts(&frame(&ctx, &mut app, window, Vec::new()));
        let button = text_rect(&painted, t.keyboard_session).expect("the keyboard switch");
        assert!(
            wait_for_tooltip(&ctx, &mut app, window, button.center(), t.keyboard_hint),
            "the switch must explain both modes"
        );
    }

    #[test]
    fn disconnect_takes_the_window_without_a_dialog() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir) = session_window(&server, LanguagePreference::En);
        let window = vec2(1024.0, 768.0);
        settled(&ctx, &mut app, window);
        let t = Lang::En.t();
        let painted = texts(&frame(&ctx, &mut app, window, Vec::new()));
        let button = text_rect(&painted, t.disconnect).expect("the button");

        click(&ctx, &mut app, window, button.center());

        assert!(app.allow_close, "the window closes at once");
    }

    #[test]
    fn a_session_the_remote_side_ends_takes_its_window_along() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir) = session_window(&server, LanguagePreference::En);
        let window = vec2(1024.0, 768.0);
        settled(&ctx, &mut app, window);
        let t = Lang::En.t();

        // The user is logged off, or Windows shuts down: no dialog, the window goes.
        let session = app.session.as_mut().expect("session");
        session.ended = Some("server initiated disconnect".to_owned());
        session.ended_gracefully = true;
        frame(&ctx, &mut app, window, Vec::new());
        let painted = texts(&frame(&ctx, &mut app, window, Vec::new()));
        let texts_only: Vec<&str> = painted.iter().map(|(text, _)| text.as_str()).collect();
        assert!(
            !texts_only.contains(&t.reconnect) && !texts_only.contains(&t.close_window),
            "{texts_only:?}"
        );
        assert!(app.allow_close, "the window closes by itself");
    }

    #[test]
    fn a_failed_session_stays_to_say_what_happened() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir) = session_window(&server, LanguagePreference::En);
        let window = vec2(1024.0, 768.0);
        settled(&ctx, &mut app, window);
        let t = Lang::En.t();

        // The connection is lost: the session ends without a clean goodbye, and the window
        // stays, with what happened and a way back.
        let session = app.session.as_mut().expect("session");
        session.ended = Some("connection lost".to_owned());
        frame(&ctx, &mut app, window, Vec::new());
        let painted = texts(&frame(&ctx, &mut app, window, Vec::new()));
        let texts_only: Vec<&str> = painted.iter().map(|(text, _)| text.as_str()).collect();
        assert!(
            texts_only.contains(&t.reconnect) && texts_only.contains(&t.copy_error),
            "{texts_only:?}"
        );
        assert!(!app.allow_close, "the window stays");
    }

    #[test]
    fn the_window_of_a_dynamic_session_is_remembered_for_the_next_one() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, dir, id) = saved_session_window(&server, DisplayMode::Dynamic, None);
        let window = vec2(1024.0, 768.0);
        assert_eq!(settled(&ctx, &mut app, window), Some((1024, 716)));

        app.on_exit(None);

        assert_eq!(
            saved_window_size(dir.path(), &id),
            ((1024.0, 768.0), (1024.0, 768.0))
        );
    }

    #[test]
    fn the_size_of_a_fixed_maximized_or_full_screen_window_is_not_remembered() {
        // A fixed session's window is locked to the remote screen: its size is nobody's choice.
        let server = rdptest::start_test_server();
        let (ctx, mut app, dir, id) = saved_session_window(&server, DisplayMode::Fixed, None);
        settled(&ctx, &mut app, vec2(1024.0, 768.0));
        app.on_exit(None);
        assert_eq!(saved_window_size(dir.path(), &id).0, (1280.0, 800.0));

        // A maximized window or one in the full screen is as large as the screen, not as large
        // as the user wants it.
        let server = rdptest::start_test_server();
        let (ctx, mut app, dir, id) = saved_session_window(&server, DisplayMode::Dynamic, None);
        let window = |maximized, full_screen| {
            let mut input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1024.0, 768.0))),
                ..Default::default()
            };
            let viewport = input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .expect("the window");
            viewport.maximized = Some(maximized);
            viewport.fullscreen = Some(full_screen);
            input
        };
        for state in [window(true, false), window(false, true)] {
            frame_raw(&ctx, &mut app, state);
            app.on_exit(None);
            assert_eq!(saved_window_size(dir.path(), &id).0, (1280.0, 800.0));
        }

        // The same window, once it is an ordinary window again: its size is remembered.
        frame(&ctx, &mut app, vec2(1024.0, 768.0), Vec::new());
        app.on_exit(None);
        assert_eq!(saved_window_size(dir.path(), &id).0, (1024.0, 768.0));
    }

    /// A window that did not get as far as the session is the same window: its size is
    /// remembered the same way.
    #[test]
    fn the_window_of_a_connection_that_did_not_connect_is_remembered_too() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, dir, id) =
            saved_session_window(&server, DisplayMode::Dynamic, Some("No route to host"));
        frame(&ctx, &mut app, vec2(900.0, 600.0), Vec::new());

        app.on_exit(None);

        assert_eq!(
            saved_window_size(dir.path(), &id),
            ((900.0, 600.0), (900.0, 600.0))
        );
    }

    #[test]
    fn the_sessions_pointer_is_drawn_where_the_pointer_is() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir) = session_window(&server, LanguagePreference::System);
        let window = vec2(1024.0, 768.0);
        settled(&ctx, &mut app, window);
        assert!(
            pointer_arrived(&ctx, &mut app, window),
            "the session sends its pointer shape"
        );

        // The desktop, and over it the pointer: one remote pixel is one point here, and the
        // pointer's hot spot (3, 2) sits under the pointer.
        let on_desktop = pos2(400.0, 300.0);
        frame(
            &ctx,
            &mut app,
            window,
            vec![Event::PointerMoved(on_desktop)],
        );
        let shapes = frame(&ctx, &mut app, window, Vec::new());
        let shown = pictures(&shapes);
        assert_eq!(shown.len(), 2, "{shown:?}");
        assert_eq!(
            shown[1].0,
            Rect::from_min_size(pos2(397.0, 298.0), vec2(32.0, 32.0)),
            "{shown:?}"
        );
        // The system's own cursor stays out of the way while the session's is drawn.
        let mut native = eframe::Frame::_new_kittest();
        let output = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, window)),
                events: vec![Event::PointerMoved(on_desktop)],
                ..Default::default()
            },
            |ui| {
                app.logic(ui.ctx(), &mut native);
                app.ui(ui, &mut native);
            },
        );
        assert_eq!(output.platform_output.cursor_icon, egui::CursorIcon::None);

        // Off the desktop, the pointer is the system's again: nothing is drawn over it.
        frame(
            &ctx,
            &mut app,
            window,
            vec![Event::PointerMoved(pos2(10.0, 10.0))],
        );
        let shown = pictures(&frame(&ctx, &mut app, window, Vec::new()));
        assert_eq!(shown.len(), 1, "{shown:?}");

        // Back on the desktop the pointer is drawn again — until the session is over: the
        // remote pointer has no place on the picture a failed session leaves behind.
        frame(
            &ctx,
            &mut app,
            window,
            vec![Event::PointerMoved(on_desktop)],
        );
        assert_eq!(
            pictures(&frame(&ctx, &mut app, window, Vec::new())).len(),
            2
        );
        app.session.as_mut().expect("session").ended = Some("connection lost".to_owned());
        let shown = pictures(&frame(&ctx, &mut app, window, Vec::new()));
        assert_eq!(shown.len(), 1, "{shown:?}");
    }
}
