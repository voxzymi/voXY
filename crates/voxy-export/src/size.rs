//! Output size overrides.
//!
//! An override changes only the export's [`RenderSettings::scale`]; the
//! composition is never edited. The compositor scales uniformly, so a target
//! width or height keeps the composition's frame aspect, and the other side
//! is rounded the same way the viewport rounds it.

use voxy_render::RenderSettings;

use crate::ExportError;

/// Largest scale an export may ask for, in percent.
pub const MAX_PERCENT: f64 = 400.0;

/// The output size the user asked for.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum SizeChoice {
    /// The composition's own size.
    #[default]
    Full,
    /// A percentage of the composition's size (100 = full size).
    Percent(f64),
    /// This many pixels wide; the height follows the frame aspect.
    Width(u32),
    /// This many pixels high; the width follows the frame aspect.
    Height(u32),
}

/// The render scale for `choice` on a `width`×`height` composition.
pub fn resolve_scale(width: u32, height: u32, choice: SizeChoice) -> Result<f64, ExportError> {
    let scale = match choice {
        SizeChoice::Full => 1.0,
        SizeChoice::Percent(p) => {
            if !p.is_finite() || p <= 0.0 || p > MAX_PERCENT {
                return Err(ExportError::Invalid(format!(
                    "The scale must be above 0% and at most {MAX_PERCENT}%."
                )));
            }
            p / 100.0
        }
        SizeChoice::Width(w) => target_scale(w, width, "width")?,
        SizeChoice::Height(h) => target_scale(h, height, "height")?,
    };
    Ok(scale)
}

fn target_scale(target: u32, comp: u32, what: &str) -> Result<f64, ExportError> {
    if target == 0 {
        return Err(ExportError::Invalid(format!(
            "The {what} must be at least 1 pixel."
        )));
    }
    let scale = f64::from(target) / f64::from(comp.max(1));
    if scale > MAX_PERCENT / 100.0 {
        return Err(ExportError::Invalid(format!(
            "A {what} of {target} pixels is more than {MAX_PERCENT}% of the composition."
        )));
    }
    Ok(scale)
}

/// Export render settings at `scale`: every effect, full quality.
pub fn export_settings(scale: f64) -> RenderSettings {
    RenderSettings::at_scale(scale)
}

/// The output size for `choice`.
pub fn output_size(width: u32, height: u32, choice: SizeChoice) -> Result<(u32, u32), ExportError> {
    Ok(export_settings(resolve_scale(width, height, choice)?).output_size(width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_follow_the_choice() {
        let s = |c| output_size(1920, 1080, c).ok();
        assert_eq!(s(SizeChoice::Full), Some((1920, 1080)));
        assert_eq!(s(SizeChoice::Percent(50.0)), Some((960, 540)));
        assert_eq!(s(SizeChoice::Percent(200.0)), Some((3840, 2160)));
        assert_eq!(s(SizeChoice::Width(1280)), Some((1280, 720)));
        assert_eq!(s(SizeChoice::Height(720)), Some((1280, 720)));
        // Odd results round like the viewport and never reach zero.
        assert_eq!(s(SizeChoice::Width(1)), Some((1, 1)));
        assert_eq!(
            output_size(101, 51, SizeChoice::Percent(50.0)).ok(),
            Some((51, 26))
        );
    }

    #[test]
    fn bad_sizes_are_refused() {
        for c in [
            SizeChoice::Percent(0.0),
            SizeChoice::Percent(-5.0),
            SizeChoice::Percent(f64::NAN),
            SizeChoice::Percent(401.0),
            SizeChoice::Width(0),
            SizeChoice::Height(0),
            SizeChoice::Width(1920 * 4 + 1),
        ] {
            assert!(output_size(1920, 1080, c).is_err(), "{c:?}");
        }
    }
}
