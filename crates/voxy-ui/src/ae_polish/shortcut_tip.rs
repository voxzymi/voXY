//! Tooltip text that carries an action's shortcuts (design §8.5).
//!
//! The shortcuts come from the [`Keymap`], so a rebinding shows up in the
//! tooltip and an unbound action shows plain text. Menus already print the
//! first shortcut; this extends the same table to buttons.

use egui::{Context, Response};

use crate::actions::{Action, Keymap};

/// `text` followed by the shortcut labels in parentheses, or `text` alone when
/// there are none. The labels are already formatted for the platform.
pub fn with_shortcuts(text: &str, labels: &[String]) -> String {
    if labels.is_empty() {
        text.to_owned()
    } else {
        format!("{text} ({})", labels.join(", "))
    }
}

/// The tooltip for a button that runs `action`: `text` plus the shortcuts
/// the keymap binds to it right now.
pub fn action_tip(ctx: &Context, keymap: &Keymap, action: Action, text: &str) -> String {
    let labels: Vec<String> = keymap
        .bindings(action)
        .iter()
        .map(|s| ctx.format_shortcut(s))
        .collect();
    with_shortcuts(text, &labels)
}

/// Adds the hover tooltip for `action` to a button's response. Works on a
/// disabled button too (the disabled tooltip, if any, is set separately).
pub fn hover_action(response: Response, keymap: &Keymap, action: Action, text: &str) -> Response {
    let tip = action_tip(&response.ctx, keymap, action, text);
    response.on_hover_text(tip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::shortcut_from_text;

    #[test]
    fn no_shortcut_leaves_the_text_alone() {
        assert_eq!(with_shortcuts("Remove effect", &[]), "Remove effect");
    }

    #[test]
    fn shortcuts_are_listed_in_parentheses() {
        let one = ["Ctrl+Z".to_owned()];
        assert_eq!(with_shortcuts("Undo", &one), "Undo (Ctrl+Z)");
        let two = ["Ctrl+Shift+Z".to_owned(), "Ctrl+Y".to_owned()];
        assert_eq!(with_shortcuts("Redo", &two), "Redo (Ctrl+Shift+Z, Ctrl+Y)");
    }

    #[test]
    fn the_tip_follows_the_keymap_and_rebinding() {
        let ctx = Context::default();
        let mut km = Keymap::default();
        // No default: plain text.
        assert_eq!(
            action_tip(&ctx, &km, Action::EffectRemove, "Remove effect"),
            "Remove effect"
        );
        // A binding appears; Ctrl is the platform's command key.
        km.set(
            Action::EffectRemove,
            vec![shortcut_from_text("Ctrl+Alt+X").unwrap()],
        );
        let tip = action_tip(&ctx, &km, Action::EffectRemove, "Remove effect");
        assert!(tip.starts_with("Remove effect ("), "{tip}");
        assert!(tip.contains('X'), "{tip}");
        // Unbinding removes it again.
        km.set(Action::EffectRemove, vec![]);
        assert_eq!(
            action_tip(&ctx, &km, Action::EffectRemove, "Remove effect"),
            "Remove effect"
        );
    }
}
