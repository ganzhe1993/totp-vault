//! Palette and metrics. One phone-shaped layout, light and dark.

use rune::color::hex;
use rune::Color;
use rune_kit::{Kit, PaletteSeed};

#[derive(Clone, Copy)]
pub struct AppTheme {
    pub dark: bool,
    pub bg: Color,
    pub surface: Color,
    pub surface_2: Color,
    pub line: Color,
    pub line_strong: Color,
    pub text: Color,
    pub muted: Color,
    pub faint: Color,
    pub brand: Color,
    pub brand_soft: Color,
    pub on_brand: Color,
    pub ok: Color,
    pub warn: Color,
    pub warn_soft: Color,
    pub danger: Color,
    pub danger_soft: Color,
    pub shadow: Color,
}

fn c(spec: &str) -> Color {
    hex(spec).expect("theme colour literal")
}

pub fn theme(dark: bool) -> AppTheme {
    if dark {
        let brand = c("#4ADE80");
        AppTheme {
            dark,
            bg: c("#0B0F12"),
            surface: c("#151B1F"),
            surface_2: c("#1D252A"),
            line: Color::WHITE.alpha(0.07),
            line_strong: Color::WHITE.alpha(0.14),
            text: c("#F2F6F4"),
            muted: c("#9AA8A1"),
            faint: c("#6C7A74"),
            brand,
            brand_soft: brand.alpha(0.16),
            on_brand: c("#07120C"),
            ok: c("#4ADE80"),
            warn: c("#F5A524"),
            warn_soft: c("#F5A524").alpha(0.16),
            danger: c("#FF6B6B"),
            danger_soft: c("#FF6B6B").alpha(0.13),
            shadow: Color::BLACK.alpha(0.5),
        }
    } else {
        let brand = c("#128A54");
        AppTheme {
            dark,
            bg: c("#F4F7F5"),
            surface: c("#FFFFFF"),
            surface_2: c("#EFF4F1"),
            line: Color::BLACK.alpha(0.07),
            line_strong: Color::BLACK.alpha(0.13),
            text: c("#101914"),
            muted: c("#4F5D56"),
            faint: c("#6A7972"),
            brand,
            brand_soft: brand.alpha(0.10),
            on_brand: Color::WHITE,
            ok: c("#0F7A52"),
            warn: c("#A96400"),
            warn_soft: c("#F5A524").alpha(0.18),
            danger: c("#C23845"),
            danger_soft: c("#C23845").alpha(0.09),
            shadow: Color::BLACK.alpha(0.10),
        }
    }
}

pub fn kit(dark: bool) -> Kit {
    let t = theme(dark);
    let mut kit = Kit::from_palette(PaletteSeed {
        bg: t.bg,
        fg: t.text,
        accent: t.brand,
    });
    kit.dark = dark;
    kit.c.page = t.bg;
    kit.c.bg_base = t.surface;
    kit.c.bg_deep = t.bg;
    kit.c.layer_01 = t.surface;
    kit.c.layer_02 = t.surface_2;
    kit.c.layer_03 = t.line;
    kit.c.text_base = t.text;
    kit.c.text_muted = t.muted;
    kit.c.text_faint = t.faint;
    kit.c.icon_base = t.text;
    kit.c.icon_muted = t.muted;
    kit.c.border_muted = t.line;
    kit.c.border_base = t.line_strong;
    kit.c.bg_accent = t.brand;
    kit.c.text_accent = t.brand;
    kit.c.icon_accent = t.brand;
    kit.c.knob_on = t.on_brand;
    kit.c.border_focus = t.brand;
    kit
}

pub mod metrics {
    /// The spacing grid. Every gap and padding in the UI is `n` steps of it, so this one
    /// value rescales the whole layout; sizes (widths, heights, radii) stay in points.
    pub const UNIT: f32 = 2.0;

    /// `steps` grid steps in points: `n(5)` is 10 pt at the default unit.
    pub const fn n(steps: u16) -> f32 {
        steps as f32 * UNIT
    }

    /// The page inset: every screen keeps its content one uniform step from the window
    /// edge, and the gaps between its sections use the same step.
    pub const PAD: f32 = n(5);

    /// The inner padding of a surface card (the vault list, trash, sync and transfer
    /// cards). It sits one grid step looser than the page inset.
    pub const CARD_PAD: f32 = n(6);
    /// A text field's height, so a row that wraps one can size its spacing around it.
    pub const FIELD_H: f32 = 44.0;
    pub const CARD_RADIUS: f32 = 18.0;
}
