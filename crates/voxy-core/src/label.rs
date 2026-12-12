//! Layer label colors (format 0.8.0).
//!
//! A label is an optional organising color on a layer, shown as a swatch in
//! the timeline and searchable by name. It never affects rendering. A
//! project is written as 0.8.0 only if some layer has a label.

use serde::{Deserialize, Serialize};

/// One of voXY's label colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelColor {
    Red,
    Orange,
    Yellow,
    Green,
    Teal,
    Blue,
    Purple,
    Pink,
    Grey,
}

impl LabelColor {
    /// Every label color, in menu order.
    pub const ALL: [LabelColor; 9] = [
        LabelColor::Red,
        LabelColor::Orange,
        LabelColor::Yellow,
        LabelColor::Green,
        LabelColor::Teal,
        LabelColor::Blue,
        LabelColor::Purple,
        LabelColor::Pink,
        LabelColor::Grey,
    ];

    /// The name shown in menus and matched by the layer filter.
    pub fn label(self) -> &'static str {
        match self {
            LabelColor::Red => "Red",
            LabelColor::Orange => "Orange",
            LabelColor::Yellow => "Yellow",
            LabelColor::Green => "Green",
            LabelColor::Teal => "Teal",
            LabelColor::Blue => "Blue",
            LabelColor::Purple => "Purple",
            LabelColor::Pink => "Pink",
            LabelColor::Grey => "Grey",
        }
    }

    /// The swatch color as sRGB bytes. Display only.
    pub fn srgb(self) -> [u8; 3] {
        match self {
            LabelColor::Red => [0xE0, 0x4F, 0x4F],
            LabelColor::Orange => [0xE8, 0x8E, 0x3C],
            LabelColor::Yellow => [0xE6, 0xC8, 0x3C],
            LabelColor::Green => [0x58, 0xB8, 0x5C],
            LabelColor::Teal => [0x3C, 0xB4, 0xAA],
            LabelColor::Blue => [0x4C, 0x8D, 0xE0],
            LabelColor::Purple => [0x9A, 0x6C, 0xE0],
            LabelColor::Pink => [0xE0, 0x6C, 0xB4],
            LabelColor::Grey => [0x96, 0x96, 0x9C],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_colors_are_distinct() {
        for (i, a) in LabelColor::ALL.iter().enumerate() {
            for b in &LabelColor::ALL[i + 1..] {
                assert_ne!(a.label(), b.label());
                assert_ne!(a.srgb(), b.srgb());
            }
        }
    }

    #[test]
    fn serde_uses_snake_case_names() {
        assert_eq!(
            serde_json::to_string(&LabelColor::Teal).unwrap(),
            "\"teal\""
        );
        assert_eq!(
            serde_json::from_str::<LabelColor>("\"purple\"").unwrap(),
            LabelColor::Purple
        );
    }
}
