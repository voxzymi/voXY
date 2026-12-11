//! Track-matte commands ([`crate::matte`]). Each is one undo step.

use std::borrow::Cow;

use super::{Command, CommandError};
use crate::document::Document;
use crate::id::LayerId;
use crate::layer::LayerKind;
use crate::matte::{TrackMatte, matte_reaches};

/// Sets a layer's track matte (its source and mode), or clears it with
/// `matte: None`. The source must be another layer of the same
/// composition, and the change must not make a cycle of mattes.
#[derive(Debug, Clone)]
pub struct SetTrackMatte {
    pub layer: LayerId,
    pub matte: Option<TrackMatte>,
}

impl Command for SetTrackMatte {
    fn label(&self) -> Cow<'static, str> {
        if self.matte.is_some() {
            "Set Track Matte"
        } else {
            "Clear Track Matte"
        }
        .into()
    }

    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        let (comp, layer) = doc
            .find_layer(self.layer)
            .ok_or_else(|| CommandError::NotFound(self.layer.to_string()))?;
        if let Some(m) = self.matte {
            if matches!(layer.kind, LayerKind::Adjustment) {
                return Err(CommandError::Invalid(
                    "adjustment layers cannot use a track matte".into(),
                ));
            }
            let c = doc
                .comp(comp)
                .ok_or_else(|| CommandError::NotFound(comp.to_string()))?;
            if m.layer == self.layer || c.layer(m.layer).is_none() {
                return Err(CommandError::Invalid(
                    "the track matte must be another layer in the same composition".into(),
                ));
            }
            if matte_reaches(c, m.layer, self.layer) {
                return Err(CommandError::Invalid(
                    "that layer already uses this one as its matte, directly or through other mattes"
                        .into(),
                ));
            }
        }
        let l = doc
            .layer_mut(self.layer)
            .ok_or_else(|| CommandError::NotFound(self.layer.to_string()))?;
        l.matte = self.matte;
        Ok(())
    }
}
