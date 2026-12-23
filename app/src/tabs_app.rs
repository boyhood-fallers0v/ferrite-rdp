//! The window that holds every session opened as a tab, the way a browser holds pages.
//!
//! The manager starts it with the first connection opened in the tab mode and keeps it
//! alive: every further connection is a request file in its folder, and the window opens
//! one more tab for it. A tab that is not shown keeps its session running.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{
    Align, Color32, Context, CornerRadius, FontId, Label, Layout, Margin, RichText, Sense, Stroke,
    Ui, pos2, vec2,
};

use crate::i18n::T;
use crate::session_app::{SessionApp, clipboard_icon};
use crate::store::{Connection, Settings, Store};
use crate::theme::{self, Palette};

/// The height of the strip of tabs: the toolbar of the window of a session.
const TAB_STRIP_HEIGHT: f32 = 36.0;
/// The width of one tab of the strip.
const TAB_WIDTH: f32 = 188.0;
/// The smallest width of a tab whose title is short; longer titles widen the minimum.
const TAB_MIN_WIDTH: f32 = 72.0;
/// How much of the strip the tabs keep free at its top, for their rounded corners.
const TAB_TOP: f32 = 4.0;
const TAB_GAP: f32 = 2.0;
/// The thin bar under the tabs that appears when they no longer fit horizontally.
const TAB_SCROLLBAR_HEIGHT: f32 = 3.0;
/// Width of the triangular scroll buttons at the ends of an overflowing strip.
const TAB_SCROLL_ARROW_WIDTH: f32 = 22.0;
const TAB_TITLE_SIZE: f32 = 12.5;
const TAB_TEXT_LEFT: f32 = 9.0;
const TAB_DOT: f32 = 8.0;
const TAB_DOT_GAP: f32 = 4.0;
const TAB_CLOSE: f32 = 16.0;
const TAB_CLOSE_GAP: f32 = 4.0;
const TAB_CLOSE_RIGHT: f32 = 4.0;
const TAB_CLOSE_TOP: f32 = 3.0;
/// The session buttons share the compact scale of the strip instead of the large forms.
const TAB_ACTION_TEXT_SIZE: f32 = 12.0;
const TAB_ACTION_PAD_X: f32 = 8.0;
const TAB_ACTION_PAD_Y: f32 = 3.0;
const TAB_ACTION_HEIGHT: f32 = 26.0;
const TAB_ACTION_GAP: f32 = 6.0;
/// Everything in a tab apart from its title: left inset, dot, gaps and the close button.
const TAB_CHROME_WIDTH: f32 =
    TAB_TEXT_LEFT + TAB_DOT + TAB_DOT_GAP + TAB_CLOSE_GAP + TAB_CLOSE + TAB_CLOSE_RIGHT;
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
    /// The tab under the pointer while it is dragged to another place.
    tab_drag: Option<TabDrag>,
}

struct TabDrag {
    id: String,
    /// Where the pointer grabbed the tab, from its left edge.
    grab_offset: f32,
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
            tab_drag: None,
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
        self.bring_window_forward();
    }

    fn bring_window_forward(&self) {
        // The window comes forward for a tab the manager asked for: the click on the card
        // happened in another window, and a tab added behind it would go unnoticed.
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.ctx.request_repaint();
    }

    /// Shows a tab that is already open. A request for an open connection must not start a
    /// second RDP session for it: that would take over the old session and close its tab.
    fn activate_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.active = index;
        self.reveal_active = true;
        self.sync_title();
        self.bring_window_forward();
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
                if let Some(index) = self
                    .tabs
                    .iter()
                    .position(|tab| tab.connection_id() == connection.id)
                {
                    self.activate_tab(index);
                } else {
                    self.add_tab(connection);
                }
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
    /// right end. A compact tab is the dot of its state, its name and its close cross; the
    /// address, the words of the state and the clipboard are in the tooltips.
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
                let tab_height = (strip.height() - TAB_SCROLLBAR_HEIGHT).max(0.0);
                let has_session = self.tabs[self.active].has_session();
                let keyboard_label = if self.tabs[self.active].keyboard_capture() {
                    t.keyboard_session
                } else {
                    t.keyboard_local
                };
                // How much the buttons of the session really take: their words differ from
                // language to language, and a guess once put them over the tabs.
                let actions_width = if has_session {
                    let font = FontId::proportional(TAB_ACTION_TEXT_SIZE);
                    let width = |text: &str| {
                        ui.painter()
                            .layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER)
                            .rect
                            .width()
                            .ceil()
                    };
                    let button = |text: &str| width(text) + TAB_ACTION_PAD_X * 2.0 + 2.0;
                    let has_clipboard = self.tabs[self.active].tab_info().clipboard.is_some();
                    let needed = button(t.disconnect)
                        + button(t.ctrl_alt_del)
                        + button(keyboard_label)
                        + TAB_ACTION_GAP * 2.0
                        + if has_clipboard {
                            14.0 + TAB_ACTION_GAP
                        } else {
                            0.0
                        }
                        + 2.0;
                    needed.min(strip.width() * 0.72)
                } else {
                    0.0
                };
                let actions_rect = egui::Rect::from_min_max(
                    pos2(strip.right() - actions_width, strip.top()),
                    pos2(strip.right(), strip.top() + tab_height),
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

                // Each tab shrinks from its usual width down to its own complete title.
                // Only when even those minimums do not fit does the strip start to scroll.
                let title_widths: Vec<f32> = self
                    .tabs
                    .iter()
                    .map(|tab| {
                        ui.painter()
                            .layout_no_wrap(
                                tab.tab_info().name,
                                FontId::proportional(TAB_TITLE_SIZE),
                                Color32::PLACEHOLDER,
                            )
                            .rect
                            .width()
                    })
                    .collect();
                let minimum_widths: Vec<f32> = title_widths
                    .iter()
                    .map(|width| (width + TAB_CHROME_WIDTH + 2.0).ceil().max(TAB_MIN_WIDTH))
                    .collect();
                let preferred_widths: Vec<f32> = minimum_widths
                    .iter()
                    .map(|width| width.max(TAB_WIDTH))
                    .collect();
                let mut tab_widths =
                    fit_tab_widths(&preferred_widths, &minimum_widths, tabs_rect.width());
                let mut content_width = tab_content_width(&tab_widths);
                let mut view_rect = tabs_rect;
                let mut has_arrows = false;
                if content_width > tabs_rect.width() + 0.01 {
                    let arrow_view_width =
                        (tabs_rect.width() - 2.0 * TAB_SCROLL_ARROW_WIDTH).max(0.0);
                    let arrow_widths =
                        fit_tab_widths(&preferred_widths, &minimum_widths, arrow_view_width);
                    let arrow_content = tab_content_width(&arrow_widths);
                    if arrow_content > arrow_view_width + 0.01 {
                        tab_widths = arrow_widths;
                        content_width = arrow_content;
                        view_rect = egui::Rect::from_min_max(
                            pos2(tabs_rect.left() + TAB_SCROLL_ARROW_WIDTH, tabs_rect.top()),
                            pos2(
                                tabs_rect.right() - TAB_SCROLL_ARROW_WIDTH,
                                tabs_rect.bottom(),
                            ),
                        );
                        has_arrows = true;
                    }
                }
                let max_scroll = (content_width - view_rect.width()).max(0.0);
                let tab_start =
                    |index: usize| tab_widths[..index].iter().sum::<f32>() + TAB_GAP * index as f32;
                if self.reveal_active && !self.tabs.is_empty() {
                    let left = tab_start(self.active);
                    let right = left + tab_widths[self.active];
                    if left < self.tab_scroll {
                        self.tab_scroll = left;
                    } else if right > self.tab_scroll + view_rect.width() {
                        self.tab_scroll = right - view_rect.width();
                    }
                    self.reveal_active = false;
                }
                self.tab_scroll = self.tab_scroll.clamp(0.0, max_scroll);

                // `rect_contains_pointer` ignores the tab widgets painted above the strip:
                // a wheel or a swipe still scrolls the strip when the pointer is over a tab.
                if ui.rect_contains_pointer(tabs_rect) {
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

                if max_scroll > 0.0 && tabs_rect.width() > 0.0 {
                    let track = egui::Rect::from_min_max(
                        pos2(view_rect.left(), view_rect.bottom() - TAB_SCROLLBAR_HEIGHT),
                        view_rect.max,
                    );
                    let thumb_width = (view_rect.width() * view_rect.width() / content_width)
                        .clamp(24.0, view_rect.width());
                    let travel = view_rect.width() - thumb_width;
                    let thumb_at = |scroll: f32| {
                        let left = view_rect.left()
                            + if max_scroll > 0.0 {
                                scroll / max_scroll * travel
                            } else {
                                0.0
                            };
                        egui::Rect::from_min_size(
                            pos2(left, track.top()),
                            vec2(thumb_width, TAB_SCROLLBAR_HEIGHT),
                        )
                    };
                    let thumb = thumb_at(self.tab_scroll);
                    let response = ui.interact(
                        track,
                        ui.make_persistent_id("session_tabs_scrollbar"),
                        Sense::click_and_drag(),
                    );
                    if response.dragged() && travel > 0.0 {
                        self.tab_scroll = (self.tab_scroll
                            + response.drag_delta().x * (max_scroll / travel))
                            .clamp(0.0, max_scroll);
                    }
                    if response.clicked()
                        && let Some(pointer) = response.interact_pointer_pos()
                        && !thumb.contains(pointer)
                        && travel > 0.0
                    {
                        self.tab_scroll = ((pointer.x - view_rect.left() - thumb_width / 2.0)
                            / travel)
                            .clamp(0.0, 1.0)
                            * max_scroll;
                    }
                    let thumb = thumb_at(self.tab_scroll);
                    let painter = ui.painter();
                    painter.rect_filled(track, CornerRadius::same(2), palette.border);
                    painter.rect_filled(thumb, CornerRadius::same(2), palette.text_weak);
                }

                if has_arrows {
                    let step = (view_rect.width() * 0.7).max(TAB_MIN_WIDTH);
                    let arrow_rect = |left: f32| {
                        egui::Rect::from_min_size(
                            pos2(left, tabs_rect.top()),
                            vec2(TAB_SCROLL_ARROW_WIDTH, tab_height),
                        )
                    };
                    let arrows = [
                        (
                            arrow_rect(tabs_rect.left()),
                            "session_tabs_arrow_left",
                            std::f32::consts::FRAC_PI_2,
                            self.tab_scroll > 0.01,
                            -step,
                        ),
                        (
                            arrow_rect(tabs_rect.right() - TAB_SCROLL_ARROW_WIDTH),
                            "session_tabs_arrow_right",
                            -std::f32::consts::FRAC_PI_2,
                            self.tab_scroll + 0.01 < max_scroll,
                            step,
                        ),
                    ];
                    let mut arrow_scroll = 0.0;
                    for (rect, id, rotation, enabled, delta) in arrows {
                        let response = ui.interact(rect, ui.make_persistent_id(id), Sense::click());
                        if response.hovered() && enabled {
                            ui.painter().rect_filled(
                                rect.shrink(2.0),
                                CornerRadius::same(5),
                                palette.surface,
                            );
                        }
                        let color = if enabled {
                            palette.text
                        } else {
                            palette.text_weak.gamma_multiply(0.4)
                        };
                        ui.painter().add(egui::Shape::rotated_triangle(
                            egui::Rect::from_center_size(rect.center(), vec2(8.0, 10.0)),
                            rotation,
                            color,
                        ));
                        if response.clicked() && enabled {
                            arrow_scroll = delta;
                        }
                        if response.hovered() && enabled {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                    }
                    if arrow_scroll != 0.0 {
                        self.tab_scroll = (self.tab_scroll + arrow_scroll).clamp(0.0, max_scroll);
                        self.ctx.request_repaint();
                    }
                }

                let tab_lefts: Vec<f32> = {
                    let mut lefts = Vec::with_capacity(tab_widths.len());
                    let mut cursor = view_rect.left() - self.tab_scroll;
                    for width in &tab_widths {
                        lefts.push(cursor);
                        cursor += width + TAB_GAP;
                    }
                    lefts
                };
                ui.scope_builder(egui::UiBuilder::new().max_rect(view_rect), |ui| {
                    ui.set_clip_rect(view_rect.intersect(ui.clip_rect()));
                    let mut drag_start = None;
                    for index in 0..self.tabs.len() {
                        let left = tab_lefts[index];
                        let tab_width = tab_widths[index];
                        if left + tab_width < view_rect.left() || left > view_rect.right() {
                            continue;
                        }
                        let rect = egui::Rect::from_min_size(
                            pos2(left, view_rect.top()),
                            vec2(tab_width, tab_height),
                        );
                        let is_dragged = self
                            .tab_drag
                            .as_ref()
                            .is_some_and(|drag| drag.id == self.tabs[index].connection_id());
                        if is_dragged {
                            let corner = CornerRadius {
                                nw: 8,
                                ne: 8,
                                sw: 0,
                                se: 0,
                            };
                            // The tab itself travels under the pointer; this quiet slot shows
                            // where it will land.
                            ui.painter().rect_filled(rect, corner, palette.surface_alt);
                            ui.painter().rect_stroke(
                                rect.shrink(1.0),
                                corner,
                                Stroke::new(1.0, palette.border),
                                egui::StrokeKind::Inside,
                            );
                            continue;
                        }
                        let (clicked, closed, drag_started) = ui
                            .scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                                // A tab at the edge of the strip is cut there, not drawn
                                // over the buttons.
                                ui.set_clip_rect(view_rect.intersect(ui.clip_rect()));
                                self.draw_tab(ui, index, tab_width, tab_height)
                            })
                            .inner;
                        if clicked {
                            activate = Some(index);
                        }
                        if closed {
                            close = Some(index);
                        }
                        if drag_started {
                            let grab_offset = ui
                                .input(|input| input.pointer.press_origin())
                                .map_or(tab_width / 2.0, |press| press.x - rect.left());
                            drag_start = Some((index, grab_offset));
                        }
                    }
                    if let Some((index, grab_offset)) = drag_start {
                        self.tab_drag = Some(TabDrag {
                            id: self.tabs[index].connection_id().to_owned(),
                            grab_offset,
                        });
                    }
                    let dragging = self.tab_drag.as_ref().and_then(|drag| {
                        self.tabs
                            .iter()
                            .position(|tab| tab.connection_id() == drag.id)
                            .map(|index| (index, drag.grab_offset))
                    });
                    if let Some((mut from, grab_offset)) = dragging {
                        let dragged_width = tab_widths[from];
                        let pointer = ui.input(|input| input.pointer.latest_pos());
                        let down = ui.input(|input| input.pointer.any_down());
                        let released = ui.input(|input| input.pointer.any_released());
                        let cancelled = ui.input(|input| input.key_pressed(egui::Key::Escape));
                        if cancelled || (!down && !released) {
                            self.tab_drag = None;
                            self.ctx.request_repaint();
                        } else if let Some(pointer) = pointer {
                            // Near an edge the strip scrolls while the drag stays on it.
                            if max_scroll > 0.0 {
                                let before = self.tab_scroll;
                                if pointer.x < view_rect.left() + 24.0 {
                                    self.tab_scroll = (self.tab_scroll - 12.0).max(0.0);
                                } else if pointer.x > view_rect.right() - 24.0 {
                                    self.tab_scroll = (self.tab_scroll + 12.0).min(max_scroll);
                                }
                                if self.tab_scroll != before {
                                    self.ctx.request_repaint();
                                }
                            }
                            let ghost_left = (pointer.x - grab_offset).clamp(
                                view_rect.left(),
                                (view_rect.right() - dragged_width).max(view_rect.left()),
                            );
                            let target = tab_drop_index(
                                &tab_widths,
                                ghost_left + dragged_width / 2.0,
                                view_rect.left(),
                                self.tab_scroll,
                            );
                            // Move at once: tabs between the old and the new slot slide now,
                            // not on release. The pointer keeps the dragged tab under itself.
                            if target != from {
                                self.move_tab(from, target);
                                from = target;
                            }
                            if released {
                                self.tab_drag = None;
                                self.ctx.request_repaint();
                            } else {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                                self.paint_dragged_tab(
                                    ui,
                                    from,
                                    ghost_left,
                                    dragged_width,
                                    tab_height,
                                    view_rect,
                                );
                            }
                        } else {
                            self.tab_drag = None;
                            self.ctx.request_repaint();
                        }
                    }
                });

                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(actions_rect)
                        .layout(Layout::right_to_left(Align::Center)),
                    |ui| {
                        ui.spacing_mut().button_padding = vec2(TAB_ACTION_PAD_X, TAB_ACTION_PAD_Y);
                        ui.spacing_mut().interact_size.y = TAB_ACTION_HEIGHT;
                        ui.spacing_mut().item_spacing.x = TAB_ACTION_GAP;
                        let active = &self.tabs[self.active];
                        if !active.has_session() {
                            return;
                        }
                        if ui.add(strip_button(&palette, t.disconnect)).clicked() {
                            actions.disconnect = true;
                        }
                        if ui.add(strip_button(&palette, t.ctrl_alt_del)).clicked() {
                            actions.send_cad = true;
                        }
                        if ui
                            .add(strip_button(&palette, keyboard_label))
                            .on_hover_text(t.keyboard_hint)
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

    /// One tab: `(clicked, its close button clicked, drag started)`.
    fn draw_tab(
        &mut self,
        ui: &mut Ui,
        index: usize,
        width: f32,
        height: f32,
    ) -> (bool, bool, bool) {
        let palette = self.palette;
        let t = self.t;
        let info = self.tabs[index].tab_info();
        let active = index == self.active;
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click_and_drag());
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
        if response.dragged() {
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                corner,
                Stroke::new(2.0, palette.accent),
                egui::StrokeKind::Inside,
            );
        }
        let mut closed = false;
        // The close button sits in the upper right corner, level with the title line.
        let close_rect = egui::Rect::from_min_size(
            pos2(
                rect.right() - TAB_CLOSE_RIGHT - TAB_CLOSE,
                rect.top() + TAB_CLOSE_TOP,
            ),
            vec2(TAB_CLOSE, TAB_CLOSE),
        );
        let text_rect = egui::Rect::from_min_max(
            pos2(rect.left() + TAB_TEXT_LEFT, rect.top() + 2.0),
            pos2(close_rect.left() - TAB_CLOSE_GAP, rect.bottom() - 2.0),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(close_rect), |ui| {
            // The global button metrics are for much larger controls than this cross.
            ui.spacing_mut().button_padding = vec2(0.0, 0.0);
            ui.spacing_mut().interact_size = close_rect.size();
            let close_color = if active || response.hovered() {
                palette.text
            } else {
                palette.text_weak
            };
            let button = egui::Button::new(RichText::new("×").size(14.0).color(close_color))
                .frame(false)
                .min_size(close_rect.size());
            if ui
                .add_sized(close_rect.size(), button)
                .on_hover_text(t.close)
                .clicked()
            {
                closed = true;
            }
        });
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(text_rect)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let (dot, _) = ui.allocate_exact_size(vec2(TAB_DOT, TAB_DOT), Sense::hover());
                ui.painter()
                    .circle_filled(dot.center(), TAB_DOT / 2.0, info.dot);
                ui.add_space(TAB_DOT_GAP);
                ui.add(
                    Label::new(
                        RichText::new(&info.name)
                            .size(TAB_TITLE_SIZE)
                            .strong()
                            .color(palette.text),
                    )
                    .truncate()
                    .selectable(false),
                );
            },
        );
        let clicked = response.clicked() && !closed;
        let press_origin = ui.input(|input| input.pointer.press_origin());
        let drag_started = response.drag_started()
            && !press_origin.is_some_and(|pointer| close_rect.contains(pointer));
        response.on_hover_text(info.tooltip);
        (clicked, closed, drag_started)
    }

    /// The tab that follows the pointer while it is being dragged. The normal tab stays
    /// behind as an empty slot; a shadow and the accent outline lift this one above the rest.
    fn paint_dragged_tab(
        &self,
        ui: &Ui,
        index: usize,
        left: f32,
        width: f32,
        height: f32,
        tabs_rect: egui::Rect,
    ) {
        let palette = self.palette;
        let info = self.tabs[index].tab_info();
        let rect = egui::Rect::from_min_size(pos2(left, tabs_rect.top()), vec2(width, height));
        let corner = CornerRadius {
            nw: 8,
            ne: 8,
            sw: 0,
            se: 0,
        };
        let painter = ui
            .painter()
            .with_clip_rect(tabs_rect.intersect(ui.clip_rect()));
        painter.add(palette.shadow.as_shape(rect, corner));
        painter.rect_filled(rect, corner, palette.surface);
        painter.rect_stroke(
            rect.shrink(0.5),
            corner,
            Stroke::new(1.5, palette.accent),
            egui::StrokeKind::Inside,
        );
        if index == self.active {
            let underline = egui::Rect::from_min_max(
                pos2(rect.left() + 8.0, rect.bottom() - 2.0),
                pos2(rect.right() - 8.0, rect.bottom()),
            );
            painter.rect_filled(underline, 1.0, palette.accent);
        }
        painter.circle_filled(
            pos2(rect.left() + TAB_TEXT_LEFT + TAB_DOT / 2.0, rect.center().y),
            TAB_DOT / 2.0,
            info.dot,
        );
        let text_left = rect.left() + TAB_TEXT_LEFT + TAB_DOT + TAB_DOT_GAP;
        let text_right = rect.right() - TAB_CLOSE_RIGHT - TAB_CLOSE - TAB_CLOSE_GAP;
        painter
            .with_clip_rect(
                egui::Rect::from_min_max(
                    pos2(text_left, rect.top() + 2.0),
                    pos2(text_right, rect.bottom() - 2.0),
                )
                .intersect(tabs_rect),
            )
            .text(
                pos2(text_left, rect.center().y),
                egui::Align2::LEFT_CENTER,
                &info.name,
                FontId::proportional(TAB_TITLE_SIZE),
                palette.text,
            );
        painter.text(
            pos2(
                rect.right() - TAB_CLOSE_RIGHT - TAB_CLOSE / 2.0,
                rect.top() + TAB_CLOSE_TOP + TAB_CLOSE / 2.0,
            ),
            egui::Align2::CENTER_CENTER,
            "×",
            FontId::proportional(14.0),
            palette.text_weak,
        );
    }

    /// Puts a dragged tab at another index and keeps the same session shown.
    fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() || from == to {
            return;
        }
        let active_id = self
            .tabs
            .get(self.active)
            .map(|tab| tab.connection_id().to_owned());
        let tab = self.tabs.remove(from);
        self.tabs.insert(to.min(self.tabs.len()), tab);
        if let Some(active_id) = active_id
            && let Some(index) = self
                .tabs
                .iter()
                .position(|tab| tab.connection_id() == active_id)
        {
            self.active = index;
        }
        self.sync_title();
        self.publish();
        self.ctx.request_repaint();
    }

    /// Only the session whose tab shows announces what this computer's clipboard holds.
    fn focus_tabs(&mut self, focused: bool) {
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            tab.set_focused(index == self.active && focused);
        }
    }
}

/// The width of all tabs and the gaps between them.
fn tab_content_width(widths: &[f32]) -> f32 {
    widths.iter().sum::<f32>() + TAB_GAP * widths.len().saturating_sub(1) as f32
}

/// Fits tabs between their preferred and minimum widths. If even the minimums do not fit,
/// the strip overflows and scrolls rather than cutting a title.
fn fit_tab_widths(preferred: &[f32], minimum: &[f32], available: f32) -> Vec<f32> {
    if preferred.is_empty() {
        return Vec::new();
    }
    let gaps = TAB_GAP * (preferred.len() - 1) as f32;
    let minimum_total = minimum.iter().sum::<f32>() + gaps;
    let preferred_total = preferred.iter().sum::<f32>() + gaps;
    if preferred_total <= available {
        return preferred.to_vec();
    }
    if minimum_total >= available {
        return minimum.to_vec();
    }
    let flex = (available - minimum_total) / (preferred_total - minimum_total);
    minimum
        .iter()
        .zip(preferred)
        .map(|(minimum, preferred)| minimum + (preferred - minimum) * flex)
        .collect()
}

/// The index whose slot centre is closest to the dragged tab's centre.
fn tab_drop_index(widths: &[f32], pointer_x: f32, left: f32, scroll: f32) -> usize {
    if widths.len() <= 1 {
        return 0;
    }
    let pointer_x = pointer_x - left + scroll;
    let mut start = 0.0;
    let mut closest = 0;
    let mut distance = f32::INFINITY;
    for (index, width) in widths.iter().enumerate() {
        let centre = start + width / 2.0;
        let this_distance = (centre - pointer_x).abs();
        if this_distance < distance {
            distance = this_distance;
            closest = index;
        }
        start += width + TAB_GAP;
    }
    closest
}

/// A button of the tab strip: smaller text, tighter padding and softer corners than the
/// spacious buttons of forms and dialogs.
fn strip_button(palette: &Palette, text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(
        RichText::new(text.into())
            .size(TAB_ACTION_TEXT_SIZE)
            .color(palette.text),
    )
    .fill(palette.surface)
    .stroke(Stroke::new(1.0, palette.border))
    .corner_radius(CornerRadius::same(6))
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
        crate::window::wake_while_minimized(ctx, frame.winit_window());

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
        let inner = egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(self.palette.bg))
            .show(ui, |ui| self.tabs[self.active].view_ui(ui));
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
    use crate::uitest::{
        click, fill_at, frame, frame_raw, is_click_target, pictures, text_rect, texts,
        wait_for_tooltip, widget_rects,
    };
    use egui::{
        Context, Event, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, RawInput, Rect,
        Shape, TouchPhase, Vec2, pos2, vec2,
    };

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

    /// The title as painted inside the tab strip (the same name may also be in a password form).
    fn strip_title(painted: &[(String, Rect)], text: &str) -> Option<Rect> {
        painted
            .iter()
            .find(|(label, rect)| label == text && rect.bottom() <= TAB_STRIP_HEIGHT)
            .map(|(_, rect)| *rect)
    }

    /// The clickable rectangle of the whole tab whose title is painted in the strip.
    fn tab_rect_for(ctx: &Context, painted: &[(String, Rect)], name: &str) -> Option<Rect> {
        let title = strip_title(painted, name)?;
        widget_rects(ctx, |widget| {
            // A tab also senses drag, so it is not the plain click-target helper.
            widget.sense.senses_click()
                && widget.rect.width() > 40.0
                && widget.rect.contains(title.center())
        })
        .into_iter()
        .min_by(|left, right| {
            (left.width() * left.height()).total_cmp(&(right.width() * right.height()))
        })
    }

    /// Texts whose label had to be cut with an ellipsis to fit.
    fn elided_texts(shapes: &[Shape]) -> Vec<String> {
        fn walk(shape: &Shape, found: &mut Vec<String>) {
            match shape {
                Shape::Text(text) if text.galley.elided => {
                    found.push(text.galley.job.text.clone());
                }
                Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, found)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        shapes.iter().for_each(|shape| walk(shape, &mut found));
        found
    }

    /// One timed frame, so egui's wheel smoothing and touchpad inertia advance.
    fn timed_frame(
        ctx: &Context,
        app: &mut TabsApp,
        time: &mut f64,
        events: Vec<Event>,
    ) -> Vec<Shape> {
        *time += 0.02;
        frame_raw(
            ctx,
            app,
            RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), WINDOW)),
                time: Some(*time),
                events,
                ..Default::default()
            },
        )
    }

    fn tab_without_password(index: usize) -> Connection {
        Connection {
            id: format!("tab-{index}"),
            name: format!("Office {index}"),
            host: "10.0.0.1".to_owned(),
            ..Connection::default()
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
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        let mut crosses: Vec<Rect> = painted
            .iter()
            .filter(|(text, _)| text == "×")
            .map(|(_, rect)| *rect)
            .collect();
        crosses.sort_by(|left, right| left.left().total_cmp(&right.left()));
        assert_eq!(crosses.len(), 2, "{crosses:?}");
        let title = strip_title(&painted, "First").expect("the title of the first tab");
        let first_tab = tab_rect_for(&ctx, &painted, "First").expect("the first tab");
        let close_targets: Vec<Rect> = widget_rects(&ctx, |widget| {
            is_click_target(widget) && widget.rect.width() <= 20.0
        });
        assert!(
            crosses[0].center().y < first_tab.center().y
                && crosses[0].top() < title.top()
                && crosses[0].center().x > first_tab.center().x,
            "the close cross is in the upper right corner: {crosses:?}, {first_tab:?}, {title:?}, {close_targets:?}"
        );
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
    fn a_request_for_an_open_connection_shows_its_tab_instead_of_opening_another() {
        let first = rdptest::start_test_server();
        let second = rdptest::start_test_server();
        let requests = tempfile::tempdir().expect("requests");
        let (ctx, mut app, _dir, connections) = window_of_tabs(
            &[first, second],
            &["First", "Second"],
            Some(requests.path().to_path_buf()),
        );
        app.add_tab(connections[0].clone());
        app.add_tab(connections[1].clone());
        settle(&ctx, &mut app);
        assert_eq!(app.active, 1);
        let ids: Vec<String> = app
            .tabs
            .iter()
            .map(|tab| tab.connection_id().to_owned())
            .collect();
        let first_title = app.tabs[0].window_title();

        ask_for_tab(requests.path(), &connections[0].id).expect("request for the open tab");
        app.last_request_scan = Instant::now() - REQUEST_SCAN;
        let _ = frame(&ctx, &mut app, WINDOW, Vec::new());

        assert_eq!(app.tabs.len(), 2, "no second session was opened");
        assert_eq!(app.active, 0, "the click shows the existing first tab");
        assert_eq!(
            app.title, first_title,
            "the window title follows the shown tab"
        );
        assert_eq!(app.tabs[0].connection_id(), connections[0].id);
        assert!(app.tabs[0].is_connected(), "the old session keeps running");
        assert_eq!(
            app.tabs
                .iter()
                .map(|tab| tab.connection_id().to_owned())
                .collect::<Vec<_>>(),
            ids,
            "the tab order did not change"
        );

        // A repeated click on the tab that is already shown is a no-op as well.
        ask_for_tab(requests.path(), &connections[0].id).expect("repeated request");
        app.last_request_scan = Instant::now() - REQUEST_SCAN;
        let _ = frame(&ctx, &mut app, WINDOW, Vec::new());
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active, 0);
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
    fn the_keyboard_switch_explains_both_modes_on_hover() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir, connections) = window_of_tabs(&[server], &["Office"], None);
        app.add_tab(connections[0].clone());
        settle(&ctx, &mut app);
        let t = Lang::En.t();
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        let button = text_rect(&painted, t.keyboard_session).expect("the keyboard switch");
        assert!(
            wait_for_tooltip(&ctx, &mut app, WINDOW, button.center(), t.keyboard_hint),
            "the switch must explain both modes: {:?}",
            texts(&frame(&ctx, &mut app, WINDOW, Vec::new()))
        );
    }

    #[test]
    fn the_desktop_fills_the_window_below_the_compact_strip() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir, connections) = window_of_tabs(&[server], &["Full"], None);
        app.add_tab(connections[0].clone());
        settle(&ctx, &mut app);

        let expected = Rect::from_min_max(pos2(0.0, TAB_STRIP_HEIGHT), pos2(WINDOW.x, WINDOW.y));
        let deadline = Instant::now() + Duration::from_secs(20);
        let shown = loop {
            let shapes = frame(&ctx, &mut app, WINDOW, Vec::new());
            if let Some((rect, _)) = pictures(&shapes).into_iter().next()
                && (rect.min - expected.min).length() < 0.5
                && (rect.max - expected.max).length() < 0.5
            {
                break rect;
            }
            assert!(Instant::now() < deadline, "the desktop kept margins");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(shown, expected);
    }

    #[test]
    fn the_strip_scrolls_to_the_tab_that_opens() {
        let (ctx, mut app, _dir, _connections) = window_of_tabs(&[], &[], None);
        // Fourteen connections without passwords: their tabs ask for one, and no session is
        // started, so the test only has the strip to look at.
        for index in 0..14 {
            app.add_tab(tab_without_password(index));
        }
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        assert_eq!(app.active, 13);
        assert!(app.tab_scroll > 0.0, "the strip scrolled to the new tab");
        assert!(
            painted.iter().any(|(text, _)| text == "Office 13"),
            "the tab that opened is in view"
        );
        // The tab that opened is fully inside the window, not under the buttons.
        let opened = painted
            .iter()
            .find(|(text, _)| text == "Office 13")
            .map(|(_, rect)| *rect)
            .expect("the tab that opened");
        assert!(
            opened.left() >= 0.0 && opened.right() <= WINDOW.x,
            "{opened:?}"
        );
    }

    #[test]
    fn tabs_take_a_new_place_when_dragged() {
        let (ctx, mut app, _dir, _connections) = window_of_tabs(&[], &[], None);
        for index in 0..3 {
            app.add_tab(tab_without_password(index));
        }
        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        let first = strip_title(&painted, "Office 0").expect("the first title");
        let second_title = strip_title(&painted, "Office 1").expect("the second title");
        let third = strip_title(&painted, "Office 2").expect("the third title");
        let active_id = app.tabs[app.active].connection_id().to_owned();

        let press = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        };
        frame(
            &ctx,
            &mut app,
            WINDOW,
            vec![Event::PointerMoved(third.center())],
        );
        frame(&ctx, &mut app, WINDOW, vec![press(third.center(), true)]);

        // Passing the middle tab moves it right while the pointer is still held.
        frame(
            &ctx,
            &mut app,
            WINDOW,
            vec![Event::PointerMoved(second_title.center())],
        );
        let order: Vec<&str> = app.tabs.iter().map(|tab| tab.connection_id()).collect();
        assert_eq!(order, ["tab-0", "tab-2", "tab-1"]);
        assert_eq!(app.tabs[app.active].connection_id(), active_id);

        let shapes = frame(
            &ctx,
            &mut app,
            WINDOW,
            vec![Event::PointerMoved(first.center())],
        );

        let order: Vec<&str> = app.tabs.iter().map(|tab| tab.connection_id()).collect();
        // Reaching the first tab shifts the group again, still before the button is released.
        assert_eq!(order, ["tab-2", "tab-0", "tab-1"]);
        assert_eq!(app.tabs[app.active].connection_id(), active_id);
        assert!(app.tab_drag.is_some());
        assert!(
            texts(&shapes).iter().any(|(label, _)| label == "Office 2"),
            "the tab follows the pointer while it is being dragged"
        );

        frame(&ctx, &mut app, WINDOW, vec![press(first.center(), false)]);
        assert!(app.tab_drag.is_none());

        let painted = texts(&frame(&ctx, &mut app, WINDOW, Vec::new()));
        let third = strip_title(&painted, "Office 2").expect("the moved title");
        let first = strip_title(&painted, "Office 0").expect("the first title");
        let second = strip_title(&painted, "Office 1").expect("the second title");
        assert!(third.left() < first.left() && first.left() < second.left());
    }

    #[test]
    fn a_tab_drop_uses_the_visible_slots_after_scrolling() {
        let widths = [100.0; 3];
        assert_eq!(tab_drop_index(&widths, 150.0, 100.0, 0.0), 0);
        assert_eq!(tab_drop_index(&widths, 252.0, 100.0, 102.0), 2);
        assert_eq!(tab_drop_index(&widths, 0.0, 100.0, 0.0), 0);
        assert_eq!(tab_drop_index(&widths, 900.0, 100.0, 0.0), 2);
    }

    #[test]
    fn tabs_shrink_without_losing_their_titles_and_then_scroll() {
        let (ctx, mut app, _dir, _connections) = window_of_tabs(&[], &[], None);
        app.add_tab(tab_without_password(0));
        let shapes = frame(&ctx, &mut app, WINDOW, Vec::new());
        let painted = texts(&shapes);
        let first = tab_rect_for(&ctx, &painted, "Office 0").expect("the first tab");
        assert!(first.height() < 30.0, "the tab is compact: {first:?}");
        assert_eq!(first.width(), TAB_WIDTH);

        // Six tabs fit: each became narrower than a single tab, but its title stayed whole.
        for index in 1..6 {
            app.add_tab(tab_without_password(index));
        }
        let shapes = frame(&ctx, &mut app, WINDOW, Vec::new());
        let painted = texts(&shapes);
        assert!(
            fill_at(
                &shapes,
                pos2(WINDOW.x - 20.0, WINDOW.y - 20.0),
                app.palette.bg
            ),
            "the panel without margins keeps the theme background"
        );
        let tabs: Vec<Rect> = (0..6)
            .map(|index| {
                tab_rect_for(&ctx, &painted, &format!("Office {index}")).expect("a visible tab")
            })
            .collect();
        assert_eq!(tabs.len(), 6, "{tabs:?}");
        assert!(tabs[0].width() < TAB_WIDTH, "{tabs:?}");
        assert!(
            tabs.iter()
                .all(|tab| (tab.width() - tabs[0].width()).abs() < 0.01),
            "{tabs:?}"
        );
        assert!(
            elided_texts(&shapes).is_empty(),
            "{:?}",
            elided_texts(&shapes)
        );
        let bar = pos2(
            WINDOW.x / 2.0,
            TAB_STRIP_HEIGHT - TAB_SCROLLBAR_HEIGHT / 2.0,
        );
        assert!(!fill_at(&shapes, bar, app.palette.text_weak));

        // Fourteen do not fit even at the smallest complete-title width: the strip scrolls
        // and shows its bar instead of abbreviating the names.
        for index in 6..14 {
            app.add_tab(tab_without_password(index));
        }
        let shapes = frame(&ctx, &mut app, WINDOW, Vec::new());
        assert!(app.tab_scroll > 0.0);
        assert!(
            elided_texts(&shapes).is_empty(),
            "no title is cut: {:?}",
            elided_texts(&shapes)
        );
        assert!(fill_at(&shapes, bar, app.palette.text_weak));
    }

    #[test]
    fn the_strip_scrolls_with_the_mouse_wheel_and_the_touchpad() {
        let (ctx, mut app, _dir, _connections) = window_of_tabs(&[], &[], None);
        for index in 0..14 {
            app.add_tab(tab_without_password(index));
        }
        frame(&ctx, &mut app, WINDOW, Vec::new());
        app.active = 0;
        app.tab_scroll = 0.0;
        app.reveal_active = true;
        frame(&ctx, &mut app, WINDOW, Vec::new());
        assert_eq!(app.tab_scroll, 0.0);
        let on_strip = pos2(WINDOW.x / 2.0, TAB_STRIP_HEIGHT / 2.0);
        frame(&ctx, &mut app, WINDOW, vec![Event::PointerMoved(on_strip)]);
        let mut time = 10.0;

        // A mouse wheel line moves the tabs even while the pointer is over a tab itself.
        timed_frame(
            &ctx,
            &mut app,
            &mut time,
            vec![Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0.0, -1.0),
                phase: TouchPhase::Move,
                source: MouseWheelSource::Wheel,
                modifiers: Modifiers::default(),
            }],
        );
        for _ in 0..30 {
            timed_frame(&ctx, &mut app, &mut time, Vec::new());
        }
        assert!(app.tab_scroll > 0.0, "the wheel scrolled the strip");

        // A touchpad reports points; a vertical swipe over the strip does the same.
        app.active = 0;
        app.tab_scroll = 0.0;
        app.reveal_active = false;
        timed_frame(&ctx, &mut app, &mut time, Vec::new());
        timed_frame(
            &ctx,
            &mut app,
            &mut time,
            vec![Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: vec2(0.0, -48.0),
                phase: TouchPhase::Move,
                source: MouseWheelSource::Trackpad,
                modifiers: Modifiers::default(),
            }],
        );
        assert!(app.tab_scroll > 0.0, "the touchpad scrolled the strip");
    }

    #[test]
    fn an_overflowing_strip_has_left_and_right_arrow_buttons() {
        let (ctx, mut app, _dir, _connections) = window_of_tabs(&[], &[], None);
        for index in 0..14 {
            app.add_tab(tab_without_password(index));
        }
        let _ = frame(&ctx, &mut app, WINDOW, Vec::new());
        app.active = 0;
        app.tab_scroll = 0.0;
        app.reveal_active = false;
        let _ = frame(&ctx, &mut app, WINDOW, Vec::new());

        let arrow = |ctx: &Context| {
            let mut arrows = widget_rects(ctx, |widget| {
                widget.sense.senses_click()
                    && widget.rect.width() <= TAB_SCROLL_ARROW_WIDTH + 1.0
                    && widget.rect.height() > 20.0
            });
            arrows.sort_by(|left, right| left.left().total_cmp(&right.left()));
            arrows
        };
        let arrows = arrow(&ctx);
        assert_eq!(arrows.len(), 2, "{arrows:?}");
        assert!(arrows[0].left() < arrows[0].right());
        assert!(arrows[1].right() <= WINDOW.x);

        // At the left edge the left arrow is disabled; the right one scrolls forward.
        click(&ctx, &mut app, WINDOW, arrows[0].center());
        assert_eq!(app.tab_scroll, 0.0);
        click(&ctx, &mut app, WINDOW, arrows[1].center());
        assert!(app.tab_scroll > 0.0, "the right arrow scrolls the strip");
        let scrolled = app.tab_scroll;
        let arrows = arrow(&ctx);
        click(&ctx, &mut app, WINDOW, arrows[0].center());
        assert!(
            app.tab_scroll < scrolled,
            "the left arrow scrolls the strip back"
        );

        // With no overflow there are no arrow buttons.
        let single = tempfile::tempdir().expect("single");
        let (ctx, mut app, _dir, _connections) =
            window_of_tabs(&[], &[], Some(single.path().to_path_buf()));
        app.add_tab(tab_without_password(0));
        let _ = frame(&ctx, &mut app, WINDOW, Vec::new());
        assert_eq!(arrow(&ctx).len(), 0);
    }

    #[test]
    fn tabs_shrink_to_their_own_title_widths_before_scrolling() {
        let preferred = [188.0, 188.0, 188.0];
        let minimum = [72.0, 120.0, 100.0];
        let fitted = fit_tab_widths(&preferred, &minimum, 400.0);
        assert!(fitted[0] < fitted[1], "each tab keeps its own text width");
        assert!(fitted[2] < fitted[1]);
        assert!(fitted[0] >= minimum[0] && fitted[1] >= minimum[1]);
        assert!((tab_content_width(&fitted) - 400.0).abs() < 0.01);
        assert_eq!(fit_tab_widths(&preferred, &minimum, 1000.0), preferred);
        assert_eq!(fit_tab_widths(&preferred, &minimum, 290.0), minimum);
        assert!(tab_content_width(&minimum) > 290.0, "it scrolls now");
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
        let _ = frame(&ctx, &mut app, narrow, Vec::new());
        let painted = texts(&frame(&ctx, &mut app, narrow, Vec::new()));
        let tabs: Vec<Rect> = ["First", "Second"]
            .iter()
            .map(|name| tab_rect_for(&ctx, &painted, name).expect("a tab"))
            .collect();
        let t = Lang::En.t();
        let labels = [t.disconnect, t.ctrl_alt_del, t.keyboard_session];
        let buttons: Vec<Rect> = labels
            .iter()
            .map(|label| {
                let text = text_rect(&painted, label).expect("the button label");
                widget_rects(&ctx, |widget| {
                    is_click_target(widget) && widget.rect.contains(text.center())
                })
                .into_iter()
                .min_by(|left, right| {
                    (left.width() * left.height()).total_cmp(&(right.width() * right.height()))
                })
                .expect("the button")
            })
            .collect();
        assert_eq!(tabs.len(), 2, "{tabs:?}");
        assert_eq!(buttons.len(), 3, "{buttons:?}");
        assert!(
            buttons.iter().all(|rect| rect.bottom() <= TAB_STRIP_HEIGHT),
            "the compact buttons stay inside the strip: {buttons:?}"
        );
        for (label, button) in labels.iter().zip(&buttons) {
            let text = text_rect(&painted, label).expect("the button label");
            assert!(
                button.height() <= 28.0,
                "the button {label:?} keeps the compact height: {button:?}"
            );
            assert!(
                button.width() - text.width() <= 22.0,
                "the button {label:?} keeps tight horizontal padding: {button:?}, {text:?}"
            );
            assert!(
                button.contains_rect(text),
                "the button {label:?} contains its whole label: {button:?}, {text:?}"
            );
        }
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
    fn the_action_buttons_are_compact_in_every_language() {
        let server = rdptest::start_test_server();
        let (ctx, mut app, _dir, connections) = window_of_tabs(&[server], &["Only"], None);
        app.add_tab(connections[0].clone());
        settle(&ctx, &mut app);
        let narrow = Vec2::new(640.0, 480.0);
        let _ = frame(&ctx, &mut app, narrow, Vec::new());

        for lang in [Lang::En, Lang::Ru, Lang::Es, Lang::Fr, Lang::Zh, Lang::Ar] {
            app.t = lang.t();
            let painted = texts(&frame(&ctx, &mut app, narrow, Vec::new()));
            let t = lang.t();
            let labels = [t.disconnect, t.ctrl_alt_del, t.keyboard_session];
            let tab = tab_rect_for(&ctx, &painted, "Only").expect("the tab");
            let mut buttons = Vec::new();
            for label in labels {
                let text = text_rect(&painted, label).expect("the button label");
                let button = widget_rects(&ctx, |widget| {
                    is_click_target(widget) && widget.rect.contains(text.center())
                })
                .into_iter()
                .min_by(|left, right| {
                    (left.width() * left.height()).total_cmp(&(right.width() * right.height()))
                })
                .expect("the button");
                assert!(button.height() <= 28.0, "{lang:?}: {label}: {button:?}");
                assert!(
                    button.width() - text.width() <= 22.0,
                    "{lang:?}: {label}: {button:?}, {text:?}"
                );
                assert!(
                    button.contains_rect(text)
                        && button.bottom() <= TAB_STRIP_HEIGHT
                        && button.left() >= tab.right(),
                    "{lang:?}: {label}: {button:?}, {tab:?}"
                );
                buttons.push(button);
            }
            for pair in buttons.windows(2) {
                assert!(
                    pair[0].right() <= pair[1].left() || pair[1].right() <= pair[0].left(),
                    "{lang:?}: buttons overlap: {pair:?}"
                );
            }
        }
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
