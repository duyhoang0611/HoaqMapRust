use egui::{Color32, Context, Pos2, Rect, Rounding, Stroke, Visuals};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeId {
    MsiDark,
    DeepSea,
    LiquidGlass,
    CatppuccinMocha,
    TokyoNight,
    Dracula,
    Ember,
    Everforest,
    Gruvbox,
    Nord,
    RosePine,
    Sakura,
    Spotify,
    TrueBlack,
}

impl ThemeId {
    pub const ALL: &'static [ThemeId] = &[
        ThemeId::MsiDark,
        ThemeId::DeepSea,
        ThemeId::LiquidGlass,
        ThemeId::CatppuccinMocha,
        ThemeId::TokyoNight,
        ThemeId::Dracula,
        ThemeId::Ember,
        ThemeId::Everforest,
        ThemeId::Gruvbox,
        ThemeId::Nord,
        ThemeId::RosePine,
        ThemeId::Sakura,
        ThemeId::Spotify,
        ThemeId::TrueBlack,
    ];

    #[allow(dead_code)]
    pub fn slug(self) -> &'static str {
        match self {
            ThemeId::MsiDark => "msi-dark",
            ThemeId::DeepSea => "deep-sea",
            ThemeId::LiquidGlass => "liquid-glass",
            ThemeId::CatppuccinMocha => "catppuccin-mocha",
            ThemeId::TokyoNight => "tokyo-night",
            ThemeId::Dracula => "dracula",
            ThemeId::Ember => "ember",
            ThemeId::Everforest => "everforest",
            ThemeId::Gruvbox => "gruvbox",
            ThemeId::Nord => "nord",
            ThemeId::RosePine => "rose-pine",
            ThemeId::Sakura => "sakura",
            ThemeId::Spotify => "spotify",
            ThemeId::TrueBlack => "true-black",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ThemeId::MsiDark => "MSI Dark Red",
            ThemeId::DeepSea => "Deep Sea",
            ThemeId::LiquidGlass => "Liquid Glass",
            ThemeId::CatppuccinMocha => "Catppuccin Mocha",
            ThemeId::TokyoNight => "Tokyo Night",
            ThemeId::Dracula => "Dracula",
            ThemeId::Ember => "Ember",
            ThemeId::Everforest => "Everforest",
            ThemeId::Gruvbox => "Gruvbox",
            ThemeId::Nord => "Nord",
            ThemeId::RosePine => "Rosé Pine",
            ThemeId::Sakura => "Sakura",
            ThemeId::Spotify => "Spotify",
            ThemeId::TrueBlack => "True Black",
        }
    }

    pub fn from_slug(slug: &str) -> Self {
        match slug.trim().to_ascii_lowercase().as_str() {
            "deep-sea" => ThemeId::DeepSea,
            "liquid-glass" => ThemeId::LiquidGlass,
            "catppuccin-mocha" => ThemeId::CatppuccinMocha,
            "tokyo-night" => ThemeId::TokyoNight,
            "dracula" => ThemeId::Dracula,
            "ember" => ThemeId::Ember,
            "everforest" => ThemeId::Everforest,
            "gruvbox" => ThemeId::Gruvbox,
            "nord" => ThemeId::Nord,
            "rose-pine" => ThemeId::RosePine,
            "sakura" => ThemeId::Sakura,
            "spotify" => ThemeId::Spotify,
            "true-black" => ThemeId::TrueBlack,
            _ => ThemeId::MsiDark,
        }
    }

    #[allow(dead_code)]
    pub fn from_rustify_interface(path: Option<&Path>) -> Self {
        let Some(p) = path else {
            return ThemeId::MsiDark;
        };
        let Ok(txt) = fs::read_to_string(p) else {
            return ThemeId::MsiDark;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) else {
            return ThemeId::MsiDark;
        };
        v.get("theme")
            .and_then(|t| t.as_str())
            .map(ThemeId::from_slug)
            .unwrap_or(ThemeId::MsiDark)
    }
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct RustifyTheme {
    pub id: ThemeId,
    pub bg_top: Color32,
    pub bg_bottom: Color32,
    pub bg_glow: Color32,
    pub accent: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub ink: Color32,
    pub surface_bg: Color32,
    pub surface_hover: Color32,
    pub surface_border: Color32,
    pub play_bg: Color32,
    pub play_color: Color32,
    pub panel_radius: f32,
    pub button_radius: f32,
    pub gap: f32,
}

impl RustifyTheme {
    pub fn from_id(id: ThemeId) -> Self {
        match id {
            ThemeId::MsiDark => Self {
                id,
                bg_top: Color32::from_rgb(0x1f, 0x22, 0x2c),
                bg_bottom: Color32::from_rgb(0x1d, 0x20, 0x29),
                bg_glow: Color32::TRANSPARENT,
                accent: Color32::from_rgb(0xe6, 0x24, 0x3e),
                text: Color32::from_rgb(0xf2, 0xf4, 0xf8),
                muted: Color32::from_rgb(0x9a, 0xa0, 0xb0),
                faint: Color32::from_rgb(0x6f, 0x76, 0x87),
                ink: Color32::WHITE,
                surface_bg: Color32::from_rgb(0x13, 0x16, 0x1e),
                surface_hover: Color32::from_rgb(0x28, 0x2c, 0x38),
                surface_border: Color32::from_rgb(0x2f, 0x34, 0x42),
                play_bg: Color32::from_rgb(0xe6, 0x24, 0x3e),
                play_color: Color32::WHITE,
                panel_radius: 6.0,
                button_radius: 4.0,
                gap: 0.0,
            },
            ThemeId::DeepSea => Self {
                id,
                bg_top: Color32::from_rgb(0x06, 0x2a, 0x3c),
                bg_bottom: Color32::from_rgb(0x03, 0x0f, 0x1a),
                bg_glow: Color32::from_rgba_unmultiplied(60, 220, 210, 52),
                accent: Color32::from_rgb(0x4f, 0xe0, 0xd0),
                text: Color32::from_rgb(0xe6, 0xfb, 0xff),
                muted: Color32::from_rgb(0x9c, 0xc3, 0xcd),
                faint: Color32::from_rgb(0x6d, 0x94, 0x9f),
                ink: Color32::from_rgb(0x04, 0x20, 0x2c),
                surface_bg: Color32::from_rgba_unmultiplied(120, 215, 230, 26),
                surface_hover: Color32::from_rgba_unmultiplied(120, 215, 230, 44),
                surface_border: Color32::from_rgba_unmultiplied(170, 235, 245, 34),
                play_bg: Color32::from_rgb(0x4f, 0xe0, 0xd0),
                play_color: Color32::from_rgb(0x04, 0x20, 0x2c),
                panel_radius: 20.0,
                button_radius: 24.0,
                gap: 12.0,
            },
            ThemeId::LiquidGlass => Self {
                id,
                bg_top: Color32::from_rgb(0x14, 0x22, 0x34),
                bg_bottom: Color32::from_rgb(0x0a, 0x10, 0x1b),
                bg_glow: Color32::from_rgba_unmultiplied(120, 185, 255, 58),
                accent: Color32::from_rgb(0x7c, 0xc4, 0xff),
                text: Color32::from_rgb(0xf2, 0xf7, 0xff),
                muted: Color32::from_rgb(0xb2, 0xc4, 0xdc),
                faint: Color32::from_rgb(0x7a, 0x8e, 0xa8),
                ink: Color32::from_rgb(0x0b, 0x14, 0x22),
                surface_bg: Color32::from_rgba_unmultiplied(210, 230, 255, 32),
                surface_hover: Color32::from_rgba_unmultiplied(210, 230, 255, 52),
                surface_border: Color32::from_rgba_unmultiplied(230, 242, 255, 50),
                play_bg: Color32::from_rgb(0x7c, 0xc4, 0xff),
                play_color: Color32::from_rgb(0x0b, 0x14, 0x22),
                panel_radius: 20.0,
                button_radius: 24.0,
                gap: 12.0,
            },
            ThemeId::CatppuccinMocha => Self {
                id,
                bg_top: Color32::from_rgb(0x18, 0x18, 0x25),
                bg_bottom: Color32::from_rgb(0x11, 0x11, 0x1b),
                bg_glow: Color32::from_rgba_unmultiplied(203, 166, 247, 50),
                accent: Color32::from_rgb(0xcb, 0xa6, 0xf7),
                text: Color32::from_rgb(0xcd, 0xd6, 0xf4),
                muted: Color32::from_rgb(0xa6, 0xad, 0xc8),
                faint: Color32::from_rgb(0x7f, 0x84, 0x9c),
                ink: Color32::from_rgb(0x11, 0x11, 0x1b),
                surface_bg: Color32::from_rgba_unmultiplied(69, 71, 90, 128),
                surface_hover: Color32::from_rgba_unmultiplied(88, 91, 112, 160),
                surface_border: Color32::from_rgba_unmultiplied(205, 214, 244, 22),
                play_bg: Color32::from_rgb(0xcb, 0xa6, 0xf7),
                play_color: Color32::from_rgb(0x11, 0x11, 0x1b),
                panel_radius: 18.0,
                button_radius: 22.0,
                gap: 10.0,
            },
            ThemeId::TokyoNight => Self {
                id,
                bg_top: Color32::from_rgb(0x1a, 0x1b, 0x26),
                bg_bottom: Color32::from_rgb(0x13, 0x14, 0x1c),
                bg_glow: Color32::from_rgba_unmultiplied(122, 162, 247, 52),
                accent: Color32::from_rgb(0x7a, 0xa2, 0xf7),
                text: Color32::from_rgb(0xc0, 0xca, 0xf5),
                muted: Color32::from_rgb(0x9a, 0xa5, 0xce),
                faint: Color32::from_rgb(0x73, 0x7a, 0xa2),
                ink: Color32::from_rgb(0x13, 0x14, 0x1c),
                surface_bg: Color32::from_rgba_unmultiplied(59, 66, 97, 128),
                surface_hover: Color32::from_rgba_unmultiplied(78, 86, 122, 155),
                surface_border: Color32::from_rgba_unmultiplied(192, 202, 245, 24),
                play_bg: Color32::from_rgb(0xbb, 0x9a, 0xf7),
                play_color: Color32::from_rgb(0x13, 0x14, 0x1c),
                panel_radius: 18.0,
                button_radius: 22.0,
                gap: 10.0,
            },
            ThemeId::Dracula => Self {
                id,
                bg_top: Color32::from_rgb(0x28, 0x2a, 0x36),
                bg_bottom: Color32::from_rgb(0x1b, 0x1c, 0x25),
                bg_glow: Color32::from_rgba_unmultiplied(189, 147, 249, 52),
                accent: Color32::from_rgb(0xbd, 0x93, 0xf9),
                text: Color32::from_rgb(0xf8, 0xf8, 0xf2),
                muted: Color32::from_rgb(0xb4, 0xb9, 0xd2),
                faint: Color32::from_rgb(0x80, 0x88, 0xb0),
                ink: Color32::from_rgb(0x1b, 0x1c, 0x25),
                surface_bg: Color32::from_rgba_unmultiplied(68, 71, 90, 150),
                surface_hover: Color32::from_rgba_unmultiplied(90, 94, 118, 175),
                surface_border: Color32::from_rgba_unmultiplied(248, 248, 242, 24),
                play_bg: Color32::from_rgb(0x50, 0xfa, 0x7b),
                play_color: Color32::from_rgb(0x1b, 0x1c, 0x25),
                panel_radius: 16.0,
                button_radius: 22.0,
                gap: 10.0,
            },
            ThemeId::Ember => Self {
                id,
                bg_top: Color32::from_rgb(0x2b, 0x15, 0x12),
                bg_bottom: Color32::from_rgb(0x12, 0x08, 0x08),
                bg_glow: Color32::from_rgba_unmultiplied(255, 110, 60, 74),
                accent: Color32::from_rgb(0xff, 0x9b, 0x6a),
                text: Color32::from_rgb(0xff, 0xf1, 0xea),
                muted: Color32::from_rgb(0xd1, 0xae, 0xa1),
                faint: Color32::from_rgb(0x9c, 0x7b, 0x70),
                ink: Color32::from_rgb(0x1d, 0x0d, 0x0a),
                surface_bg: Color32::from_rgba_unmultiplied(255, 170, 130, 26),
                surface_hover: Color32::from_rgba_unmultiplied(255, 170, 130, 44),
                surface_border: Color32::from_rgba_unmultiplied(255, 200, 175, 32),
                play_bg: Color32::from_rgb(0xff, 0xb4, 0x8f),
                play_color: Color32::from_rgb(0x1d, 0x0d, 0x0a),
                panel_radius: 20.0,
                button_radius: 24.0,
                gap: 12.0,
            },
            ThemeId::Everforest => Self {
                id,
                bg_top: Color32::from_rgb(0x2d, 0x35, 0x3b),
                bg_bottom: Color32::from_rgb(0x23, 0x2a, 0x2e),
                bg_glow: Color32::from_rgba_unmultiplied(167, 192, 128, 36),
                accent: Color32::from_rgb(0xa7, 0xc0, 0x80),
                text: Color32::from_rgb(0xd3, 0xc6, 0xaa),
                muted: Color32::from_rgb(0xa9, 0xb1, 0xa4),
                faint: Color32::from_rgb(0x85, 0x92, 0x89),
                ink: Color32::from_rgb(0x23, 0x2a, 0x2e),
                surface_bg: Color32::from_rgba_unmultiplied(79, 88, 94, 128),
                surface_hover: Color32::from_rgba_unmultiplied(98, 108, 114, 155),
                surface_border: Color32::from_rgba_unmultiplied(211, 198, 170, 22),
                play_bg: Color32::from_rgb(0xa7, 0xc0, 0x80),
                play_color: Color32::from_rgb(0x23, 0x2a, 0x2e),
                panel_radius: 16.0,
                button_radius: 22.0,
                gap: 10.0,
            },
            ThemeId::Gruvbox => Self {
                id,
                bg_top: Color32::from_rgb(0x28, 0x28, 0x28),
                bg_bottom: Color32::from_rgb(0x1d, 0x20, 0x21),
                bg_glow: Color32::from_rgba_unmultiplied(254, 128, 25, 42),
                accent: Color32::from_rgb(0xfa, 0xbd, 0x2f),
                text: Color32::from_rgb(0xeb, 0xdb, 0xb2),
                muted: Color32::from_rgb(0xbd, 0xae, 0x93),
                faint: Color32::from_rgb(0x92, 0x83, 0x74),
                ink: Color32::from_rgb(0x1d, 0x20, 0x21),
                surface_bg: Color32::from_rgba_unmultiplied(80, 73, 69, 128),
                surface_hover: Color32::from_rgba_unmultiplied(102, 92, 84, 155),
                surface_border: Color32::from_rgba_unmultiplied(235, 219, 178, 22),
                play_bg: Color32::from_rgb(0xfe, 0x80, 0x19),
                play_color: Color32::from_rgb(0x1d, 0x20, 0x21),
                panel_radius: 14.0,
                button_radius: 20.0,
                gap: 10.0,
            },
            ThemeId::Nord => Self {
                id,
                bg_top: Color32::from_rgb(0x2e, 0x34, 0x40),
                bg_bottom: Color32::from_rgb(0x24, 0x29, 0x33),
                bg_glow: Color32::from_rgba_unmultiplied(136, 192, 208, 42),
                accent: Color32::from_rgb(0x88, 0xc0, 0xd0),
                text: Color32::from_rgb(0xec, 0xef, 0xf4),
                muted: Color32::from_rgb(0xb8, 0xc2, 0xd3),
                faint: Color32::from_rgb(0x8b, 0x97, 0xab),
                ink: Color32::from_rgb(0x2e, 0x34, 0x40),
                surface_bg: Color32::from_rgba_unmultiplied(76, 86, 106, 118),
                surface_hover: Color32::from_rgba_unmultiplied(94, 106, 130, 145),
                surface_border: Color32::from_rgba_unmultiplied(216, 222, 233, 24),
                play_bg: Color32::from_rgb(0x88, 0xc0, 0xd0),
                play_color: Color32::from_rgb(0x2e, 0x34, 0x40),
                panel_radius: 18.0,
                button_radius: 22.0,
                gap: 10.0,
            },
            ThemeId::RosePine => Self {
                id,
                bg_top: Color32::from_rgb(0x1f, 0x1d, 0x2e),
                bg_bottom: Color32::from_rgb(0x19, 0x17, 0x24),
                bg_glow: Color32::from_rgba_unmultiplied(235, 111, 146, 42),
                accent: Color32::from_rgb(0xeb, 0xbc, 0xba),
                text: Color32::from_rgb(0xe0, 0xde, 0xf4),
                muted: Color32::from_rgb(0xa5, 0xa1, 0xbf),
                faint: Color32::from_rgb(0x7c, 0x78, 0x94),
                ink: Color32::from_rgb(0x19, 0x17, 0x24),
                surface_bg: Color32::from_rgba_unmultiplied(64, 61, 82, 140),
                surface_hover: Color32::from_rgba_unmultiplied(84, 80, 106, 165),
                surface_border: Color32::from_rgba_unmultiplied(224, 222, 244, 22),
                play_bg: Color32::from_rgb(0xeb, 0x6f, 0x92),
                play_color: Color32::from_rgb(0x19, 0x17, 0x24),
                panel_radius: 18.0,
                button_radius: 22.0,
                gap: 10.0,
            },
            ThemeId::Sakura => Self {
                id,
                bg_top: Color32::from_rgb(0x3a, 0x1d, 0x33),
                bg_bottom: Color32::from_rgb(0x18, 0x0c, 0x18),
                bg_glow: Color32::from_rgba_unmultiplied(255, 150, 195, 64),
                accent: Color32::from_rgb(0xff, 0xa6, 0xc9),
                text: Color32::from_rgb(0xff, 0xf0, 0xf6),
                muted: Color32::from_rgb(0xd6, 0xae, 0xc2),
                faint: Color32::from_rgb(0xa0, 0x7c, 0x90),
                ink: Color32::from_rgb(0x2a, 0x10, 0x24),
                surface_bg: Color32::from_rgba_unmultiplied(255, 180, 210, 28),
                surface_hover: Color32::from_rgba_unmultiplied(255, 180, 210, 48),
                surface_border: Color32::from_rgba_unmultiplied(255, 210, 228, 34),
                play_bg: Color32::from_rgb(0xff, 0xc4, 0xda),
                play_color: Color32::from_rgb(0x2a, 0x10, 0x24),
                panel_radius: 20.0,
                button_radius: 24.0,
                gap: 12.0,
            },
            ThemeId::Spotify => Self {
                id,
                bg_top: Color32::from_rgb(0x12, 0x12, 0x12),
                bg_bottom: Color32::from_rgb(0x00, 0x00, 0x00),
                bg_glow: Color32::from_rgba_unmultiplied(29, 185, 84, 30),
                accent: Color32::from_rgb(0x1d, 0xb9, 0x54),
                text: Color32::from_rgb(0xff, 0xff, 0xff),
                muted: Color32::from_rgb(0xb3, 0xb3, 0xb3),
                faint: Color32::from_rgb(0x72, 0x72, 0x72),
                ink: Color32::from_rgb(0x00, 0x00, 0x00),
                surface_bg: Color32::from_rgb(0x1a, 0x1a, 0x1a),
                surface_hover: Color32::from_rgb(0x28, 0x28, 0x28),
                surface_border: Color32::from_rgba_unmultiplied(255, 255, 255, 20),
                play_bg: Color32::from_rgb(0x1d, 0xb9, 0x54),
                play_color: Color32::from_rgb(0x00, 0x00, 0x00),
                panel_radius: 8.0,
                button_radius: 24.0,
                gap: 8.0,
            },
            ThemeId::TrueBlack => Self {
                id,
                bg_top: Color32::BLACK,
                bg_bottom: Color32::BLACK,
                bg_glow: Color32::TRANSPARENT,
                accent: Color32::WHITE,
                text: Color32::from_rgb(0xf4, 0xf4, 0xf4),
                muted: Color32::from_rgb(0xa6, 0xa6, 0xa6),
                faint: Color32::from_rgb(0x7d, 0x7d, 0x7d),
                ink: Color32::BLACK,
                surface_bg: Color32::from_rgba_unmultiplied(255, 255, 255, 18),
                surface_hover: Color32::from_rgba_unmultiplied(255, 255, 255, 34),
                surface_border: Color32::from_rgba_unmultiplied(255, 255, 255, 28),
                play_bg: Color32::WHITE,
                play_color: Color32::BLACK,
                panel_radius: 16.0,
                button_radius: 22.0,
                gap: 10.0,
            },
        }
    }

    pub fn apply_to_egui(&self, ctx: &Context) {
        let mut visuals = Visuals::dark();
        visuals.override_text_color = Some(self.text);
        visuals.panel_fill = Color32::TRANSPARENT;
        visuals.window_fill = Color32::from_rgba_unmultiplied(
            self.bg_top.r(),
            self.bg_top.g(),
            self.bg_top.b(),
            236,
        );
        visuals.window_rounding = Rounding::same(self.panel_radius);
        visuals.window_stroke = Stroke::new(1.0_f32, self.surface_border);
        visuals.extreme_bg_color = Color32::from_rgba_unmultiplied(0, 0, 0, 90);
        visuals.faint_bg_color = self.surface_bg;

        let btn_round = Rounding::same(self.button_radius);
        visuals.widgets.noninteractive.bg_fill = self.surface_bg;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, self.surface_border);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, self.text);
        visuals.widgets.noninteractive.rounding = Rounding::same(self.panel_radius);

        visuals.widgets.inactive.bg_fill = self.surface_bg;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, self.surface_border);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, self.text);
        visuals.widgets.inactive.rounding = btn_round;

        visuals.widgets.hovered.bg_fill = self.surface_hover;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, self.accent);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, self.text);
        visuals.widgets.hovered.rounding = btn_round;

        visuals.widgets.active.bg_fill = self.accent;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, self.accent);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, self.ink);
        visuals.widgets.active.rounding = btn_round;

        visuals.selection.bg_fill = self.accent;
        visuals.selection.stroke = Stroke::new(1.0_f32, self.ink);

        ctx.set_visuals(visuals);
    }

    #[allow(dead_code)]
    pub fn card_frame(&self) -> egui::Frame {
        egui::Frame::none()
            .fill(self.surface_bg)
            .stroke(Stroke::new(1.0_f32, self.surface_border))
            .rounding(Rounding::same(self.panel_radius))
            .inner_margin(egui::Margin::same(14.0))
    }

    pub fn paint_backdrop(&self, painter: &egui::Painter, rect: Rect) {
        let mut mesh = egui::Mesh::default();
        let tl = rect.left_top();
        let tr = rect.right_top();
        let br = rect.right_bottom();
        let bl = rect.left_bottom();

        mesh.vertices.push(egui::epaint::Vertex {
            pos: tl,
            uv: Pos2::ZERO,
            color: self.bg_top,
        });
        mesh.vertices.push(egui::epaint::Vertex {
            pos: tr,
            uv: Pos2::ZERO,
            color: self.bg_top,
        });
        mesh.vertices.push(egui::epaint::Vertex {
            pos: br,
            uv: Pos2::ZERO,
            color: self.bg_bottom,
        });
        mesh.vertices.push(egui::epaint::Vertex {
            pos: bl,
            uv: Pos2::ZERO,
            color: self.bg_bottom,
        });
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(egui::Shape::mesh(mesh));

        // Soft top-right radial glow matching Rustify Liquid Glass aesthetic
        if self.bg_glow.a() > 0 {
            let center = Pos2::new(rect.right() - rect.width() * 0.14, rect.top() + rect.height() * 0.08);
            let max_r = rect.width().max(rect.height()) * 0.45;
            for i in (1..=6).rev() {
                let t = i as f32 / 6.0;
                let a = ((self.bg_glow.a() as f32) * (1.0 - t) * 0.35) as u8;
                if a > 0 {
                    painter.circle_filled(
                        center,
                        max_r * t,
                        Color32::from_rgba_unmultiplied(
                            self.bg_glow.r(),
                            self.bg_glow.g(),
                            self.bg_glow.b(),
                            a,
                        ),
                    );
                }
            }
        }
    }
}

pub fn msi_toggle(ui: &mut egui::Ui, on: &mut bool, accent: Color32) -> egui::Response {
    let desired = egui::vec2(38.0, 20.0);
    let (rect, mut resp) = ui.allocate_exact_size(desired, egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let bg = if *on {
            accent
        } else {
            Color32::from_rgb(0x1d, 0x20, 0x29)
        };
        let border = if *on {
            accent
        } else {
            Color32::from_rgb(0x88, 0x8f, 0xa0)
        };
        p.rect_filled(rect, Rounding::same(10.0), bg);
        p.rect_stroke(rect, Rounding::same(10.0), Stroke::new(1.2_f32, border));
        let knob_x = if *on {
            rect.right() - 10.0
        } else {
            rect.left() + 10.0
        };
        p.circle_filled(Pos2::new(knob_x, rect.center().y), 6.5, Color32::WHITE);
    }
    resp
}

pub fn configure_vietnamese_fonts(ctx: &Context) {
    use egui::{FontData, FontDefinitions, FontFamily};
    let mut fonts = FontDefinitions::default();

    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
    let fonts_dir = Path::new(&windir).join("Fonts");

    let mut prop_primary = Vec::<String>::new();
    let mut mono_primary = Vec::<String>::new();

    if let Ok(bytes) = fs::read(fonts_dir.join("segoeui.ttf"))
        .or_else(|_| fs::read(fonts_dir.join("arial.ttf")))
    {
        fonts
            .font_data
            .insert("segoe_ui".to_string(), FontData::from_owned(bytes));
        prop_primary.push("segoe_ui".to_string());
    }

    if let Ok(bytes) = fs::read(fonts_dir.join("seguisym.ttf")) {
        fonts
            .font_data
            .insert("segoe_sym".to_string(), FontData::from_owned(bytes));
        prop_primary.push("segoe_sym".to_string());
    }

    if let Ok(bytes) = fs::read(fonts_dir.join("consola.ttf")) {
        fonts
            .font_data
            .insert("consolas".to_string(), FontData::from_owned(bytes));
        mono_primary.push("consolas".to_string());
    }

    if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
        for (i, name) in prop_primary.iter().enumerate() {
            prop.insert(i, name.clone());
        }
    }

    if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
        for (i, name) in mono_primary.iter().enumerate() {
            mono.insert(i, name.clone());
        }
        for name in &prop_primary {
            mono.push(name.clone());
        }
    }

    ctx.set_fonts(fonts);
}

pub fn apply_windows_dark_titlebar() {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let hwnd = GetForegroundWindow();
        if !hwnd.is_null() {
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                20, // DWMWA_USE_IMMERSIVE_DARK_MODE
                &dark as *const i32 as *const _,
                std::mem::size_of::<i32>() as u32,
            );
        }
    }
}
