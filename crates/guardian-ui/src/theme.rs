use eframe::egui::{self, Color32, FontFamily, FontId, Rounding, Stroke, TextStyle};

/// Paleta estritamente de 3 cores: Preto puro, Branco/Cinza neutro e 1 Âmbar cirúrgico.
pub struct Palette;

impl Palette {
    pub const BLACK: Color32 = Color32::from_rgb(0, 0, 0);
    pub const BLACK_1: Color32 = Color32::from_rgb(8, 8, 8);
    pub const BLACK_2: Color32 = Color32::from_rgb(16, 16, 16);
    pub const LINE: Color32 = Color32::from_rgb(30, 30, 30);
    pub const LINE_HI: Color32 = Color32::from_rgb(48, 48, 48);
    pub const WHITE: Color32 = Color32::from_rgb(242, 242, 242);
    pub const GRAY_1: Color32 = Color32::from_rgb(154, 154, 154);
    pub const GRAY_2: Color32 = Color32::from_rgb(88, 88, 88);
    pub const ACCENT: Color32 = Color32::from_rgb(224, 159, 31);
    pub const ACCENT_TINT: Color32 = Color32::from_rgb(20, 16, 6);
}

pub fn apply_pure_black_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Palette::BLACK;
    visuals.window_fill = Palette::BLACK;
    visuals.extreme_bg_color = Palette::BLACK_1;
    visuals.faint_bg_color = Palette::BLACK_1;
    visuals.window_rounding = Rounding::ZERO;
    visuals.menu_rounding = Rounding::ZERO;
    visuals.widgets.noninteractive.bg_fill = Palette::BLACK;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, Palette::LINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, Palette::WHITE);
    visuals.widgets.inactive.bg_fill = Palette::BLACK_1;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Palette::LINE_HI);
    visuals.widgets.inactive.rounding = Rounding::ZERO;
    visuals.widgets.hovered.bg_fill = Palette::BLACK_2;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Palette::GRAY_1);
    visuals.widgets.hovered.rounding = Rounding::ZERO;
    visuals.widgets.active.bg_fill = Palette::BLACK_2;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, Palette::ACCENT);
    visuals.widgets.active.rounding = Rounding::ZERO;
    visuals.selection.bg_fill = Palette::ACCENT_TINT;
    visuals.selection.stroke = Stroke::new(1.0_f32, Palette::ACCENT);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(6.0, 4.0);
    style.text_styles = [
        (TextStyle::Heading, FontId::new(14.0, FontFamily::Monospace)),
        (TextStyle::Body, FontId::new(11.5, FontFamily::Monospace)),
        (TextStyle::Monospace, FontId::new(11.5, FontFamily::Monospace)),
        (TextStyle::Button, FontId::new(11.0, FontFamily::Monospace)),
        (TextStyle::Small, FontId::new(10.0, FontFamily::Monospace)),
    ]
    .into();
    ctx.set_style(style);
}
