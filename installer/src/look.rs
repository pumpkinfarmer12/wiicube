//! How the window looks: the system's own font and colours, sized like a small native utility.

use std::sync::Arc;

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Theme};

/// The system's interface font, where it is a file we can read.
fn system_font() -> Option<Vec<u8>> {
    let places: &[&str] = if cfg!(target_os = "macos") {
        &["/System/Library/Fonts/SFNS.ttf"]
    } else if cfg!(windows) {
        &["C:\\Windows\\Fonts\\segoeui.ttf"]
    } else {
        &[
            "/usr/share/fonts/cantarell/Cantarell-VF.otf",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
            "/usr/share/fonts/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        ]
    };
    places.iter().find_map(|p| std::fs::read(p).ok())
}

/// macOS's blue, as its controls use it.
pub fn accent(dark: bool) -> Color32 {
    if dark { Color32::from_rgb(10, 132, 255) } else { Color32::from_rgb(0, 122, 255) }
}

pub fn secondary(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode { Color32::from_rgb(152, 152, 157) } else { Color32::from_rgb(112, 112, 117) }
}

pub fn problem(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode { Color32::from_rgb(255, 105, 97) } else { Color32::from_rgb(215, 0, 21) }
}

pub fn setup(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(bytes) = system_font() {
        fonts.font_data.insert("system".into(), Arc::new(egui::FontData::from_owned(bytes)));
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "system".into());
    }
    ctx.set_fonts(fonts);

    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Heading, FontId::proportional(20.0)),
            (TextStyle::Body, FontId::proportional(13.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Small, FontId::proportional(11.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
        s.spacing.button_padding = egui::vec2(12.0, 3.0);
        s.spacing.interact_size.y = 22.0;
        s.spacing.item_spacing = egui::vec2(8.0, 5.0);
        let round = CornerRadius::same(5);
        for w in [&mut s.visuals.widgets.inactive, &mut s.visuals.widgets.hovered, &mut s.visuals.widgets.active, &mut s.visuals.widgets.open, &mut s.visuals.widgets.noninteractive] {
            w.corner_radius = round;
            w.expansion = 0.0;
        }
    });
    for theme in [Theme::Dark, Theme::Light] {
        let dark = theme == Theme::Dark;
        ctx.style_mut_of(theme, |s| {
            let v = &mut s.visuals;
            let grey = |n: u8| Color32::from_gray(n);
            v.panel_fill = if dark { grey(37) } else { grey(236) };
            v.window_fill = v.panel_fill;
            v.extreme_bg_color = if dark { grey(28) } else { Color32::WHITE };
            v.selection.bg_fill = accent(dark);
            v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
            v.hyperlink_color = accent(dark);
            let text = if dark { grey(228) } else { grey(30) };
            v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, text);
            v.widgets.noninteractive.bg_stroke = Stroke::new(0.5, if dark { grey(62) } else { grey(205) });
            v.widgets.inactive.fg_stroke = Stroke::new(1.0, text);
            v.widgets.hovered.fg_stroke = Stroke::new(1.0, text);
            v.widgets.active.fg_stroke = Stroke::new(1.0, text);
            // Push buttons: a lighter face in the dark, white with a fine edge in the light.
            v.widgets.inactive.weak_bg_fill = if dark { grey(78) } else { Color32::WHITE };
            v.widgets.inactive.bg_fill = v.widgets.inactive.weak_bg_fill;
            v.widgets.inactive.bg_stroke = if dark { Stroke::NONE } else { Stroke::new(0.5, grey(190)) };
            v.widgets.hovered.weak_bg_fill = if dark { grey(88) } else { grey(248) };
            v.widgets.hovered.bg_fill = v.widgets.hovered.weak_bg_fill;
            v.widgets.hovered.bg_stroke = v.widgets.inactive.bg_stroke;
            v.widgets.active.weak_bg_fill = if dark { grey(100) } else { grey(225) };
            v.widgets.active.bg_fill = v.widgets.active.weak_bg_fill;
            v.widgets.active.bg_stroke = v.widgets.inactive.bg_stroke;
            v.widgets.open = v.widgets.active;
            v.popup_shadow = egui::Shadow::NONE;
        });
    }
}
