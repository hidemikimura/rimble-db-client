//! Look and feel: colors, fonts and the rounded "island" panels.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke, TextStyle, Theme, Visuals,
};

/// Colors for one theme. Read with `palette(ui)`.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    /// Space between islands.
    pub backdrop: Color32,
    /// Island (panel) surface.
    pub island: Color32,
    /// Headers inside islands (grid header, toolbars).
    pub header: Color32,
    /// Controls resting state.
    pub raised: Color32,
    pub hover: Color32,
    pub border: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub accent: Color32,
    pub selection: Color32,
    pub row_hover: Color32,
    pub error: Color32,
    pub success: Color32,
    pub modified: Color32,
    pub inserted: Color32,
    pub deleted: Color32,
    pub icon_table: Color32,
    pub icon_db: Color32,
    pub icon_folder: Color32,
    pub icon_key: Color32,
}

pub const DARK: Palette = Palette {
    backdrop: Color32::from_rgb(0x13, 0x14, 0x16),
    island: Color32::from_rgb(0x1E, 0x1F, 0x22),
    header: Color32::from_rgb(0x25, 0x27, 0x2A),
    raised: Color32::from_rgb(0x2B, 0x2D, 0x30),
    hover: Color32::from_rgb(0x35, 0x37, 0x3B),
    border: Color32::from_rgb(0x39, 0x3B, 0x40),
    text: Color32::from_rgb(0xDF, 0xE1, 0xE5),
    weak: Color32::from_rgb(0x86, 0x8A, 0x91),
    accent: Color32::from_rgb(0x35, 0x74, 0xF0),
    selection: Color32::from_rgb(0x2E, 0x43, 0x6E),
    row_hover: Color32::from_rgb(0x26, 0x28, 0x2C),
    error: Color32::from_rgb(0xF7, 0x54, 0x64),
    success: Color32::from_rgb(0x5F, 0xB8, 0x65),
    modified: Color32::from_rgb(0x3D, 0x3A, 0x22),
    inserted: Color32::from_rgb(0x1F, 0x3A, 0x2A),
    deleted: Color32::from_rgb(0x4A, 0x24, 0x28),
    icon_table: Color32::from_rgb(0x8C, 0xB4, 0xF0),
    icon_db: Color32::from_rgb(0xA8, 0xAD, 0xB5),
    icon_folder: Color32::from_rgb(0x6E, 0x9C, 0xF0),
    icon_key: Color32::from_rgb(0xE8, 0xB6, 0x4C),
};

pub const LIGHT: Palette = Palette {
    backdrop: Color32::from_rgb(0xE4, 0xE6, 0xEA),
    island: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    header: Color32::from_rgb(0xF4, 0xF5, 0xF7),
    raised: Color32::from_rgb(0xEB, 0xEC, 0xF0),
    hover: Color32::from_rgb(0xDF, 0xE1, 0xE5),
    border: Color32::from_rgb(0xD3, 0xD5, 0xDB),
    text: Color32::from_rgb(0x1E, 0x1F, 0x22),
    weak: Color32::from_rgb(0x6C, 0x70, 0x7E),
    accent: Color32::from_rgb(0x35, 0x74, 0xF0),
    selection: Color32::from_rgb(0xD4, 0xE2, 0xFF),
    row_hover: Color32::from_rgb(0xF2, 0xF4, 0xF8),
    error: Color32::from_rgb(0xD0, 0x31, 0x3C),
    success: Color32::from_rgb(0x2E, 0x8B, 0x3E),
    modified: Color32::from_rgb(0xFA, 0xF0, 0xC8),
    inserted: Color32::from_rgb(0xDC, 0xF2, 0xE0),
    deleted: Color32::from_rgb(0xFA, 0xDB, 0xDE),
    icon_table: Color32::from_rgb(0x38, 0x6F, 0xD0),
    icon_db: Color32::from_rgb(0x6C, 0x70, 0x7E),
    icon_folder: Color32::from_rgb(0x38, 0x6F, 0xD0),
    icon_key: Color32::from_rgb(0xC2, 0x86, 0x0E),
};

pub fn palette(ui: &egui::Ui) -> &'static Palette {
    if ui.visuals().dark_mode { &DARK } else { &LIGHT }
}

/// Island corner radius and the gap around islands.
pub const ISLAND_RADIUS: u8 = 10;
pub const ISLAND_GAP: i8 = 5;
/// Height of tree rows, tab chips and toolbar buttons.
pub const ROW_HEIGHT: f32 = 26.0;

/// A rounded panel surface.
pub fn island(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::new()
        .fill(palette(ui).island)
        .corner_radius(CornerRadius::same(ISLAND_RADIUS))
        .inner_margin(Margin::same(8))
        .outer_margin(Margin::same(ISLAND_GAP))
}

pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_visuals_of(Theme::Dark, visuals(&DARK, Visuals::dark()));
    ctx.set_visuals_of(Theme::Light, visuals(&LIGHT, Visuals::light()));
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::proportional(17.0)),
            (TextStyle::Body, FontId::proportional(13.5)),
            (TextStyle::Button, FontId::proportional(13.5)),
            (TextStyle::Small, FontId::proportional(11.5)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(6.0, 4.0);
        style.spacing.button_padding = egui::vec2(8.0, 3.0);
        style.spacing.interact_size.y = 24.0;
        style.spacing.menu_margin = Margin::same(6);
        // No rubber-band bounce past the ends of scroll areas (a desktop tool, not a phone).
        style.spacing.scroll.kinetic.rubber_band = false;
    });
}

fn visuals(p: &Palette, base: Visuals) -> Visuals {
    let mut v = base;
    let radius = CornerRadius::same(6);
    v.panel_fill = p.backdrop;
    v.window_fill = p.island;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(ISLAND_RADIUS);
    v.menu_corner_radius = CornerRadius::same(8);
    v.extreme_bg_color = p.backdrop;
    v.text_edit_bg_color = Some(if v.dark_mode { p.backdrop } else { p.header });
    v.faint_bg_color = p.header;
    v.error_fg_color = p.error;
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = p.selection;
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.indent_has_left_vline = false;
    v.collapsing_header_frame = false;

    v.widgets.noninteractive.bg_fill = p.island;
    v.widgets.noninteractive.weak_bg_fill = p.island;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    for (w, bg) in [
        (&mut v.widgets.inactive, p.raised),
        (&mut v.widgets.hovered, p.hover),
        (&mut v.widgets.active, p.hover),
        (&mut v.widgets.open, p.raised),
    ] {
        w.bg_fill = bg;
        w.weak_bg_fill = bg;
        w.bg_stroke = Stroke::NONE;
        w.fg_stroke = Stroke::new(1.0, p.text);
        w.corner_radius = radius;
        w.expansion = 0.0;
    }
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.noninteractive.corner_radius = radius;

    v.table.header_fill = p.header;
    v.table.header_stroke = Stroke::new(1.0, p.border);
    v.table.row_stroke = Stroke::new(1.0, p.border.gamma_multiply(0.55));
    v.table.column_stroke = Stroke::new(1.0, p.border.gamma_multiply(0.55));
    v.table.hovered_row_fill = Some(p.row_hover);
    v.table.selected_row_fill = Some(p.selection.gamma_multiply(0.45));
    v.table.striped = false;
    v
}

/// System UI fonts, memory-mapped so they cost no private memory.
/// Characters these lack (Japanese, …) come from eframe's system font provider.
fn fonts() -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    let faces = [
        ("sf-pro", "/System/Library/Fonts/SFNS.ttf", FontFamily::Proportional),
        ("sf-mono", "/System/Library/Fonts/SFNSMono.ttf", FontFamily::Monospace),
    ];
    for (name, path, family) in faces {
        let Some(data) = map_font(path) else { continue };
        defs.font_data.insert(name.to_owned(), Arc::new(data));
        defs.families.entry(family).or_default().insert(0, name.to_owned());
    }
    defs
}

fn map_font(path: &str) -> Option<FontData> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: system font files are read-only and not modified while the app runs.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    Some(FontData::from_blob(Arc::new(map), 0))
}
