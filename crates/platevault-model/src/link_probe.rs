// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! What the Link and Copy probe reports and recommends (spec 069 PREP-FR-23,
//! PREP-AC-44 to PREP-AC-48).
//!
//! When the user sets a Project's folder, and again at Apply, the probe
//! looks at the folder's volume against the volumes of the Project's source
//! locations and preselects the View mode with a one-word reason chip. The
//! tooltip carries the explanation, so the chip is only the tag.

use serde::{Deserialize, Serialize};

use crate::{SymlinkCapability, ViewMode, VolumeKind};

/// The prefix of the temporary folder the probe works in inside the Project
/// folder's parent; it is removed with everything in it.
pub const LINK_PROBE_PREFIX: &str = ".platevault-link-probe-";

/// The one-word reason beside the preselected mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum LinkChip {
    /// Links work and nothing marks the volume: Link is preselected.
    Ready,
    /// A fixed local second disk where a symlink can be made: Link stays
    /// preselected.
    OtherVolume,
    /// A removable volume: Copy is preselected (Link, where it works, stays
    /// selectable).
    Removable,
    /// A network volume: Copy is preselected.
    Network,
    /// No symlink right: Windows Developer Mode is off.
    Privilege,
    /// A filesystem that holds no symlinks, such as FAT or exFAT.
    Filesystem,
}

/// What the probe found about the Project folder's volume (PREP-FR-23 a to f).
#[allow(clippy::struct_excessive_bools)] // independent findings of the probe, reported as they are
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LinkProbe {
    /// The kind of volume the Project folder is on.
    pub volume_kind: VolumeKind,
    /// Some source location is on another volume than the Project folder.
    pub other_volume: bool,
    /// Every source is on a volume of the Project folder's kind.
    pub same_kind_as_sources: bool,
    /// Whether a file symlink was created, read back and removed there; on
    /// Windows without the right, `DeveloperModeOff`.
    pub symlink: SymlinkCapability,
    /// Whether a directory junction can be made there. Windows only, and
    /// reported only: a View holds none. `None` where it is not applicable.
    pub junction: Option<bool>,
    /// Whether a hard link can be made there. Reported only: a View holds
    /// none.
    pub hard_link: bool,
    /// Whether a copy of a source would be a copy-on-write clone: the folder
    /// shares a volume with a source and its filesystem clones.
    pub clones: bool,
}

/// The mode the probe preselects, with its chip (PREP-FR-23).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LinkRecommendation {
    pub preselected: ViewMode,
    pub chip: LinkChip,
    /// Link (Symlinks mode) can be chosen: the symlink test passed.
    pub link_selectable: bool,
    /// Copy can be chosen. A Siril Project is not offered Copy where the
    /// symlink test fails, because its working sets are symlinks in either
    /// mode (PREP-FR-17).
    pub copy_offered: bool,
}

impl LinkRecommendation {
    /// The mode in force: the user's explicit choice where it can be chosen
    /// (an explicit Link on a Copy recommendation is kept), else the
    /// preselection.
    #[must_use]
    pub const fn mode_for(&self, chosen: Option<ViewMode>) -> ViewMode {
        match chosen {
            Some(ViewMode::Symlinks) if self.link_selectable => ViewMode::Symlinks,
            Some(ViewMode::Copies) if self.copy_offered => ViewMode::Copies,
            _ => self.preselected,
        }
    }
}

impl LinkProbe {
    /// Preselect Link or Copy and name why (PREP-FR-23). `siril` is a Siril
    /// Project, whose preselection follows the symlink test only.
    #[must_use]
    pub const fn recommend(&self, siril: bool) -> LinkRecommendation {
        let failed = match self.symlink {
            SymlinkCapability::Available => None,
            SymlinkCapability::DeveloperModeOff => Some(LinkChip::Privilege),
            SymlinkCapability::Unsupported => Some(LinkChip::Filesystem),
        };
        if let Some(chip) = failed {
            // Without symlinks Siril has no mode at all; anything else has Copy.
            return LinkRecommendation {
                preselected: if siril { ViewMode::Symlinks } else { ViewMode::Copies },
                chip,
                link_selectable: false,
                copy_offered: !siril,
            };
        }
        let marked = match self.volume_kind {
            VolumeKind::Removable => Some(LinkChip::Removable),
            VolumeKind::Network => Some(LinkChip::Network),
            VolumeKind::Local => None,
        };
        let chip = match marked {
            Some(chip) => chip,
            None if self.other_volume => LinkChip::OtherVolume,
            None => LinkChip::Ready,
        };
        let preselected =
            if marked.is_some() && !siril { ViewMode::Copies } else { ViewMode::Symlinks };
        LinkRecommendation { preselected, chip, link_selectable: true, copy_offered: true }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn probe(
        volume_kind: VolumeKind,
        other_volume: bool,
        symlink: SymlinkCapability,
    ) -> LinkProbe {
        LinkProbe {
            volume_kind,
            other_volume,
            same_kind_as_sources: !other_volume,
            symlink,
            junction: None,
            hard_link: true,
            clones: false,
        }
    }

    const OK: SymlinkCapability = SymlinkCapability::Available;

    /// PREP-AC-44: removable preselects Copy, Link stays selectable; a fixed
    /// second disk keeps Link; one volume is Ready.
    #[test]
    fn the_volume_picks_the_mode_and_the_chip() {
        let removable = probe(VolumeKind::Removable, true, OK).recommend(false);
        assert_eq!(
            (removable.preselected, removable.chip),
            (ViewMode::Copies, LinkChip::Removable)
        );
        assert!(removable.link_selectable && removable.copy_offered);
        let second = probe(VolumeKind::Local, true, OK).recommend(false);
        assert_eq!((second.preselected, second.chip), (ViewMode::Symlinks, LinkChip::OtherVolume));
        let same = probe(VolumeKind::Local, false, OK).recommend(false);
        assert_eq!((same.preselected, same.chip), (ViewMode::Symlinks, LinkChip::Ready));
    }

    /// PREP-AC-45, PREP-AC-46: no symlink disables Link and names the cause;
    /// a network share where symlinks work keeps Link selectable.
    #[test]
    fn a_failed_symlink_test_disables_link_and_names_the_cause() {
        let privilege = probe(VolumeKind::Local, false, SymlinkCapability::DeveloperModeOff);
        let privilege = privilege.recommend(false);
        assert_eq!(
            (privilege.preselected, privilege.chip),
            (ViewMode::Copies, LinkChip::Privilege)
        );
        assert!(!privilege.link_selectable && privilege.copy_offered);
        let fat =
            probe(VolumeKind::Removable, true, SymlinkCapability::Unsupported).recommend(false);
        assert_eq!((fat.preselected, fat.chip), (ViewMode::Copies, LinkChip::Filesystem));
        assert!(!fat.link_selectable);
        let share = probe(VolumeKind::Network, true, OK).recommend(false);
        assert_eq!((share.preselected, share.chip), (ViewMode::Copies, LinkChip::Network));
        assert!(share.link_selectable);
    }

    /// PREP-AC-47: a Siril Project follows the symlink test only; where it
    /// fails Copy is not offered.
    #[test]
    fn siril_follows_the_symlink_test_only() {
        let removable = probe(VolumeKind::Removable, true, OK).recommend(true);
        assert_eq!(
            (removable.preselected, removable.chip),
            (ViewMode::Symlinks, LinkChip::Removable)
        );
        let failed =
            probe(VolumeKind::Local, false, SymlinkCapability::Unsupported).recommend(true);
        assert_eq!(failed.chip, LinkChip::Filesystem);
        assert!(!failed.link_selectable && !failed.copy_offered);
    }

    /// PREP-AC-45: an explicit Link on a Copy recommendation is kept, unless
    /// Link cannot be made.
    #[test]
    fn an_explicit_link_on_a_copy_recommendation_is_kept() {
        let removable = probe(VolumeKind::Removable, true, OK).recommend(false);
        assert_eq!(removable.mode_for(Some(ViewMode::Symlinks)), ViewMode::Symlinks);
        assert_eq!(removable.mode_for(None), ViewMode::Copies);
        let failed =
            probe(VolumeKind::Local, false, SymlinkCapability::Unsupported).recommend(false);
        assert_eq!(failed.mode_for(Some(ViewMode::Symlinks)), ViewMode::Copies);
    }
}
