use std::path::PathBuf;
use std::time::Instant;

use eframe::CreationContext;
use egui::{Context, Frame, RichText, TextEdit, Ui};
use zeroize::Zeroize as _;

use crate::i18n::T;
use crate::keyboard_lang;
use crate::store::{CardColor, Connection, DisplayMode, Store};
use crate::theme::{self, Palette};

pub fn run(store_path: PathBuf, data_dir: PathBuf, id: Option<String>) -> eframe::Result {
    let (store, saved_connection) =
        match Store::load_or_default(store_path.clone(), data_dir.clone()) {
            Ok(store) => {
                let connection = id.as_deref().and_then(|id| store.connection(id).cloned());
                (store, connection)
            }
            Err(_) => (Store::empty(store_path.clone(), data_dir.clone()), None),
        };

    let is_new = saved_connection.is_none();
    let draft = saved_connection.unwrap_or_default();
    let settings = store.settings().clone();
    let t = settings.language.resolve().t();
    let title = if is_new {
        format!("{} — Ferrite RDP", t.new_connection)
    } else {
        format!("{} — Ferrite RDP", draft.display_name())
    };

    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        viewport: crate::viewport(title)
            .with_inner_size([580.0, 760.0])
            .with_min_inner_size([500.0, 600.0]),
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
            Ok(Box::new(EditorApp::new(
                cc, store_path, data_dir, draft, is_new, settings,
            )))
        }),
    )
}

struct EditorApp {
    ctx: Context,
    store_path: PathBuf,
    data_dir: PathBuf,
    draft: Connection,
    is_new: bool,
    show_password: bool,
    error: Option<String>,
    lang_guard: Option<keyboard_lang::InputSourceGuard>,
    t: &'static T,
    palette: Palette,
    allow_close: bool,
    saved: bool,
    started: Instant,
}

impl EditorApp {
    fn new(
        cc: &CreationContext<'_>,
        store_path: PathBuf,
        data_dir: PathBuf,
        draft: Connection,
        is_new: bool,
        settings: crate::store::Settings,
    ) -> Self {
        let lang = settings.language.resolve();
        theme::apply(&cc.egui_ctx, settings.appearance());
        crate::window::allow_full_screen(cc.winit_window());
        Self {
            ctx: cc.egui_ctx.clone(),
            store_path,
            data_dir,
            draft,
            is_new,
            show_password: false,
            error: None,
            lang_guard: None,
            t: lang.t(),
            palette: theme::palette(settings.appearance()),
            allow_close: false,
            saved: false,
            started: Instant::now(),
        }
    }

    fn save(&mut self) {
        self.error = None;
        self.draft.host = self.draft.host.trim().to_owned();
        if self.draft.host.is_empty() {
            self.error = Some(self.t.host_required.to_owned());
            return;
        }
        if self.draft.name.trim().is_empty() {
            self.draft.name = self.draft.host.clone();
        }
        let result = Store::load_or_default(self.store_path.clone(), self.data_dir.clone())
            .and_then(|mut store| {
                let is_new = self.is_new || store.connection(&self.draft.id).is_none();
                store.upsert_connection(self.draft.clone(), is_new);
                store.save()
            });
        match result {
            Ok(()) => {
                self.saved = true;
                self.allow_close = true;
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(error) => {
                self.error = Some(format!("{error:#}"));
            }
        }
    }

    fn render_header(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let t = self.t;
        egui::Panel::top("editor_header")
            .exact_size(64.0)
            .show(ui, |ui| {
                theme::header(
                    ui,
                    &p,
                    if self.is_new {
                        t.new_connection
                    } else {
                        t.edit_connection
                    },
                    |ui| {
                        if ui.add(theme::accent_button(&p, t.save)).clicked() {
                            self.save();
                        }
                        if ui.add(theme::secondary_button(&p, t.cancel)).clicked() {
                            self.allow_close = true;
                            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    },
                );
            });
    }

    fn render_form(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let t = self.t;
        egui::CentralPanel::default().show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(16, 8))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("editor_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_max_width((ui.available_width() - 8.0).max(320.0));

                            Frame::new()
                                .fill(p.surface)
                                .stroke(egui::Stroke::new(1.0, p.border))
                                .corner_radius(egui::CornerRadius::same(12))
                                .inner_margin(egui::Margin::same(16))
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
                                                TextEdit::singleline(&mut self.draft.name)
                                                    .desired_width(f32::INFINITY),
                                            );
                                            ui.end_row();

                                            ui.label(t.card_color);
                                            ui.horizontal(|ui| {
                                                if ui
                                                    .selectable_label(
                                                        self.draft.color.is_none(),
                                                        t.color_default,
                                                    )
                                                    .clicked()
                                                {
                                                    self.draft.color = None;
                                                }
                                                let colors = CardColor::ALL
                                                    .map(|color| theme::card_fill(&p, color));
                                                let selected =
                                                    CardColor::ALL.iter().position(|color| {
                                                        Some(*color) == self.draft.color
                                                    });
                                                if let Some(index) = theme::swatch_row(
                                                    ui, &p, &colors, selected, p.accent,
                                                ) {
                                                    self.draft.color = Some(CardColor::ALL[index]);
                                                }
                                            });
                                            ui.end_row();

                                            ui.label(t.server);
                                            ui.horizontal(|ui| {
                                                ui.add(
                                                    TextEdit::singleline(&mut self.draft.host)
                                                        .hint_text("host / IP")
                                                        .desired_width(220.0),
                                                );
                                                ui.label(t.port);
                                                ui.add(
                                                    egui::DragValue::new(&mut self.draft.port)
                                                        .range(1..=65535),
                                                );
                                            });
                                            ui.end_row();

                                            ui.label(t.username);
                                            ui.add(
                                                TextEdit::singleline(&mut self.draft.username)
                                                    .desired_width(f32::INFINITY),
                                            );
                                            ui.end_row();

                                            ui.label(t.domain);
                                            ui.add(
                                                TextEdit::singleline(&mut self.draft.domain)
                                                    .desired_width(f32::INFINITY),
                                            );
                                            ui.end_row();

                                            ui.label(t.password);
                                            ui.horizontal_wrapped(|ui| {
                                                let response = ui.add(
                                                    TextEdit::singleline(&mut self.draft.password)
                                                        .password(!self.show_password)
                                                        .hint_text(t.password_hint)
                                                        .desired_width(220.0),
                                                );
                                                keyboard_lang::ensure_english(
                                                    &mut self.lang_guard,
                                                    response.has_focus(),
                                                );
                                                ui.checkbox(
                                                    &mut self.show_password,
                                                    t.show_password,
                                                );
                                                if ui.button(t.paste).clicked()
                                                    && let Ok(mut clipboard) =
                                                        arboard::Clipboard::new()
                                                    && let Ok(text) = clipboard.get_text()
                                                {
                                                    self.draft.password = text;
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
                                .stroke(egui::Stroke::new(1.0, p.border))
                                .corner_radius(egui::CornerRadius::same(12))
                                .inner_margin(egui::Margin::same(16))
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
                                                    self.draft.display_mode == mode,
                                                    label,
                                                )
                                                .clicked()
                                            {
                                                self.draft.display_mode = mode;
                                            }
                                        }
                                    });
                                    ui.add_space(8.0);
                                    if self.draft.display_mode == DisplayMode::Dynamic {
                                        ui.horizontal(|ui| {
                                            ui.label(t.start_size);
                                            ui.add(
                                                egui::DragValue::new(&mut self.draft.window_width)
                                                    .range(640.0..=3840.0)
                                                    .speed(1.0),
                                            );
                                            ui.label("×");
                                            ui.add(
                                                egui::DragValue::new(&mut self.draft.window_height)
                                                    .range(480.0..=2160.0)
                                                    .speed(1.0),
                                            );
                                        });
                                    } else {
                                        ui.horizontal(|ui| {
                                            ui.label(t.resolution);
                                            ui.add(
                                                egui::DragValue::new(&mut self.draft.desktop_width)
                                                    .range(640..=7680)
                                                    .speed(1.0),
                                            );
                                            ui.label("×");
                                            ui.add(
                                                egui::DragValue::new(
                                                    &mut self.draft.desktop_height,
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
                                .stroke(egui::Stroke::new(1.0, p.border))
                                .corner_radius(egui::CornerRadius::same(12))
                                .inner_margin(egui::Margin::same(16))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.label(section_title(t.security));
                                    ui.add_space(6.0);
                                    ui.checkbox(
                                        &mut self.draft.allow_invalid_cert,
                                        t.allow_invalid,
                                    );
                                    ui.label(
                                        RichText::new(t.invalid_hint).size(11.0).color(p.warning),
                                    );
                                });

                            ui.add_space(10.0);
                            Frame::new()
                                .fill(p.surface)
                                .stroke(egui::Stroke::new(1.0, p.border))
                                .corner_radius(egui::CornerRadius::same(12))
                                .inner_margin(egui::Margin::same(16))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.label(section_title(t.notes));
                                    ui.add_space(6.0);
                                    ui.add(
                                        TextEdit::multiline(&mut self.draft.notes)
                                            .desired_width(f32::INFINITY)
                                            .desired_rows(4),
                                    );
                                });

                            if let Some(error) = &self.error {
                                ui.add_space(8.0);
                                ui.colored_label(p.danger, error);
                            }
                        });
                });
        });
    }
}

impl eframe::App for EditorApp {
    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        crate::window::wake_while_minimized(ctx, frame.winit_window());
        if self.started.elapsed().as_millis() < 700 {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if ctx.input(|input| input.viewport().close_requested()) {
            self.allow_close = true;
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.render_header(ui);
        self.render_form(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.draft.password.zeroize();
    }
}

impl Drop for EditorApp {
    fn drop(&mut self) {
        self.draft.password.zeroize();
    }
}

fn section_title(text: &str) -> RichText {
    RichText::new(text).size(13.5).strong()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::LanguagePreference;
    use crate::store::Settings;
    use crate::uitest::{click, frame, is_click_target, text_rect, texts, widget_rects};
    use egui::Rect;

    /// The color squares of the painted frame.
    fn swatches(ctx: &Context) -> Vec<Rect> {
        widget_rects(ctx, |widget| {
            is_click_target(widget) && widget.rect.width() == 26.0 && widget.rect.height() == 26.0
        })
    }

    /// An editor on the saved connection `draft`, the way the manager opens it.
    fn editor(draft: Connection, store_path: PathBuf, data_dir: PathBuf) -> (Context, EditorApp) {
        let settings = Settings {
            language: LanguagePreference::Ru,
            ..Settings::default()
        };
        let ctx = Context::default();
        crate::install_fonts(&ctx);
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        let app = EditorApp::new(&creation, store_path, data_dir, draft, false, settings);
        (ctx, app)
    }

    #[test]
    fn card_color_chosen_in_the_editor_is_saved_with_the_connection() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store_path = dir.path().join("connections.json");
        let data_dir = dir.path().join("data");
        let mut store =
            Store::load_or_default(store_path.clone(), data_dir.clone()).expect("store");
        let saved = Connection {
            name: "Office".to_owned(),
            host: "10.0.0.1".to_owned(),
            ..Connection::default()
        };
        store.upsert_connection(saved.clone(), true);
        store.save().expect("save");
        let (ctx, mut app) = editor(saved.clone(), store_path.clone(), data_dir.clone());
        let size = egui::vec2(580.0, 760.0);

        // "Card color" has the default option, then the squares in a row beside it.
        let painted = texts(&frame(&ctx, &mut app, size, Vec::new()));
        let label = text_rect(&painted, "Цвет карточки").expect("color row");
        let option = text_rect(&painted, "По умолчанию").expect("default option");
        assert!(
            (option.center().y - label.center().y).abs() < 8.0,
            "{label:?} {option:?}"
        );
        let squares = swatches(&ctx);
        assert_eq!(squares.len(), CardColor::ALL.len(), "{squares:?}");
        assert!(squares[0].left() > option.right(), "{option:?} {squares:?}");

        // The fourth color, saved with the connection.
        click(&ctx, &mut app, size, squares[3].center());
        assert_eq!(app.draft.color, Some(CardColor::Purple));
        app.save();
        assert!(app.saved, "{:?}", app.error);
        let reloaded =
            Store::load_or_default(store_path.clone(), data_dir.clone()).expect("reload");
        assert_eq!(
            reloaded.connection(&saved.id).expect("connection").color,
            Some(CardColor::Purple)
        );

        // Opened again on the saved connection: "Default" returns it to the shared color.
        let (ctx, mut app) = editor(
            reloaded.connection(&saved.id).expect("connection").clone(),
            store_path.clone(),
            data_dir.clone(),
        );
        let painted = texts(&frame(&ctx, &mut app, size, Vec::new()));
        let option = text_rect(&painted, "По умолчанию").expect("default option");
        click(&ctx, &mut app, size, option.center());
        assert_eq!(app.draft.color, None);
        app.save();
        assert!(app.saved, "{:?}", app.error);
        let store = Store::load_or_default(store_path, data_dir).expect("reload");
        assert_eq!(store.connection(&saved.id).expect("connection").color, None);
    }
}
