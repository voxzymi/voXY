//! Layer label colors (format 0.8.0).

use std::borrow::Cow;

use crate::document::Document;
use crate::id::LayerId;
use crate::label::LabelColor;

use super::{Command, CommandError};

/// Sets (or, with `None`, clears) the label color of layers. One undo step
/// however many layers are named.
#[derive(Debug, Clone)]
pub struct SetLayerLabel {
    pub layers: Vec<LayerId>,
    pub label: Option<LabelColor>,
}

impl Command for SetLayerLabel {
    fn label(&self) -> Cow<'static, str> {
        match self.label {
            Some(_) => "Set Layer Label".into(),
            None => "Clear Layer Label".into(),
        }
    }

    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        // The edit runs on a copy that is dropped on error, so a bad ID
        // changes nothing.
        for &id in &self.layers {
            doc.layer_mut(id)
                .ok_or_else(|| CommandError::NotFound(id.to_string()))?
                .label = self.label;
        }
        Ok(())
    }
}
