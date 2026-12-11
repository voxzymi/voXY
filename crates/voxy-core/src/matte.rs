//! Layer-level track mattes (design proposal §3.1 and §4.2).
//!
//! A layer with a track matte shows only where another layer of the same
//! composition (its *matte source*) has coverage. The coverage is the
//! source's alpha or luma, optionally inverted: the same two channels and
//! the same invert switch as an effect matte ([`crate::EffectMatte`]), so
//! both kinds of matte read another layer the same way and are written the
//! same way on disk.
//!
//! Rules (format [`crate::persist::MATTES_VERSION`]):
//!
//! - The source is another layer of the same composition, referenced by
//!   its stable ID, so reordering layers never changes which layer is the
//!   matte. Deleting the source clears the matte; copying layers together
//!   (duplicating a composition, un-precomposing) points the copy at the
//!   copied source; a source left behind in another composition is
//!   cleared, like effect mattes and layer-reference parameters.
//! - Chains are allowed (the source may itself use a matte), cycles are not.
//! - A layer that is the matte source of any layer in its composition is
//!   never drawn by itself (as in other compositors, using a layer as a
//!   matte turns its own picture off). Its visibility switch does not
//!   matter for the matte; its in and out points do: outside them it has no
//!   coverage.
//! - Adjustment layers cannot use a track matte yet.

use serde::{Deserialize, Serialize};

use crate::comp::Composition;
use crate::effect::MatteChannel;
use crate::id::LayerId;

/// A layer's track matte: which layer limits it, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TrackMatte {
    /// The matte source, a layer of the same composition.
    pub layer: LayerId,
    #[serde(default)]
    pub channel: MatteChannel,
    #[serde(default)]
    pub invert: bool,
}

/// The four ways a track matte reads its source, in menu order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackMatteMode {
    Alpha,
    AlphaInverted,
    Luma,
    LumaInverted,
}

impl TrackMatteMode {
    pub const ALL: [TrackMatteMode; 4] = [
        TrackMatteMode::Alpha,
        TrackMatteMode::AlphaInverted,
        TrackMatteMode::Luma,
        TrackMatteMode::LumaInverted,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TrackMatteMode::Alpha => "Alpha Matte",
            TrackMatteMode::AlphaInverted => "Alpha Inverted Matte",
            TrackMatteMode::Luma => "Luma Matte",
            TrackMatteMode::LumaInverted => "Luma Inverted Matte",
        }
    }

    pub fn channel(self) -> MatteChannel {
        match self {
            TrackMatteMode::Alpha | TrackMatteMode::AlphaInverted => MatteChannel::Alpha,
            TrackMatteMode::Luma | TrackMatteMode::LumaInverted => MatteChannel::Luma,
        }
    }

    pub fn inverted(self) -> bool {
        matches!(
            self,
            TrackMatteMode::AlphaInverted | TrackMatteMode::LumaInverted
        )
    }

    /// The matte reading `layer` this way.
    pub fn with_source(self, layer: LayerId) -> TrackMatte {
        TrackMatte {
            layer,
            channel: self.channel(),
            invert: self.inverted(),
        }
    }
}

impl TrackMatte {
    pub fn mode(&self) -> TrackMatteMode {
        match (self.channel, self.invert) {
            (MatteChannel::Alpha, false) => TrackMatteMode::Alpha,
            (MatteChannel::Alpha, true) => TrackMatteMode::AlphaInverted,
            (MatteChannel::Luma, false) => TrackMatteMode::Luma,
            (MatteChannel::Luma, true) => TrackMatteMode::LumaInverted,
        }
    }

    /// The coverage of a premultiplied working-space matte pixel
    /// `[r, g, b, a]`, `0..=1`: its alpha, or the Rec. 709 luma of its
    /// premultiplied colour (so transparent counts as black), then
    /// inverted if asked. The renderer's shader uses the same formula.
    pub fn coverage(&self, rgba: [f32; 4]) -> f32 {
        let v = match self.channel {
            MatteChannel::Alpha => rgba[3],
            MatteChannel::Luma => 0.2126 * rgba[0] + 0.7152 * rgba[1] + 0.0722 * rgba[2],
        }
        .clamp(0.0, 1.0);
        if self.invert { 1.0 - v } else { v }
    }
}

/// Whether following track mattes from `from` reaches `target` (`from`
/// itself included).
pub(crate) fn matte_reaches(comp: &Composition, from: LayerId, target: LayerId) -> bool {
    let mut cur = Some(from);
    let mut steps = 0;
    while let Some(id) = cur {
        if id == target {
            return true;
        }
        steps += 1;
        if steps > comp.layers.len() {
            // A cycle that does not pass through `target`.
            return false;
        }
        cur = comp.layer(id).and_then(|l| l.matte).map(|m| m.layer);
    }
    false
}

/// The layers of `comp` that are a track-matte source of some layer in it.
/// They are not drawn by themselves.
pub fn matte_sources(comp: &Composition) -> Vec<LayerId> {
    let mut out: Vec<LayerId> = comp
        .layers
        .iter()
        .filter_map(|l| l.matte.map(|m| m.layer))
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}
