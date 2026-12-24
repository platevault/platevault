// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// Everything one confirmation reads, shared with its blocking file steps.
pub(super) struct Attempt<P> {
    pub(super) review: AdoptionReview,
    /// Unregistered verified copies earlier operations left at this review's
    /// destination: what an occupant is recognised against.
    pub(super) leftovers: Vec<LeftoverCopy>,
    pub(super) source: SourceRoot,
    pub(super) source_relative: PathBuf,
    pub(super) target: SourceRoot,
    pub(super) relative: PathBuf,
    pub(super) probe: P,
}

/// How a confirmation starts: a fresh copy, or a resume from an installed copy
/// that still holds the recorded identity and digest.
pub(super) enum Start {
    Fresh { stale: Option<CreatedFile> },
    Resume { installed: CreatedFile, observed: ObservationFingerprint },
}

pub(super) enum Copied {
    Installed(Box<(CreatedFile, ObservationFingerprint)>),
    Failed(Box<AdoptionOperation>),
}

pub(super) fn failed(operation: AdoptionOperation) -> Copied {
    Copied::Failed(Box::new(operation))
}

impl<P: SourceProbe> Attempt<P> {
    /// Reads only: the destination folder is proven, and an entry at the
    /// destination is resumable only as the recorded installed copy.
    pub(super) fn start(
        &self,
        installed: Option<CreatedFile>,
        stale: Option<CreatedFile>,
    ) -> Result<Start> {
        verify_online(&self.target, &self.probe)?;
        Folder::of(&self.target, &self.relative)?;
        let target = self.target.path.join(&self.relative);
        if !contained_write::entry_exists(&target)? {
            return Ok(Start::Fresh { stale });
        }
        let Some(installed) = installed else {
            return Err(own_copy_refusal(
                &self.target,
                &self.relative,
                &self.probe,
                &self.leftovers,
            )
            .unwrap_or_else(|| contained_write::occupied(&target)));
        };
        let observed = self.probe.fingerprint(&target)?;
        if !observed.identity.is_recorded(&installed.identity) {
            return Err(scoped(
                LibraryError::IdentityConflict(
                    "the destination holds another file than the recorded installed copy; \
                     nothing is replaced"
                        .into(),
                ),
                NativePath::from_path(&target),
                None,
            ));
        }
        let sha256 = contained_write::rehash_installed(
            &self.target,
            &self.relative,
            &installed,
            &observed,
            &self.probe,
        )?;
        if sha256 != self.review.source.sha256 {
            return Err(scoped(
                LibraryError::IdentityConflict(
                    "the installed copy no longer hashes to the reviewed SHA-256; it is left in \
                     place"
                        .into(),
                ),
                NativePath::from_path(&target),
                None,
            ));
        }
        Ok(Start::Resume { installed, observed })
    }

    /// The destination re-read equals the review digest.
    pub(super) fn verify_installed(
        &self,
        installed: &CreatedFile,
        observed: &ObservationFingerprint,
    ) -> Result<()> {
        let reviewed = &self.review.source;
        let sha256 = contained_write::rehash_installed(
            &self.target,
            &self.relative,
            installed,
            observed,
            &self.probe,
        )?;
        if sha256 != reviewed.sha256 {
            return Err(scoped(
                LibraryError::IdentityConflict(
                    "the installed copy does not hash to the reviewed SHA-256".into(),
                ),
                self.target.source(&self.relative),
                None,
            ));
        }
        Ok(())
    }

    /// The source re-hash equals the review digest.
    pub(super) fn verify_source(&self) -> Result<()> {
        let reviewed = &self.review.source;
        self.source.verify(&self.probe)?;
        let source = current_digest(
            &self.source,
            &self.source_relative,
            &reviewed.fingerprint,
            &self.probe,
        )?;
        if source != reviewed.sha256 {
            return Err(scoped(
                LibraryError::IdentityConflict(
                    "the source no longer hashes to the reviewed SHA-256".into(),
                ),
                self.source.source(&self.source_relative),
                None,
            ));
        }
        self.source.verify(&self.probe)
    }

    /// Immediately before registration the source must still be the reviewed
    /// file: its recorded identity on the opened handle, with the reviewed size
    /// and nanosecond mtime (D05). Hashes nothing; [`Self::verify`] hashed it.
    pub(super) fn require_source_unchanged(&self) -> Result<()> {
        require_unchanged_contained(
            &self.source,
            &self.source_relative,
            &self.review.source.fingerprint,
        )
    }
}

/// Remove a temporary file this attempt holds; a removal failure leaves it
/// named in the operation record.
pub(super) async fn discard(temporary: Temporary) {
    blocking(move || contained_write::discard(temporary)).await.ok();
}

/// A destination must be an Active, online Calibration location.
pub(super) fn require_destination(location: &Location) -> Result<()> {
    let refuse = |error: LibraryError| scoped(error, location.path.clone(), Some(location.id));
    if location.role != LocationRole::Calibration {
        return Err(refuse(LibraryError::InvalidInput(format!(
            "location {:?} is a {} location; masters are adopted into a Calibration location",
            location.name,
            to_text(&location.role)?
        ))));
    }
    require_active(location, "an adoption destination")?;
    if location.availability != Availability::Available {
        return Err(refuse(LibraryError::SourceUnavailable(format!(
            "Calibration location {:?} is {}; adopt into an online location",
            location.name,
            to_text(&location.availability)?
        ))));
    }
    Ok(())
}

/// The destination root must still be the registered, reachable folder.
pub(super) fn verify_online<P: SourceProbe>(root: &SourceRoot, probe: &P) -> Result<()> {
    root.verify(probe).map_err(|error| {
        if error.code() == LibraryErrorCode::IdentityConflict {
            return error;
        }
        scoped(
            LibraryError::SourceUnavailable(format!(
                "Calibration location {:?} is offline: {error}",
                root.location.name
            )),
            root.location.path.clone(),
            Some(root.location.id),
        )
    })
}
