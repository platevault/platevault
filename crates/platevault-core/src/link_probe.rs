// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Link and Copy probe (spec 069 PREP-FR-23, PREP-AC-44 to PREP-AC-48).
//!
//! It looks at the Project folder's volume against the volumes of the
//! Project's source locations and reports what a View could use there. The
//! decision from that report is [`LinkProbe::recommend`]. Nothing is cached:
//! each call probes the folder it is given. The probe folders it makes live
//! inside the chosen parent and are removed with their contents, so no file
//! is left behind.

use std::fs;
use std::path::Path;

use uuid::Uuid;

use crate::apply::files::{probe_clone, probe_symlinks};
use crate::library::{blocking, Library};
use crate::{
    inventory, LibraryError, LinkProbe, LinkRecommendation, Location, NativePath, VolumeKind,
    LINK_PROBE_PREFIX,
};

/// Probe `parent` against the volumes of `sources`.
///
/// A volume that cannot be qualified reads as a local volume that is not any
/// source's, so the probe still reports what the symlink test found.
///
/// # Errors
/// The OS error when `parent` can't hold even a plain file.
pub fn probe(parent: &Path, sources: &[Location]) -> Result<LinkProbe, LibraryError> {
    let symlink = probe_symlinks(parent).map_err(|error| LibraryError::from_io(parent, &error))?;
    let observed = inventory::observe_volume(parent)
        .map_err(|error| tracing::warn!(parent = %parent.display(), %error, "volume unread"))
        .ok();
    let volume_kind = observed.as_ref().map_or(VolumeKind::Local, |observed| observed.kind);
    let on_parent_volume = |source: &Location| {
        observed
            .as_ref()
            .is_some_and(|observed| observed.volume.same_volume(&source.identity.volume))
    };
    let other_volume = sources.iter().any(|source| !on_parent_volume(source));
    let same_kind_as_sources = sources.iter().all(|source| source.volume_kind == volume_kind);
    let extras = probe_extras(parent, sources.iter().any(on_parent_volume));
    Ok(LinkProbe {
        volume_kind,
        other_volume,
        same_kind_as_sources,
        symlink,
        junction: extras.junction,
        hard_link: extras.hard_link,
        clones: extras.clones,
    })
}

struct Extras {
    junction: Option<bool>,
    hard_link: bool,
    clones: bool,
}

/// The reported-only checks, in a probe folder of their own: a hard link, a
/// junction (Windows) and a clone of a file made there, which only counts
/// when a source shares the volume.
fn probe_extras(parent: &Path, shares_volume: bool) -> Extras {
    let none = Extras { junction: None, hard_link: false, clones: false };
    let Ok(probe) = tempfile::Builder::new().prefix(LINK_PROBE_PREFIX).tempdir_in(parent) else {
        return none;
    };
    let original = probe.path().join("original");
    if fs::write(&original, b"platevault").is_err() {
        return none;
    }
    Extras {
        junction: junction_possible(probe.path()),
        hard_link: fs::hard_link(&original, probe.path().join("hard")).is_ok(),
        clones: shares_volume && probe_clone(&original, probe.path()),
    }
}

/// Whether a directory junction can be made in `folder`. Windows only.
#[cfg(windows)]
fn junction_possible(folder: &Path) -> Option<bool> {
    let (target, junction) = (folder.join("junction-target"), folder.join("junction"));
    fs::create_dir(&target).ok()?;
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&target)
        .output()
        .is_ok_and(|output| output.status.success());
    Some(made)
}

/// Whether a directory junction can be made in `folder`: not applicable off
/// Windows.
#[cfg(not(windows))]
const fn junction_possible(_folder: &Path) -> Option<bool> {
    None
}

impl Library {
    /// Probe the Project folder `parent` against the registered locations
    /// `sources` (PREP-FR-23), as the user sets a Project's folder. The
    /// caller turns the report into a preselection with
    /// [`LinkProbe::recommend`].
    ///
    /// # Errors
    /// `NotFound` for an unknown location, the OS error when `parent` can't
    /// hold a file, and the catalog's read failures.
    pub async fn probe_project_links(
        &self,
        parent: &NativePath,
        sources: &[Uuid],
    ) -> Result<LinkProbe, LibraryError> {
        let parent = parent.to_path_buf()?;
        let mut locations = Vec::with_capacity(sources.len());
        for id in sources {
            locations.push(self.catalog().location(*id).await?);
        }
        blocking(move || probe(&parent, &locations)).await
    }
}

impl Library {
    /// The Link or Copy preselection for the folder `parent` the user is
    /// picking (PREP-FR-23). The probe writes a temporary folder inside
    /// `parent`, so the Project folder guard runs first and a refused parent
    /// is never written to. `project` names the Project whose sources the
    /// folder is compared with; `None` (New Project) compares with none.
    ///
    /// # Errors
    /// `InvalidField` naming `parent` when the guard refuses it; otherwise as
    /// [`Self::probe_project_links`].
    pub async fn project_link_recommendation(
        &self,
        project: Option<Uuid>,
        parent: &NativePath,
        siril: bool,
    ) -> Result<LinkRecommendation, LibraryError> {
        self.check_project_parent(parent).await?;
        let sources = match project {
            Some(id) => self.catalog().project_source_location_ids(id).await?,
            None => Vec::new(),
        };
        Ok(self.probe_project_links(parent, &sources).await?.recommend(siril))
    }

    /// The raw probe of the Project folder `parent` for Settings > Developer
    /// mode (PREP-AC-48): what a symlink, a junction and a hard link could do
    /// there, as reported only. The guard runs first, as for the
    /// recommendation, and no source is compared.
    ///
    /// # Errors
    /// As [`Self::project_link_recommendation`].
    pub async fn project_link_report(
        &self,
        parent: &NativePath,
    ) -> Result<LinkProbe, LibraryError> {
        self.check_project_parent(parent).await?;
        self.probe_project_links(parent, &[]).await
    }
}

#[cfg(test)]
mod tests;
