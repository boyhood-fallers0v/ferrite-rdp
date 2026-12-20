use egui::{
    Color32, CornerRadius, FontFamily, FontId, Shadow, Stroke, StrokeKind, TextStyle, Vec2, Visuals,
};

use crate::store::{Accent, Appearance, CardColor};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    /// How much the dark theme is lifted; zero for the light theme.
    lift: u8,
    pub bg: Color32,
    pub surface: Color32,
    pub surface_alt: Color32,
    pub border: Color32,
    pub text: Color32,
    pub text_weak: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub success: Color32,
    pub danger: Color32,
    pub warning: Color32,
    pub preview_bg: Color32,
    pub text_edit_bg: Color32,
    pub shadow: Shadow,
}

/// Channel units the brightness slider adds to the darkest dark theme at its maximum.
const MAX_DARK_LIFT: u16 = 48;

impl Accent {
    /// The accent for a light (`dark = false`) or dark theme.
    pub fn color(self, dark: bool) -> Color32 {
        match (self, dark) {
            (Self::Blue, false) => Color32::from_rgb(11, 87, 208),
            (Self::Blue, true) => Color32::from_rgb(138, 180, 248),
            (Self::Green, false) => Color32::from_rgb(15, 125, 70),
            (Self::Green, true) => Color32::from_rgb(129, 201, 149),
            (Self::Teal, false) => Color32::from_rgb(0, 118, 124),
            (Self::Teal, true) => Color32::from_rgb(86, 199, 209),
            (Self::Purple, false) => Color32::from_rgb(124, 58, 237),
            (Self::Purple, true) => Color32::from_rgb(187, 154, 243),
            (Self::Orange, false) => Color32::from_rgb(194, 84, 6),
            (Self::Orange, true) => Color32::from_rgb(250, 179, 103),
            (Self::Pink, false) => Color32::from_rgb(199, 55, 118),
            (Self::Pink, true) => Color32::from_rgb(240, 139, 176),
        }
    }
}

pub fn palette(look: Appearance) -> Palette {
    if look.theme.is_dark() {
        dark_palette(look)
    } else {
        light_palette(look)
    }
}

/// The dark theme is stored at its darkest. The brightness slider lifts every neutral
/// by the same amount, so surfaces keep their offsets from the background.
fn dark_palette(look: Appearance) -> Palette {
    let lift = (u16::from(look.dark_brightness.min(100)) * MAX_DARK_LIFT / 100) as u8;
    let neutral = |red, green, blue| lift_color(Color32::from_rgb(red, green, blue), lift);
    let accent = look.accent.color(true);
    Palette {
        dark: true,
        lift,
        bg: neutral(16, 17, 20),
        surface: neutral(24, 26, 31),
        surface_alt: neutral(32, 35, 41),
        border: neutral(44, 48, 54),
        text: Color32::from_rgb(232, 234, 237),
        text_weak: neutral(154, 160, 166),
        accent,
        on_accent: ink_on(accent),
        success: Color32::from_rgb(129, 201, 149),
        danger: Color32::from_rgb(242, 139, 130),
        warning: Color32::from_rgb(253, 214, 99),
        preview_bg: neutral(31, 39, 51),
        text_edit_bg: neutral(20, 22, 26),
        shadow: Shadow {
            offset: [0, 4],
            blur: 16,
            spread: 0,
            color: Color32::from_black_alpha(80),
        },
    }
}

fn light_palette(look: Appearance) -> Palette {
    let accent = look.accent.color(false);
    Palette {
        dark: false,
        lift: 0,
        bg: Color32::from_rgb(246, 247, 249),
        surface: Color32::from_rgb(255, 255, 255),
        surface_alt: Color32::from_rgb(241, 243, 246),
        border: Color32::from_rgb(227, 230, 234),
        text: Color32::from_rgb(32, 33, 36),
        text_weak: Color32::from_rgb(95, 99, 104),
        accent,
        on_accent: ink_on(accent),
        success: Color32::from_rgb(30, 142, 62),
        danger: Color32::from_rgb(217, 48, 37),
        warning: Color32::from_rgb(176, 96, 0),
        preview_bg: Color32::from_rgb(232, 240, 254),
        text_edit_bg: Color32::from_rgb(255, 255, 255),
        shadow: Shadow {
            offset: [0, 2],
            blur: 8,
            spread: 0,
            color: Color32::from_black_alpha(18),
        },
    }
}

fn lift_color(color: Color32, lift: u8) -> Color32 {
    Color32::from_rgb(
        color.r().saturating_add(lift),
        color.g().saturating_add(lift),
        color.b().saturating_add(lift),
    )
}

/// WCAG relative luminance, 0 (black) to 1 (white).
fn luminance(color: Color32) -> f32 {
    let linear = |channel: u8| {
        let channel = f32::from(channel) / 255.0;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
}

/// WCAG contrast ratio: 1 for identical colors, 21 for black on white.
fn contrast(first: Color32, second: Color32) -> f32 {
    let (light, dark) = (
        luminance(first).max(luminance(second)),
        luminance(first).min(luminance(second)),
    );
    (light + 0.05) / (dark + 0.05)
}

/// White or ink, whichever is easier to read on this accent.
fn ink_on(accent: Color32) -> Color32 {
    let white = Color32::WHITE;
    let ink = Color32::from_rgb(16, 17, 20);
    if contrast(white, accent) >= contrast(ink, accent) {
        white
    } else {
        ink
    }
}

pub fn apply(ctx: &egui::Context, look: Appearance) {
    let p = palette(look);
    let dark = look.theme.is_dark();
    let mut visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    visuals.dark_mode = dark;
    visuals.override_text_color = Some(p.text);
    visuals.weak_text_color = Some(p.text_weak);
    visuals.panel_fill = p.bg;
    visuals.window_fill = p.surface;
    visuals.window_stroke = Stroke::new(1.0, p.border);
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.menu_corner_radius = CornerRadius::same(10);
    visuals.window_shadow = p.shadow;
    visuals.popup_shadow = p.shadow;
    visuals.faint_bg_color = p.surface_alt;
    visuals.extreme_bg_color = p.surface;
    visuals.text_edit_bg_color = Some(p.text_edit_bg);
    visuals.hyperlink_color = p.accent;
    visuals.warn_fg_color = p.warning;
    visuals.error_fg_color = p.danger;
    visuals.selection.bg_fill =
        Color32::from_rgba_unmultiplied(p.accent.r(), p.accent.g(), p.accent.b(), 64);
    visuals.selection.stroke = Stroke::new(1.0, p.accent);
    visuals.widgets.noninteractive.bg_fill = p.surface;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text_weak);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    visuals.widgets.inactive.bg_fill = p.surface;
    visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.hovered.bg_fill = p.surface_alt;
    visuals.widgets.hovered.weak_bg_fill = p.surface_alt;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.border);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.active.bg_fill = p.surface_alt;
    visuals.widgets.active.weak_bg_fill = p.surface_alt;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, p.text);
    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(8);
    }
    visuals.button_frame = true;
    let egui_theme = if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    ctx.set_theme(egui_theme);
    ctx.set_visuals_of(egui_theme, visuals);

    let mut style = (*ctx.style_of(egui_theme)).clone();
    style.spacing.item_spacing = Vec2::new(10.0, 10.0);
    style.spacing.button_padding = Vec2::new(14.0, 8.0);
    style.spacing.interact_size.y = 34.0;
    style.spacing.scroll.bar_width = 8.0;
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(14.0, FontFamily::Proportional));
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(14.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(12.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(24.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(13.0, FontFamily::Monospace),
    );
    ctx.set_style_of(egui_theme, style);
}

pub fn accent_button(p: &Palette, text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text.into()).color(p.on_accent).strong())
        .fill(p.accent)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(9))
}

pub fn secondary_button(p: &Palette, text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text.into()).color(p.text))
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(9))
}

/// The strip along the top of the editor and the settings: the title on the left, the
/// `buttons` on the right. Both windows are built on it, so they keep the same look.
pub fn header(ui: &mut egui::Ui, p: &Palette, title: &str, buttons: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(p.surface)
        .inner_margin(egui::Margin::symmetric(16, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(title).size(20.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), buttons);
            });
        });
}

pub fn card_fill(p: &Palette, color: CardColor) -> Color32 {
    let (red, green, blue) = if p.dark {
        match color {
            CardColor::Neutral => (26, 28, 33),
            CardColor::Blue => (27, 40, 58),
            CardColor::Green => (25, 43, 34),
            CardColor::Purple => (39, 30, 53),
            CardColor::Orange => (48, 35, 22),
            CardColor::Pink => (49, 29, 39),
            CardColor::Teal => (22, 43, 43),
        }
    } else {
        match color {
            CardColor::Neutral => (255, 255, 255),
            CardColor::Blue => (232, 240, 254),
            CardColor::Green => (230, 244, 234),
            CardColor::Purple => (243, 232, 253),
            CardColor::Orange => (254, 240, 227),
            CardColor::Pink => (252, 232, 239),
            CardColor::Teal => (224, 242, 241),
        }
    };
    lift_color(Color32::from_rgb(red, green, blue), p.lift)
}

pub fn card_border(p: &Palette, color: CardColor) -> Color32 {
    let (red, green, blue) = if p.dark {
        match color {
            CardColor::Neutral => (44, 48, 54),
            CardColor::Blue => (44, 63, 88),
            CardColor::Green => (42, 67, 53),
            CardColor::Purple => (60, 47, 78),
            CardColor::Orange => (72, 55, 37),
            CardColor::Pink => (72, 47, 62),
            CardColor::Teal => (37, 66, 65),
        }
    } else {
        match color {
            CardColor::Neutral => (227, 230, 234),
            CardColor::Blue => (200, 218, 248),
            CardColor::Green => (198, 226, 205),
            CardColor::Purple => (224, 207, 242),
            CardColor::Orange => (244, 216, 190),
            CardColor::Pink => (241, 204, 217),
            CardColor::Teal => (192, 222, 221),
        }
    };
    lift_color(Color32::from_rgb(red, green, blue), p.lift)
}

pub fn card_frame(p: &Palette, selected: bool, color: CardColor) -> egui::Frame {
    egui::Frame::new()
        .fill(card_fill(p, color))
        .stroke(Stroke::new(
            if selected { 1.5 } else { 1.0 },
            if selected {
                p.accent
            } else {
                card_border(p, color)
            },
        ))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::same(10))
        .shadow(p.shadow)
}

/// A row of color squares to pick from; returns the square that was clicked.
/// `selected` is the square drawn as the chosen one, if there is one.
pub fn swatch_row(
    ui: &mut egui::Ui,
    p: &Palette,
    colors: &[Color32],
    selected: Option<usize>,
    selection_color: Color32,
) -> Option<usize> {
    let mut clicked = None;
    ui.horizontal(|ui| {
        for (index, color) in colors.iter().enumerate() {
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::click());
            ui.painter()
                .rect_filled(rect, CornerRadius::same(8), *color);
            let selected = Some(index) == selected;
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(8),
                Stroke::new(
                    if selected { 2.0 } else { 1.0 },
                    if selected { selection_color } else { p.border },
                ),
                StrokeKind::Inside,
            );
            if response.clicked() {
                clicked = Some(index);
            }
        }
    });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Settings;

    const fn look(theme: crate::store::Theme, dark_brightness: u8, accent: Accent) -> Appearance {
        Appearance {
            theme,
            dark_brightness,
            accent,
        }
    }

    /// Every surface a label can sit on.
    fn surfaces(p: &Palette) -> Vec<Color32> {
        let mut colors = vec![p.bg, p.surface, p.surface_alt, p.text_edit_bg];
        colors.extend(CardColor::ALL.map(|color| card_fill(p, color)));
        colors
    }

    #[test]
    fn default_dark_theme_is_lighter_than_before() {
        use crate::store::Theme;
        let before = Color32::from_rgb(16, 17, 20);
        assert_eq!(palette(look(Theme::Dark, 0, Accent::Blue)).bg, before);
        let default = palette(Settings::default().appearance()).bg;
        assert!(
            default.r() >= 40 && default.g() >= 40 && default.b() >= 40,
            "{default:?}"
        );
    }

    #[test]
    fn brightness_lifts_dark_theme_and_leaves_light_theme_alone() {
        use crate::store::Theme;
        let darkest = palette(look(Theme::Dark, 0, Accent::Blue));
        let mut previous = darkest;
        for brightness in 1..=100 {
            let next = palette(look(Theme::Dark, brightness, Accent::Blue));
            assert!(next.bg.r() >= previous.bg.r());
            assert!(next.surface_alt.r() >= previous.surface_alt.r());
            assert!(next.text_weak.r() >= previous.text_weak.r());
            assert!(
                card_fill(&next, CardColor::Purple).r()
                    >= card_fill(&previous, CardColor::Purple).r()
            );
            previous = next;
        }
        assert!(previous.bg.r() > darkest.bg.r() + 40);

        let light = palette(look(Theme::Light, 0, Accent::Blue));
        assert_eq!(palette(look(Theme::Light, 100, Accent::Blue)), light);
        // A value above the slider range in a hand-edited file stays inside the palette.
        assert_eq!(
            palette(look(Theme::Dark, 200, Accent::Blue)),
            palette(look(Theme::Dark, 100, Accent::Blue))
        );
    }

    #[test]
    fn text_stays_readable_at_every_brightness() {
        use crate::store::Theme;
        for brightness in 0..=100 {
            for accent in Accent::ALL {
                let p = palette(look(Theme::Dark, brightness, accent));
                assert!(contrast(p.text, p.bg) >= 7.0);
                for surface in surfaces(&p) {
                    assert!(
                        contrast(p.text_weak, surface) >= 4.5,
                        "brightness {brightness}, surface {surface:?}"
                    );
                }
                assert!(contrast(p.accent, p.bg) >= 3.0);
                assert!(contrast(p.accent, p.preview_bg) >= 3.0);
            }
        }
    }

    #[test]
    fn accent_buttons_stay_readable_for_every_accent() {
        use crate::store::Theme;
        for theme in [Theme::Light, Theme::Dark] {
            for accent in Accent::ALL {
                let p = palette(look(theme, 55, accent));
                assert_eq!(p.accent, accent.color(theme.is_dark()));
                assert!(
                    contrast(p.on_accent, p.accent) >= 4.5,
                    "{accent:?} {theme:?}"
                );
            }
        }
    }
}
