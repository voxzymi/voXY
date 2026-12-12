//! File names for image sequences.
//!
//! A pattern is a file name with one run of `#` marking the frame number,
//! zero-padded to the run's length: `shot_#####.png` gives `shot_00012.png`.
//! A number longer than the run is written in full, never cut. `.png` is
//! added when the pattern has no extension of that kind.

use crate::ExportError;

/// Longest run of `#` accepted.
pub const MAX_DIGITS: usize = 10;

/// Characters that are not allowed in file names on some platform voXY
/// supports (Windows is the strictest), plus both path separators.
const FORBIDDEN: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

/// A parsed file name pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamePattern {
    prefix: String,
    digits: usize,
    suffix: String,
}

impl NamePattern {
    /// Parses `text`, adding `extension` (without the dot) when the pattern
    /// does not already end with it.
    pub fn parse(text: &str, extension: &str) -> Result<Self, ExportError> {
        let text = text.trim();
        let bad = |why: String| Err(ExportError::Invalid(why));
        if text.is_empty() {
            return bad("Enter a file name pattern, such as frame_#####.png.".to_owned());
        }
        if let Some(c) = text
            .chars()
            .find(|c| FORBIDDEN.contains(c) || c.is_control())
        {
            return bad(format!(
                "The file name pattern cannot contain “{}”.",
                c.escape_default()
            ));
        }
        let Some(start) = text.find('#') else {
            return bad("Add a run of # where the frame number goes, such as frame_#####.".into());
        };
        let digits = text[start..].chars().take_while(|&c| c == '#').count();
        let (prefix, rest) = text.split_at(start);
        let suffix = &rest[digits..];
        if suffix.contains('#') {
            return bad("Use only one run of # in the file name pattern.".to_owned());
        }
        if digits > MAX_DIGITS {
            return bad(format!("Use at most {MAX_DIGITS} # for the frame number."));
        }
        let dot_ext = format!(".{extension}");
        let mut suffix = suffix.to_owned();
        if !suffix.to_ascii_lowercase().ends_with(&dot_ext) {
            suffix.push_str(&dot_ext);
        }
        Ok(NamePattern {
            prefix: prefix.to_owned(),
            digits,
            suffix,
        })
    }

    /// The file name for frame number `n` (never negative; see
    /// [`check_start_number`]).
    pub fn file_name(&self, n: u64) -> String {
        format!(
            "{}{:0width$}{}",
            self.prefix,
            n,
            self.suffix,
            width = self.digits
        )
    }

    /// How many digits the frame number is padded to.
    pub fn digits(&self) -> usize {
        self.digits
    }
}

/// A default pattern for a composition named `comp_name`: the name with
/// characters that cannot be in a file name replaced by `_`, then
/// `_#####.png`.
pub fn default_pattern(comp_name: &str) -> String {
    let mut base: String = comp_name
        .trim()
        .chars()
        .map(|c| {
            if FORBIDDEN.contains(&c) || c.is_control() || c == '#' {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Windows drops trailing dots and spaces from names.
    while base.ends_with(['.', ' ']) {
        base.pop();
    }
    if base.is_empty() {
        base.push_str("frame");
    }
    format!("{base}_#####.png")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(t: &str) -> Result<NamePattern, ExportError> {
        NamePattern::parse(t, "png")
    }

    #[test]
    fn frame_numbers_are_zero_padded() {
        let p = parse("shot_#####.png").unwrap();
        assert_eq!(p.file_name(0), "shot_00000.png");
        assert_eq!(p.file_name(12), "shot_00012.png");
        assert_eq!(p.digits(), 5);
        // Longer numbers are written in full.
        assert_eq!(p.file_name(1_234_567), "shot_1234567.png");
        let p = parse("#").unwrap();
        assert_eq!(p.file_name(7), "7.png");
        let p = parse("a##b").unwrap();
        assert_eq!(p.file_name(3), "a03b.png");
    }

    #[test]
    fn the_extension_is_added_once() {
        assert_eq!(parse("f_###").unwrap().file_name(1), "f_001.png");
        assert_eq!(parse("f_###.PNG").unwrap().file_name(1), "f_001.PNG");
        assert_eq!(parse("  f_###.png  ").unwrap().file_name(1), "f_001.png");
        assert_eq!(parse("f_###.tmp").unwrap().file_name(1), "f_001.tmp.png");
    }

    #[test]
    fn bad_patterns_are_refused_with_a_reason() {
        for t in [
            "",
            "   ",
            "frame",
            "a#b#",
            "dir/f_###",
            "dir\\f_###",
            "c:f_###",
            "f_###?",
            "f_\t###",
            "###########",
        ] {
            let e = parse(t).expect_err(t);
            assert_ne!(e.to_string(), "");
        }
    }

    #[test]
    fn default_patterns_are_valid_file_names() {
        assert_eq!(default_pattern("Main Comp"), "Main Comp_#####.png");
        assert_eq!(default_pattern("a/b:c#"), "a_b_c__#####.png");
        assert_eq!(default_pattern("  "), "frame_#####.png");
        assert_eq!(default_pattern("end. "), "end_#####.png");
        for name in ["x", "a/b", "#", "..."] {
            assert!(parse(&default_pattern(name)).is_ok(), "{name}");
        }
    }
}
