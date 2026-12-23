//! The review of a trash step: which rows the OS Trash keeps, and its digest.

#[allow(clippy::wildcard_imports)]
use super::*;

/// The review as the user sees it: of each row's planned items, those whose
/// copies the OS Trash keeps are offered, the rest are refused by name. Its
/// digest holds, per row, every planned item's hash ([`row_hash`]), which
/// of them it offered, and a binding hash over both ([`binding`]), so
/// execution journals exactly the offered items and each on its own check.
pub(super) fn review(plan: &Plan, trash: &dyn OsTrash) -> Result<TrashReview, LibraryError> {
    let mut groups = Vec::new();
    let mut digest = Vec::new();
    for group in TrashGroup::ORDER {
        let rows = plan.rows.get(&group).map_or(&[][..], Vec::as_slice);
        let mut refused = plan.refused.get(&group).cloned().unwrap_or_default();
        let mut offer = Offer { hashes: Vec::new(), mask: vec![0_u8; rows.len().div_ceil(8)] };
        let mut offered_rows = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            let paths = match (group, &plan.processing) {
                (TrashGroup::ProcessingFiles, Some(processing)) => row
                    .candidate
                    .files
                    .first()
                    .and_then(|file| file.to_path_buf().ok())
                    .and_then(|file| file.strip_prefix(processing).ok().map(NativePath::from_path))
                    .into_iter()
                    .collect(),
                _ => row.candidate.files.clone(),
            };
            let copies = match group {
                TrashGroup::ProcessingFiles => row.candidate.files.first().into_iter().collect(),
                _ => row.candidate.files.iter().collect::<Vec<_>>(),
            }
            .into_iter()
            .map(|file| copy_hash(row, file).unwrap_or_default())
            .collect();
            let assets = match group {
                TrashGroup::ProcessingFiles => Vec::new(),
                _ => row
                    .candidate
                    .files
                    .iter()
                    .filter_map(|file| {
                        row.items.iter().find(|item| &item.draft.source.path == file)?.asset_id
                    })
                    .collect(),
            };
            let tag = TokenTag { id: row.candidate.id, paths, copies, assets };
            offer.hashes.push(token(&row_hash(group, row)?, &tag)?);
            if let Some((path, reason)) = unsupported(row, trash) {
                refused.push(TrashRefusal { id: row.candidate.id, path, reason });
            } else {
                offer.mask[index / 8] |= 1 << (index % 8);
                offered_rows.push(row);
            }
        }
        digest.push(format!(
            "{}:{}:{}",
            offer.binding(group)?,
            hex::encode(&offer.mask),
            offer.hashes.join(",")
        ));
        groups.push(TrashGroupOffer {
            group,
            size_bytes: reclaim(
                offered_rows.iter().flat_map(|row| row.items.iter().map(|item| &item.draft.source)),
            ),
            items: offered_rows.iter().map(|row| row.candidate.clone()).collect(),
            refused,
            preselected: false,
        });
    }
    Ok(TrashReview {
        project_id: plan.project_id,
        desired_revision: plan.desired_revision,
        digest: digest.join("."),
        groups,
        protected_masters: plan.protected_masters.clone(),
    })
}

/// The first copy of `row` the OS Trash would not keep, with why.
pub(super) fn unsupported(row: &Planned, trash: &dyn OsTrash) -> Option<(NativePath, ItemReason)> {
    row.items.iter().find_map(|item| {
        let source = &item.draft.source;
        let path = source.path.to_path_buf().ok()?;
        match trash.support(&path, source.fingerprint.size_bytes) {
            TrashSupport::Supported => None,
            TrashSupport::Unsupported { reason, detail } => Some((
                source.path.clone(),
                ItemReason::new(ReasonCode::TrashUnsupported, format!("{detail} ({reason:?})")),
            )),
        }
    })
}

/// What the user's consent to one planned item covers: its candidate (the
/// item id, files and kept path) with the source and every kept copy each
/// move relies on (a `Processing/` file rewritten whatever its size, or a
/// kept copy whose recorded identity was refreshed, stales it). Not the
/// reclaim estimate, nor what the OS Trash supports: that is asked again at
/// each move. No other item's changes, offered or not, stale it.
pub(super) fn row_hash(group: TrashGroup, row: &Planned) -> Result<String, LibraryError> {
    let candidate = TrashCandidate { size_bytes: 0, ..row.candidate.clone() };
    let drafts: Vec<_> = row
        .items
        .iter()
        .map(|item| (item.asset_id, &item.draft.source, &item.draft.relied_on))
        .collect();
    sha256_json(&(group, candidate, drafts))
}

pub(super) fn sha256_json(value: &impl serde::Serialize) -> Result<String, LibraryError> {
    let encoded = serde_json::to_vec(value)
        .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))?;
    Ok(hex::encode(Sha256::digest(encoded)))
}

/// One row of a review digest: every planned item's [`row_hash`] in review
/// order and which of them the review offered.
pub(super) struct Offer {
    pub(super) hashes: Vec<String>,
    pub(super) mask: Vec<u8>,
}

impl Offer {
    /// The hash binding the ordered (item hash, offered) list, so a damaged
    /// mask or item list fails the check.
    pub(super) fn binding(&self, group: TrashGroup) -> Result<String, LibraryError> {
        let rows: Vec<(&str, bool)> = self
            .hashes
            .iter()
            .enumerate()
            .map(|(index, hash)| (hash.as_str(), self.offered(index)))
            .collect();
        sha256_json(&(group, rows))
    }

    /// Whether the review offered item `index`.
    pub(super) fn offered(&self, index: usize) -> bool {
        self.mask.get(index / 8).is_some_and(|byte| byte & (1 << (index % 8)) != 0)
    }

    /// The hashes of the items the review offered, in review order.
    pub(super) fn approved(&self) -> impl Iterator<Item = &str> {
        self.hashes
            .iter()
            .enumerate()
            .filter(|(index, _)| self.offered(*index))
            .map(|(_, hash)| hash.as_str())
    }
}

/// A review digest's rows, each checked against its binding hash; `None`
/// for a digest no review of this step wrote, or one damaged since.
pub(super) fn parse_digest(digest: &str) -> Option<BTreeMap<TrashGroup, Offer>> {
    let parts: Vec<&str> = digest.split('.').collect();
    if parts.len() != TrashGroup::ORDER.len() {
        return None;
    }
    TrashGroup::ORDER
        .into_iter()
        .zip(parts)
        .map(|(group, part)| {
            let mut fields = part.split(':');
            let (binding, mask, hashes) = (fields.next()?, fields.next()?, fields.next()?);
            if fields.next().is_some() {
                return None;
            }
            let hashes: Vec<String> = if hashes.is_empty() {
                Vec::new()
            } else {
                hashes.split(',').map(str::to_owned).collect()
            };
            let offer = Offer { mask: hex::decode(mask).ok()?, hashes };
            let stray =
                (offer.hashes.len()..offer.mask.len() * 8).any(|index| offer.offered(index));
            if offer.mask.len() != offer.hashes.len().div_ceil(8) || stray {
                return None;
            }
            (offer.binding(group).ok()? == binding).then_some((group, offer))
        })
        .collect()
}
