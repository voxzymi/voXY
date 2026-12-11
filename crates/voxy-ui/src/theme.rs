//! voXY's original look: a violet accent over a dark, light or high-contrast
//! base, chosen by the appearance preference.

use std::sync::atomic::{AtomicU32, Ordering};

use egui::{Color32, Context, Visuals};

use crate::prefs::Theme;

/// voXY violet: the default accent, used until a preference is applied and
/// whenever a stored accent cannot be parsed.
pub const BRAND_ACCENT: Color32 = Color32::from_rgb(124, 92, 255);

/// The accent bespoke-painted widgets use, as `0x00RRGGBB`. Set by [`apply`]
/// (every frame, from the appearance preferences) and read through [`accent`].
static ACCENT_RGB: AtomicU32 = AtomicU32::new(pack(BRAND_ACCENT));

const fn pack(c: Color32) -> u32 {
    ((c.r() as u32) << 16) | ((c.g() as u32) << 8) | c.b() as u32
}

/// The current accent colour. Every module paints its accents through this, so
/// the accent chosen in Settings recolours the whole interface live.
pub fn accent() -> Color32 {
    let v = ACCENT_RGB.load(Ordering::Relaxed);
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Makes `color` the current accent (opaque; alpha is ignored).
fn set_accent(color: Color32) {
    ACCENT_RGB.store(pack(color), Ordering::Relaxed);
}

/// Parses a `#RRGGBB` accent preference into a colour, falling back to the
/// voXY violet [`BRAND_ACCENT`] on anything unexpected.
pub fn accent_color(hex: &str) -> Color32 {
    if hex.len() == 7
        && hex.starts_with('#')
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&hex[1..3], 16),
            u8::from_str_radix(&hex[3..5], 16),
            u8::from_str_radix(&hex[5..7], 16),
        )
    {
        return Color32::from_rgb(r, g, b);
    }
    BRAND_ACCENT
}

/// Applies `accent` to a base `Visuals` (selection, links, hover).
fn accented(mut visuals: Visuals, accent: Color32) -> Visuals {
    visuals.selection.bg_fill = accent.linear_multiply(0.6);
    visuals.selection.stroke.color = accent;
    visuals.hyperlink_color = accent;
    visuals.widgets.hovered.bg_stroke.color = accent.linear_multiply(0.8);
    visuals
}

/// Sets the interface visuals for `theme`, tinting selection, links and hover
/// with `accent`. Called every frame from the appearance preferences, so a
/// theme or accent change takes effect without a restart. It also sets the
/// accent returned by [`accent`] for the bespoke-painted widgets.
pub fn apply(ctx: &Context, theme: Theme, accent: Color32) {
    set_accent(accent);
    let visuals = match theme {
        Theme::Dark => accented(Visuals::dark(), accent),
        Theme::Light => accented(Visuals::light(), accent),
        Theme::HighContrast => high_contrast(accent),
    };
    ctx.set_visuals(visuals);
}

/// A dark base pushed to stronger contrast: near-black panels, white text and
/// brighter, heavier strokes so edges read clearly.
fn high_contrast(accent: Color32) -> Visuals {
    let mut visuals = accented(Visuals::dark(), accent);
    visuals.override_text_color = Some(Color32::WHITE);
    visuals.panel_fill = Color32::from_gray(8);
    visuals.window_fill = Color32::from_gray(8);
    visuals.extreme_bg_color = Color32::BLACK;
    let widgets = &mut visuals.widgets;
    for style in [
        &mut widgets.noninteractive,
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        style.bg_stroke.color = Color32::from_gray(200);
        style.bg_stroke.width = style.bg_stroke.width.max(1.0);
        style.fg_stroke.color = Color32::WHITE;
    }
    visuals
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The accent is process-global, so tests that touch it share one lock.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn every_theme_applies_without_panic() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = Context::default();
        for theme in Theme::ALL {
            apply(&ctx, theme, BRAND_ACCENT);
            apply(&ctx, theme, Color32::from_rgb(0x11, 0x99, 0x33));
        }
        apply(&ctx, Theme::Dark, BRAND_ACCENT);
    }

    #[test]
    fn accent_parses_or_falls_back() {
        assert_eq!(accent_color("#112233"), Color32::from_rgb(0x11, 0x22, 0x33));
        assert_eq!(accent_color("not a colour"), BRAND_ACCENT);
        assert_eq!(accent_color("#12"), BRAND_ACCENT);
    }

    #[test]
    fn apply_updates_the_live_accent_for_every_theme() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = Context::default();
        let custom = accent_color("#10A0C0");
        for theme in Theme::ALL {
            apply(&ctx, theme, custom);
            assert_eq!(accent(), custom, "{theme:?}");
            assert_eq!(ctx.global_style().visuals.selection.stroke.color, custom);
            apply(&ctx, theme, BRAND_ACCENT);
            assert_eq!(accent(), BRAND_ACCENT, "{theme:?}");
        }
    }

    /// Guard: no other module may paint with a fixed accent constant again; the
    /// accent source is [`accent`] (set by [`apply`]).
    #[test]
    fn no_hand_painted_accent_const_remains() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "rs") || path.ends_with("theme.rs") {
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            for (n, line) in src.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                assert!(
                    !code.contains("theme::ACCENT") && !code.contains("const ACCENT: Color32"),
                    "{}:{}: use theme::accent() instead of a fixed accent",
                    path.display(),
                    n + 1
                );
            }
        }
    }
}
