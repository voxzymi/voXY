//! After-Effects-familiarity polish (design §8): UI-free logic with unit
//! tests. Kept in one folder so each item is a small, separate file.
//!
//! - [`prop_reveal`]: the `P S R T A U` keys that show only some of a
//!   layer's property rows in the timeline (§8.3).
//! - [`shortcut_tip`]: tooltip text with the shortcut, read from the
//!   rebindable keymap (§8.5).

pub mod default_workspace;
pub mod prop_reveal;
pub mod shortcut_tip;
