//! The window that holds every session opened as a tab, the way a browser holds pages.
//!
//! The manager starts it with the first connection opened in the tab mode and keeps it
//! alive: every further connection is a request file in its folder, and the window opens
//! one more tab for it. A tab that is not shown keeps its session running.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{
    Align, Color32, Context, CornerRadius, Label, Layout, Margin, RichText, Sense, Stroke, Ui,
    pos2, vec2,
};

use crate::i18n::T;
use crate::session_app::{SessionApp, clipboard_icon};
use crate::store::{Connection, Settings, Store};
use crate::theme::{self, Palette};

/// The height of the strip of tabs: the toolbar of the window of a session.
const TAB_STRIP_HEIGHT: f32 = 52.0;
/// The width of one tab of the strip.
const TAB_WIDTH: f32 = 188.0;
const TAB_MIN_WIDTH: f32 = 96.0;
/// How much of the strip the tabs keep free at its top, for their rounded corners.
const TAB_TOP: f32 = 6.0;
const TAB_GAP: f32 = 4.0;
/// How often the window looks for a connection to open in a new tab.
const REQUEST_SCAN: Duration = Duration::from_millis(200);
const CONTROL_CHECK: Duration = Duration::from_millis(250);

/// The name of the file the manager leaves in the folder of this window for one new tab, and
/// the name of the file where this window lists the connections it holds for the manager.
const TAB_REQUEST: &str = "open";
const TAB_STATE: &str = "tabs";

pub fn run(
    store_path: PathBuf,
    data_dir: PathBuf,
    connection_id: &str,
    control_path: Option<PathBuf>,
    request_dir: Option<PathBuf>,
) -> eframe::Result {
    let loaded = Store::load_or_default(store_path.clone(), data_dir.clone());
    let (connection, settings, startup_error) = match loaded {
        Ok(store) => {
            let settings = store.settings().clone();
            match store.connection(connection_id).cloned() {
                Some(connection) => (connection, settings, None),
                None => (
                    Connection::default(),
                    settings,
                    Some("Connection not found".to_owned()),
                ),
            }
        }
        Err(error) => (
            Connection::default(),
            Settings::default(),
            Some(format!("{error:#}")),
        ),
    };

    let (initial_width, initial_height) = if startup_error.is_some() {
        (520.0, 360.0)
    } else {
        let (width, height) = connection.initial_window_size();
        (width.clamp(640.0, 3840.0), height.clamp(480.0, 2160.0))
    };

    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        viewport: crate::viewport("Ferrite RDP")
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
            crate::window::allow_full_screen(cc.winit_window());
            let mut app = TabsApp::new(
                &cc.egui_ctx,
                store_path,
                data_dir,
                settings,
                control_path,
                request_dir,
            );
            app.start(connection, startup_error);
            if let Some(path) = app.close_path.clone() {
                crate::window::wake_when_file_exists(&cc.egui_ctx, path);
            }
            if let Some(dir) = app.request_dir.clone() {
                crate::window::wake_when_requests(&cc.egui_ctx, dir);
            }
            Ok(Box::new(app))
        }),
    )
}

pub struct TabsApp {
    ctx: Context,
    store_path: PathBuf,
    data_dir: PathBuf,
    settings: Settings,
    t: &'static T,
    palette: Palette,
    tabs: Vec<SessionApp>,
    active: usize,
    /// The folder the manager leaves requests in and reads the open tabs from.
    request_dir: Option<PathBuf>,
    /// The file that tells this window to close, from the manager that started it.
    close_path: Option<PathBuf>,
    startup_error: Option<String>,
    title: String,
    /// The connections last written for the manager; nothing is written when they are the same.
    published: Vec<String>,
    last_request_scan: Instant,
    last_control_check: Instant,
    screen_guard: crate::window::ScreenGuard,
    allow_close: bool,
    /// How far the strip of tabs is scrolled to the left, in points.
    tab_scroll: f32,
    /// Whether the tab that shows has to be brought into view on this frame.
    reveal_active: bool,
}

impl TabsApp {
    fn new(
        ctx: &Context,
        store_path: PathBuf,
        data_dir: PathBuf,
        settings: Settings,
        close_path: Option<PathBuf>,
        request_dir: Option<PathBuf>,
    ) -> Self {
        let ctx = ctx.clone();
        let lang = settings.language.resolve();
        theme::apply(&ctx, settings.appearance());
        let palette = theme::palette(settings.appearance());
        Self {
            ctx,
            store_path,
            data_dir,
            settings,
            t: lang.t(),
            palette,
            tabs: Vec::new(),
            active: 0,
            request_dir,
            close_path,
            startup_error: None,
            title: "Ferrite RDP".to_owned(),
            published: Vec::new(),
            // The first frame looks at once: a request that was waiting is not a window that
            // waits for it.
            last_request_scan: Instant::now() - REQUEST_SCAN,
            last_control_check: Instant::now(),
            screen_guard: crate::window::ScreenGuard::default(),
            allow_close: false,
            tab_scroll: 0.0,
            reveal_active: true,
        }
    }

    fn start(&mut self, connection: Connection, startup_error: Option<String>) {
        if let Some(error) = startup_error {
            self.startup_error = Some(error);
            return;
        }
        self.add_tab(connection);
    }

    fn add_tab(&mut self, connection: Connection) {
        let preview_path = self
            .data_dir
            .join("previews")
            .join(format!("{}.png", connection.id));
        let view = SessionApp::view(
            &self.ctx,
            self.store_path.clone(),
            connection,
            self.settings.clone(),
            preview_path,
            None,
            None,
            true,
        );
        self.tabs.push(view);
        self.active = self.tabs.len() - 1;
        self.reveal_active = true;
        self.sync_title();
        self.publish();
        // The window comes forward for a tab the manager asked for: the click on the card
        // happened in another window, and a tab added behind it would go unnoticed.
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.ctx.request_repaint();
    }

    fn clamp_active(&mut self) {
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
    }

    /// The title of the window is the title of the tab that shows, as in a browser.
    fn sync_title(&mut self) {
        let title = self
            .tabs
            .get(self.active)
            .map(|tab| tab.window_title())
            .unwrap_or_else(|| "Ferrite RDP".to_owned());
        if title != self.title {
            self.title.clone_from(&title);
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
    }

    /// The connections this window holds, for the badges of the manager: one line each.
    fn publish(&mut self) {
        let Some(dir) = &self.request_dir else {
            return;
        };
        let open: Vec<String> = self
            .tabs
            .iter()
            .map(|tab| tab.connection_id().to_owned())
            .collect();
        if open == self.published {
            return;
        }
        let path = dir.join(TAB_STATE);
        let temporary = dir.join(format!("{TAB_STATE}.tmp"));
        if fs::write(&temporary, open.join("\n"))
            .and_then(|()| fs::rename(&temporary, &path))
            .is_ok()
        {
            self.published = open;
        }
    }

    /// Opens the tabs the manager asked for since the last frame, in the order it asked.
    fn scan_requests(&mut self) {
        let Some(dir) = &self.request_dir else {
            return;
        };
        if self.last_request_scan.elapsed() < REQUEST_SCAN {
            return;
        }
        self.last_request_scan = Instant::now();
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut requests: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == TAB_REQUEST)
            })
            .collect();
        if requests.is_empty() {
            return;
        }
        requests.sort();
        let store = Store::load(self.store_path.clone(), self.data_dir.clone()).ok();
        let mut opened = false;
        for path in requests {
            let id = fs::read_to_string(&path).unwrap_or_default();
            let _ = fs::remove_file(&path);
            let id = id.trim();
            if id.is_empty() {
                continue;
            }
            let Some(store) = &store else {
                continue;
            };
            if let Some(connection) = store.connection(id).cloned() {
                self.add_tab(connection);
                opened = true;
            }
        }
        if opened {
            self.ctx.request_repaint();
        }
    }

    fn close_tab(&mut self, index: usize, ctx: &Context) {
        if index >= self.tabs.len() {
            return;
        }
        let mut tab = self.tabs.remove(index);
        tab.finish();
        if index < self.active {
            self.active -= 1;
        }
        self.clamp_active();
        self.sync_title();
        self.publish();
        if self.tabs.is_empty() && self.startup_error.is_none() {
            // The last tab takes the window with it, the way the last session window does.
            self.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn close_everything(&mut self) {
        for mut tab in self.tabs.drain(..) {
            tab.finish();
        }
        self.active = 0;
        self.publish();
    }

    fn render_empty(&mut self, ui: &mut Ui) {
        let t = self.t;
        if let Some(error) = &self.startup_error {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.15).clamp(20.0, 120.0));
                    let mut close = false;
                    egui::Frame::new()
                        .fill(self.palette.surface)
                        .stroke(Stroke::new(1.0, self.palette.border))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::same(24))
                        .shadow(self.palette.shadow)
                        .show(ui, |ui| {
                            ui.set_max_width(420.0);
                            ui.heading(t.session_ended);
                            ui.add_space(6.0);
                            ui.label(RichText::new(error).color(self.palette.danger));
                            ui.add_space(14.0);
                            close = ui
                                .add(theme::accent_button(&self.palette, t.close))
                                .clicked();
                        });
                    if close {
                        self.allow_close = true;
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
        }
    }

    /// The strip of tabs: one tab per session, the buttons of the session that shows at its
    /// right end. A tab is the dot of its state, its name and address; the words of the state
    /// and of the clipboard are in the tooltips.
    fn render_tab_strip(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let t = self.t;
        let mut activate = None;
        let mut close = None;
        let mut actions = StripActions::default();
        egui::Panel::top("session_tabs")
            .exact_size(TAB_STRIP_HEIGHT)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(palette.bg).inner_margin(Margin {
                left: 8,
                right: 8,
                top: TAB_TOP as i8,
                bottom: 0,
            }))
            .show(ui, |ui| {
                let strip = ui.max_rect();
                let strip_height = strip.height();
                let has_session = self.tabs[self.active].has_session();
                let keyboard_label = if self.tabs[self.active].keyboard_capture() {
                    t.keyboard_session
                } else {
                    t.keyboard_local
                };
                // How much the buttons of the session really take: their words differ from
                // language to language, and a guess once put them over the tabs.
                let actions_width = if has_session {
                    let font = ui
                        .style()
                        .text_styles
                        .get(&egui::TextStyle::Body)
                        .cloned()
                        .unwrap_or_else(|| egui::FontId::proportional(14.0));
                    let width = |text: &str| {
                        ui.painter()
                            .layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER)
                            .rect
                            .width()
                    };
                    let button =
                        |text: &str| width(text) + ui.spacing().button_padding.x * 2.0 + 2.0;
                    let needed = button(t.disconnect)
                        + button(t.ctrl_alt_del)
                        + button(keyboard_label)
                        + ui.spacing().item_spacing.x * 3.0
                        + 14.0;
                    (needed + 12.0).min(strip.width() * 0.72)
                } else {
                    0.0
                };
                let actions_rect = egui::Rect::from_min_max(
                    pos2(strip.right() - actions_width, strip.top()),
                    strip.max,
                );
                let tabs_rect = egui::Rect::from_min_max(
                    strip.min,
                    pos2(
                        (actions_rect.left() - 8.0).max(strip.left()),
                        strip.bottom(),
                    ),
                );
                ui.painter().hline(
                    strip.x_range(),
                    strip.bottom() - 0.5,
                    Stroke::new(1.0, palette.border),
                );

                // Tabs shrink like the tabs of a browser before the strip has to scroll.
                let tab_width = if self.tabs.is_empty() {
                    TAB_WIDTH
                } else {
                    (tabs_rect.width() / self.tabs.len() as f32).clamp(TAB_MIN_WIDTH, TAB_WIDTH)
                };
                let content_width = self.tabs.len() as f32 * (tab_width + TAB_GAP) - TAB_GAP;
                let max_scroll = (content_width - tabs_rect.width()).max(0.0);
                if self.reveal_active && !self.tabs.is_empty() {
                    let left = self.active as f32 * (tab_width + TAB_GAP);
                    let right = left + tab_width;
                    if left < self.tab_scroll {
                        self.tab_scroll = left;
                    } else if right > self.tab_scroll + tabs_rect.width() {
                        self.tab_scroll = right - tabs_rect.width();
                    }
                    self.reveal_active = false;
                }
                self.tab_scroll = self.tab_scroll.clamp(0.0, max_scroll);

                let hovered = ui
                    .interact(
                        tabs_rect,
                        ui.make_persistent_id("session_tabs_scroll"),
                        Sense::hover(),
                    )
                    .hovered();
                if hovered {
                    let delta = ui.input(|input| input.smooth_scroll_delta);
                    let delta = if delta.x.abs() >= delta.y.abs() {
                        delta.x
                    } else {
                        delta.y
                    };
                    if delta != 0.0 {
                        self.tab_scroll = (self.tab_scroll - delta).clamp(0.0, max_scroll);
                    }
                }

                ui.scope_builder(egui::UiBuilder::new().max_rect(tabs_rect), |ui| {
                    ui.set_clip_rect(tabs_rect.intersect(ui.clip_rect()));
                    for index in 0..self.tabs.len() {
                        let left = tabs_rect.left() - self.tab_scroll
                            + index as f32 * (tab_width + TAB_GAP);
                        if left + tab_width < tabs_rect.left() || left > tabs_rect.right() {
                            continue;
                        }
                        let rect = egui::Rect::from_min_size(
                            pos2(left, tabs_rect.top()),
                            vec2(tab_width, strip_height),
                        );
                        let (clicked, closed) = ui
                            .scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                                // A tab at the edge of the strip is cut there, not drawn
                                // over the buttons.
                                ui.set_clip_rect(tabs_rect.intersect(ui.clip_rect()));
                                self.draw_tab(ui, index, tab_width, strip_height)
                            })
                            .inner;
                        if clicked {
                            activate = Some(index);
                        }
                        if closed {
                            close = Some(index);
                        }
                    }
                });

                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(actions_rect)
                        .layout(Layout::right_to_left(Align::Center)),
                    |ui| {
                        let active = &self.tabs[self.active];
                        if !active.has_session() {
                            return;
                        }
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
                        if ui
                            .add(theme::secondary_button(&palette, keyboard_label))
                            .clicked()
                        {
                            actions.toggle_keyboard = true;
                        }
                        if let Some(note) = active.tab_info().clipboard {
                            clipboard_icon(ui, &palette, note);
                        }
                    },
                );
            });

        if let Some(index) = activate
            && index != self.active
        {
            self.active = index;
            self.reveal_active = true;
            self.sync_title();
            self.ctx.request_repaint();
        }
        if let Some(index) = close {
            self.close_tab(index, ui.ctx());
        }
        if self.tabs.is_empty() {
            return;
        }
        if actions.disconnect {
            let index = self.active;
            self.close_tab(index, ui.ctx());
        }
        if self.tabs.is_empty() {
            return;
        }
        if actions.toggle_keyboard {
            self.tabs[self.active].toggle_keyboard();
        }
        if actions.send_cad {
            self.tabs[self.active].send_ctrl_alt_del();
        }
    }

    /// One tab: `(clicked, its close button clicked)`.
    fn draw_tab(&mut self, ui: &mut Ui, index: usize, width: f32, height: f32) -> (bool, bool) {
        let palette = self.palette;
        let t = self.t;
        let info = self.tabs[index].tab_info();
        let active = index == self.active;
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
        let fill = if active || response.hovered() {
            palette.surface
        } else {
            Color32::TRANSPARENT
        };
        let corner = CornerRadius {
            nw: 8,
            ne: 8,
            sw: 0,
            se: 0,
        };
        ui.painter().rect_filled(rect, corner, fill);
        if active {
            let underline = egui::Rect::from_min_max(
                pos2(rect.left() + 8.0, rect.bottom() - 2.0),
                pos2(rect.right() - 8.0, rect.bottom()),
            );
            ui.painter().rect_filled(underline, 1.0, palette.accent);
        }
        let mut closed = false;
        // The title and the address get the room the close button leaves; the button itself
        // sits at the right end of the tab, whatever the width of the tab is.
        let close_rect = egui::Rect::from_center_size(
            pos2(rect.right() - 15.0, rect.center().y),
            vec2(18.0, 18.0),
        );
        let text_rect = egui::Rect::from_min_max(
            pos2(rect.left() + 10.0, rect.top() + 4.0),
            pos2(close_rect.left() - 6.0, rect.bottom() - 4.0),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(close_rect), |ui| {
            let close_color = if active || response.hovered() {
                palette.text
            } else {
                palette.text_weak
            };
            let button =
                egui::Button::new(RichText::new("×").size(15.0).color(close_color)).frame(false);
            if ui
                .add_sized(close_rect.size(), button)
                .on_hover_text(t.close)
                .clicked()
            {
                closed = true;
            }
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(text_rect), |ui| {
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, info.dot);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    // The two lines of a tab are one block; the default gap would push
                    // the address under the edge of the strip.
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.add(
                        Label::new(
                            RichText::new(&info.name)
                                .size(12.5)
                                .strong()
                                .color(palette.text),
                        )
                        .truncate()
                        .selectable(false),
                    );
                    // A narrow tab leaves the address to the tooltip: one line of the name
                    // says more than two lines cut in half.
                    if width >= 156.0 {
                        let subtitle = if info.waiting_for_password {
                            t.password.to_owned()
                        } else {
                            info.host.clone()
                        };
                        ui.add(
                            Label::new(RichText::new(subtitle).size(10.0).color(palette.text_weak))
                                .truncate()
                                .selectable(false),
                        );
                    }
                });
            });
        });
        let response = response.on_hover_text(info.tooltip);
        (response.clicked() && !closed, closed)
    }

    /// Only the session whose tab shows announces what this computer's clipboard holds.
    fn focus_tabs(&mut self, focused: bool) {
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            tab.set_focused(index == self.active && focused);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct StripActions {
    disconnect: bool,
    toggle_keyboard: bool,
    send_cad: bool,
}

impl eframe::App for TabsApp {
    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.screen_guard
            .keep(ctx, frame.winit_window(), vec2(140.0, 90.0));

        if ctx.input(|input| input.viewport().close_requested()) && !self.allow_close {
            self.close_everything();
            self.allow_close = true;
        }

        if let Some(path) = &self.close_path
            && self.last_control_check.elapsed() > CONTROL_CHECK
        {
            self.last_control_check = Instant::now();
            if path.exists() && !self.allow_close {
                self.close_everything();
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }

        self.scan_requests();

        let focused = ctx.input(|input| input.viewport().focused.unwrap_or(true));
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            tab.tick(ctx, index == self.active);
        }
        self.focus_tabs(focused);

        // A session the remote side closed the proper way closes its tab, not the window:
        // the other tabs are still there.
        let finished: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.ended_gracefully())
            .map(|(index, _)| index)
            .collect();
        for index in finished.into_iter().rev() {
            self.close_tab(index, ctx);
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        if self.tabs.is_empty() {
            self.render_empty(ui);
            return;
        }
        self.render_tab_strip(ui);
        if self.tabs.is_empty() {
            return;
        }
        let inner = egui::CentralPanel::default().show(ui, |ui| self.tabs[self.active].view_ui(ui));
        let outcome = inner.inner;
        if let Some(note) = self.tabs[self.active].note() {
            note_badge(ui, inner.response.rect, note, &self.palette);
        }
        if outcome.back_to_login {
            self.tabs[self.active].reconnect();
            self.sync_title();
        }
        if outcome.close {
            let index = self.active;
            self.close_tab(index, ui.ctx());
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.close_everything();
    }
}

/// What the shown session has to say for a while — the files that reached the clipboard, a
/// resolution that changes on reconnection — floats over its desktop, out of the way of the
/// strip of tabs. It takes no clicks.
fn note_badge(ui: &Ui, canvas: egui::Rect, text: &str, palette: &Palette) {
    let font = egui::FontId::proportional(11.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, palette.text);
    let padding = vec2(10.0, 6.0);
    let rect = egui::Rect::from_min_size(
        pos2(canvas.left() + 12.0, canvas.top() + 12.0),
        galley.size() + padding * 2.0,
    );
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(6), palette.surface);
    painter.rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(1.0, palette.border),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.min + padding, galley, palette.text);
}

/// The name of the request file the manager leaves for one connection to open in a tab.
/// It sorts by the time it was asked for, so tabs open in the order the user chose them.
fn request_file(dir: &Path, id: &str) -> std::io::Result<PathBuf> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let name = format!("{nanos:020}-{}.{TAB_REQUEST}", uuid::Uuid::new_v4());
    let path = dir.join(&name);
    let temporary = dir.join(format!("{name}.tmp"));
    fs::write(&temporary, id)?;
    fs::rename(&temporary, &path)?;
    Ok(path)
}

/// Asks the window of tabs to open one more connection. The manager writes it; a test writes
/// it too, to see the window open the tab.
pub(crate) fn ask_for_tab(dir: &Path, id: &str) -> std::io::Result<PathBuf> {
    request_file(dir, id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Lang;
    use crate::rdptest;
    use crate::store::Settings;
    use crate::uitest::{click, frame, is_click_target, pictures, texts, widget_rects};
    use egui::{Context, Rect, Vec2};

    const WINDOW: Vec2 = Vec2::new(1024.0, 768.0);

    fn tab_settings() -> Settings {
        Settings {
            clipboard_enabled: false,
            language: crate::i18n::LanguagePreference::En,
            ..Settings::default()
        }
    }

    /// The connections of the servers, saved in a store of their own, and a window of tabs
    /// with a folder for requests. The tabs themselves are opened by the test.
    fn window_of_tabs(
        servers: &[rdptest::TestServer],
        names: &[&str],
        request_dir: Option<PathBuf>,
    ) -> (Context, TabsApp, tempfile::TempDir, Vec<Connection>) {
        let dir = tempfile::tempdir().expect("tempdir");
        let store_path = dir.path().join("connections.json");
        let mut store =
            Store::load_or_default(store_path.clone(), dir.path().to_path_buf()).expect("store");
        let mut connections = Vec::new();
        for (server, name) in servers.iter().zip(names) {
            let id = store.add_connection();
            let connection = store.connection_mut(&id).expect("connection");
            connection.name = (*name).to_owned();
            connection.host = "127.0.0.1".to_owned();
            connection.port = server.port();
            connection.username = "user".to_owned();
            connection.password = "pass".to_owned();
            connection.allow_invalid_cert = true;
            connections.push(connection.clone());
        }
        store.save().expect("save");
        let ctx = Context::default();
        crate::install_fonts(&ctx);
        let app = TabsApp::new(
            &ctx,
            store_path,
            dir.path().to_path_buf(),
            tab_settings(),
            None,
            request_dir,
        );
        (ctx, app, dir, connections)
    }

    /// Frames until every tab of the window is connected and the session that shows has its
    /// picture on the canvas.
    fn settle(ctx: &Context, app: &mut TabsApp) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let shapes = frame(ctx, app, WINDOW, Vec::new());
            let showing = !app.tabs.is_empty()
                && app.tabs.iter().all(|tab| tab.is_connected())
                && !pictures(&shapes).is_empty();
            if showing {
                return;
            }
            assert!(Instant::now() < deadline, "the sessions did not connect");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn two_connections_are_tabs_of_one_window() {
        let first = rdptest::start_test_server();
        let second = rdptest::start_test_server();
        let (ctx, mut app, _dir, connections) =
            window_of_tabs(&[first, second], &["First", "Second"], None);
        app.add_tab(connections[0].clone());
        app.add_tab(connections[1].clone());
        settle(&ctx, &mut app);

        // The last one opened shows.
        assert_eq!(app.active, 1);
        // Both sessions are alive and each has its own picture; the window draws one.
        assert!(app.tabs[0].is_connected() && app.tabs[1].is_connected());
        assert_eq!(
            pictures(&frame(&ctx, &mut app, WINDOW, Vec::new())).len(),
            1
        );
        // Both tabs are on the strip.
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        let names: Vec<&str> = painted.iter().map(|(text, _)| text.as_str()).collect();
        assert!(
            names.contains(&"First") && names.contains(&"Second"),
            "{names:?}"
        );

        // A click on the other tab shows that session: the other one keeps running.
        let first_tab = painted
            .iter()
            .find(|(text, _)| text == "First")
            .map(|(_, rect)| rect)
            .expect("the first tab");
        click(&ctx, &mut app, WINDOW, first_tab.center());
        assert_eq!(app.active, 0);
        assert!(app.tabs[0].is_connected() && app.tabs[1].is_connected());
        assert_eq!(
            pictures(&frame(&ctx, &mut app, WINDOW, Vec::new())).len(),
            1
        );
    }

    #[test]
    fn a_tab_closes_only_its_session() {
        let first = rdptest::start_test_server();
        let second = rdptest::start_test_server();
        let (ctx, mut app, _dir, connections) =
            window_of_tabs(&[first, second], &["First", "Second"], None);
        app.add_tab(connections[0].clone());
        app.add_tab(connections[1].clone());
        settle(&ctx, &mut app);

        // The close button of the first tab, the leftmost of the two crosses.
        let mut crosses: Vec<Rect> = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()))
            .into_iter()
            .filter(|(text, _)| text == "×")
            .map(|(_, rect)| rect)
            .collect();
        crosses.sort_by(|left, right| left.left().total_cmp(&right.left()));
        assert_eq!(crosses.len(), 2, "{crosses:?}");
        click(&ctx, &mut app, WINDOW, crosses[0].center());

        assert_eq!(app.tabs.len(), 1, "only the first tab went");
        assert_eq!(app.tabs[0].connection_id(), connections[1].id);
        assert!(
            app.tabs[0].is_connected(),
            "the other session is still there"
        );
        assert!(!app.allow_close, "the window stays for the other tab");
    }

    #[test]
    fn the_last_tab_takes_the_window_with_it() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir, connections) = window_of_tabs(&[server], &["Only"], None);
        app.add_tab(connections[0].clone());
        settle(&ctx, &mut app);
        let cross = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()))
            .into_iter()
            .find(|(text, _)| text == "×")
            .map(|(_, rect)| rect)
            .expect("the close button");
        click(&ctx, &mut app, WINDOW, cross.center());
        assert!(app.tabs.is_empty());
        assert!(app.allow_close, "the window closes with its last tab");
    }

    #[test]
    fn a_request_of_the_manager_opens_a_tab_in_the_order_it_was_made() {
        let first = rdptest::start_test_server();
        let second = rdptest::start_test_server();
        let requests = tempfile::tempdir().expect("requests");
        let (ctx, mut app, _dir, connections) = window_of_tabs(
            &[first, second],
            &["First", "Second"],
            Some(requests.path().to_path_buf()),
        );
        assert!(app.tabs.is_empty());

        ask_for_tab(requests.path(), &connections[0].id).expect("first request");
        ask_for_tab(requests.path(), &connections[1].id).expect("second request");
        frame(&ctx, &mut app, WINDOW, Vec::new());
        frame(&ctx, &mut app, WINDOW, Vec::new());
        assert_eq!(app.tabs.len(), 2, "both requests opened a tab");
        assert_eq!(app.active, 1, "the last one opened shows");
        settle(&ctx, &mut app);
        assert_eq!(app.tabs[1].connection_id(), connections[1].id);

        // The manager finds the open connections in the folder, to mark their cards.
        let published = fs::read_to_string(requests.path().join(TAB_STATE)).expect("state");
        assert_eq!(
            published,
            format!("{}\n{}", connections[0].id, connections[1].id)
        );
        // The requests themselves are gone.
        let left: Vec<PathBuf> = fs::read_dir(requests.path())
            .expect("requests")
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == TAB_REQUEST)
            })
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn the_strip_has_no_words_of_its_own() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir, connections) = window_of_tabs(&[server], &["Office"], None);
        app.add_tab(connections[0].clone());
        settle(&ctx, &mut app);
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        let painted: Vec<&str> = painted.iter().map(|(text, _)| text.as_str()).collect();
        let t = Lang::En.t();
        // The state and the clipboard are a dot and a mark; their words are tooltips only.
        assert!(!painted.contains(&t.connected), "{painted:?}");
        assert!(!painted.contains(&t.buffer), "{painted:?}");
        assert!(painted.contains(&"Office"), "{painted:?}");
        assert!(painted.contains(&"×"), "{painted:?}");
        // The buttons of the session are still there.
        assert!(painted.contains(&t.disconnect), "{painted:?}");

        // A note of the session floats over its desktop, where the words of the state used to
        // sit in the toolbar of a window of its own.
        app.tabs[0]
            .session_for_test()
            .expect("session")
            .resize_fallback = true;
        let painted: Vec<String> = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()))
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        assert!(
            painted.contains(&t.resize_on_reconnect.to_owned()),
            "{painted:?}"
        );
    }

    #[test]
    fn the_strip_scrolls_to_the_tab_that_opens() {
        let (ctx, mut app, _dir, _connections) = window_of_tabs(&[], &[], None);
        // Six connections without passwords: their tabs ask for one, and no session is
        // started, so the test only has the strip to look at.
        for index in 0..6 {
            app.add_tab(Connection {
                id: format!("tab-{index}"),
                name: format!("Tab {index}"),
                host: "10.0.0.1".to_owned(),
                ..Connection::default()
            });
        }
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        assert_eq!(app.active, 5);
        assert!(app.tab_scroll > 0.0, "the strip scrolled to the new tab");
        assert!(
            painted.iter().any(|(text, _)| text == "Tab 5"),
            "the tab that opened is in view"
        );
        // The tab that opened is fully inside the window, not under the buttons.
        let opened = painted
            .iter()
            .find(|(text, _)| text == "Tab 5")
            .map(|(_, rect)| *rect)
            .expect("the tab that opened");
        assert!(
            opened.left() >= 0.0 && opened.right() <= WINDOW.x,
            "{opened:?}"
        );
    }

    #[test]
    fn the_buttons_never_cover_the_tabs_of_a_narrow_window() {
        let first = rdptest::start_test_server();
        let second = rdptest::start_test_server();
        let (ctx, mut app, _dir, connections) =
            window_of_tabs(&[first, second], &["First", "Second"], None);
        app.add_tab(connections[0].clone());
        app.add_tab(connections[1].clone());
        settle(&ctx, &mut app);
        let narrow = Vec2::new(640.0, 480.0);
        for _ in 0..3 {
            frame(&ctx, &mut app, narrow, Vec::new());
        }

        // The tabs are the tall click targets of the strip; the buttons of the session are
        // shorter but wider than their close buttons.
        let tabs: Vec<Rect> = widget_rects(&ctx, |widget| {
            is_click_target(widget) && widget.rect.height() > 40.0
        });
        let buttons: Vec<Rect> = widget_rects(&ctx, |widget| {
            is_click_target(widget) && widget.rect.height() <= 40.0 && widget.rect.width() > 40.0
        });
        assert_eq!(tabs.len(), 2, "{tabs:?}");
        assert_eq!(buttons.len(), 3, "{buttons:?}");
        let tabs_right = tabs.iter().map(|rect| rect.right()).fold(0.0, f32::max);
        let buttons_left = buttons
            .iter()
            .map(|rect| rect.left())
            .fold(f32::MAX, f32::min);
        assert!(
            tabs_right <= buttons_left,
            "the buttons start at {buttons_left}, the tabs end at {tabs_right}"
        );
    }

    #[test]
    fn the_tab_of_a_session_the_remote_side_ends_goes_alone() {
        let first = rdptest::start_test_server();
        let second = rdptest::start_test_server();
        let (ctx, mut app, _dir, connections) =
            window_of_tabs(&[first, second], &["First", "Second"], None);
        app.add_tab(connections[0].clone());
        app.add_tab(connections[1].clone());
        settle(&ctx, &mut app);

        let session = app.tabs[1].session_for_test().expect("session");
        session.ended = Some("server initiated disconnect".to_owned());
        session.ended_gracefully = true;
        frame(&ctx, &mut app, WINDOW, Vec::new());
        frame(&ctx, &mut app, WINDOW, Vec::new());

        assert_eq!(app.tabs.len(), 1, "only the ended tab went");
        assert!(app.tabs[0].is_connected());
        assert_eq!(app.active, 0);
    }

    #[test]
    fn an_idle_window_of_tabs_asks_for_no_repaint() {
        use eframe::App as _;

        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir, connections) = window_of_tabs(&[server], &["Only"], None);
        app.add_tab(connections[0].clone());
        settle(&ctx, &mut app);

        let mut delays = Vec::new();
        for _ in 0..10 {
            let mut runner = eframe::Frame::_new_kittest();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, WINDOW)),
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
        panic!("an idle window of tabs never stopped asking for a repaint: {delays:?}");
    }
}
