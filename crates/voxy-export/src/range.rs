//! Which frames an export covers.
//!
//! Frame numbers are composition frames: frame `f` shows the composition at
//! `FrameRate::frame_to_time(f)`, the same mapping the timeline and the
//! transport use, so "frame 12" means the same picture everywhere.

use voxy_core::{Composition, FrameRate, Time};

use crate::ExportError;

/// The range the user asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RangeChoice {
    /// The composition's work area (the whole composition when none is set).
    #[default]
    WorkArea,
    /// Every frame of the composition.
    Full,
    /// First and last frame, both included.
    Custom { first: i64, last: i64 },
}

/// A resolved range of composition frames, both ends included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRange {
    pub first: i64,
    pub last: i64,
}

impl FrameRange {
    /// How many frames the range holds (never zero).
    pub fn len(self) -> u64 {
        (self.last - self.first + 1) as u64
    }

    /// Always `false`: an empty range is never built. Present for clippy's
    /// `len_without_is_empty`.
    pub fn is_empty(self) -> bool {
        false
    }

    /// The frame numbers in order.
    pub fn frames(self) -> impl Iterator<Item = i64> {
        self.first..=self.last
    }

    /// The frame at position `index` (0 is the first frame).
    pub fn frame_at(self, index: u64) -> i64 {
        self.first + index as i64
    }
}

/// The frames whose time lies in `[start, end)`: the first frame at or after
/// `start` up to the last frame before `end`. `None` if there is none.
pub fn frames_between(rate: FrameRate, start: Time, end: Time) -> Option<FrameRange> {
    let mut first = rate.time_to_frame(start);
    if rate.frame_to_time(first) < start {
        first += 1;
    }
    let mut last = rate.time_to_frame(end);
    while rate.frame_to_time(last) >= end {
        last -= 1;
    }
    (last >= first).then_some(FrameRange { first, last })
}

/// Every frame of `comp`.
pub fn full_range(comp: &Composition) -> Option<FrameRange> {
    frames_between(comp.frame_rate, Time::ZERO, comp.duration)
}

/// Resolves `choice` against `comp`. A custom range must lie inside the
/// composition and must not be reversed.
pub fn resolve_range(comp: &Composition, choice: RangeChoice) -> Result<FrameRange, ExportError> {
    let full = full_range(comp)
        .ok_or_else(|| ExportError::Invalid("The composition has no frames.".to_owned()))?;
    match choice {
        RangeChoice::Full => Ok(full),
        RangeChoice::WorkArea => {
            let w = comp.work_range();
            frames_between(comp.frame_rate, w.start, w.end).ok_or_else(|| {
                ExportError::Invalid("The work area holds no whole frame.".to_owned())
            })
        }
        RangeChoice::Custom { first, last } => {
            if first > last {
                return Err(ExportError::Invalid(format!(
                    "The first frame ({first}) comes after the last frame ({last})."
                )));
            }
            if first < full.first || last > full.last {
                return Err(ExportError::Invalid(format!(
                    "Frames {first} to {last} are outside the composition (frames {} to {}).",
                    full.first, full.last
                )));
            }
            Ok(FrameRange { first, last })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxy_core::{CompSettings, Document, WorkArea};

    fn comp(rate: FrameRate, frames: i64) -> Composition {
        let doc = Document::with_comp(
            "C",
            CompSettings {
                frame_rate: rate,
                duration: rate.frame_to_time(frames),
                ..CompSettings::default()
            },
        );
        doc.main().cloned().expect("comp")
    }

    #[test]
    fn full_range_covers_every_frame() {
        let c = comp(FrameRate::FPS_30, 90);
        let r = resolve_range(&c, RangeChoice::Full).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(r, FrameRange { first: 0, last: 89 });
        assert_eq!(r.len(), 90);
        assert_eq!(r.frames().count(), 90);
        assert_eq!(r.frame_at(5), 5);
    }

    #[test]
    fn fractional_rates_keep_every_frame() {
        for rate in [
            FrameRate::FPS_29_97,
            FrameRate::FPS_23_976,
            FrameRate::FPS_59_94,
        ] {
            let c = comp(rate, 1001);
            let r = full_range(&c).unwrap_or_else(|| panic!("frames"));
            assert_eq!((r.first, r.last), (0, 1000), "{rate}");
        }
    }

    #[test]
    fn work_area_selects_its_frames_and_defaults_to_full() {
        let mut c = comp(FrameRate::FPS_25, 100);
        assert_eq!(
            resolve_range(&c, RangeChoice::WorkArea).ok(),
            Some(FrameRange { first: 0, last: 99 })
        );
        // A work area between frame times starts at the next whole frame.
        c.work_area = Some(WorkArea {
            start: FrameRate::FPS_25.frame_to_time(10) + Time::from_millis(1),
            end: FrameRate::FPS_25.frame_to_time(20),
        });
        assert_eq!(
            resolve_range(&c, RangeChoice::WorkArea).ok(),
            Some(FrameRange {
                first: 11,
                last: 19
            })
        );
        // Too short for any frame.
        c.work_area = Some(WorkArea {
            start: FrameRate::FPS_25.frame_to_time(10) + Time::from_millis(1),
            end: FrameRate::FPS_25.frame_to_time(10) + Time::from_millis(2),
        });
        assert!(resolve_range(&c, RangeChoice::WorkArea).is_err());
    }

    #[test]
    fn custom_ranges_are_checked() {
        let c = comp(FrameRate::FPS_30, 30);
        assert_eq!(
            resolve_range(&c, RangeChoice::Custom { first: 3, last: 3 }).ok(),
            Some(FrameRange { first: 3, last: 3 })
        );
        for (first, last) in [(5, 4), (-1, 3), (0, 30)] {
            let e = resolve_range(&c, RangeChoice::Custom { first, last });
            assert!(e.is_err(), "{first}..{last}");
        }
    }
}
