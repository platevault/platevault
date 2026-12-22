// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Library {
    // ── Settle checks ────────────────────────────────────────────────────────

    /// List the source and run the settle checks: every file not proven
    /// unchanged by its recorded evidence is observed twice at least
    /// `settle_interval` apart, and reviewed only when both observations agree.
    /// The pass counts the files it may hash before it hashes any, and
    /// tags each digest it reads with availability epoch `epoch`; a file
    /// whose evidence was read under another epoch is read again unless its
    /// stats and its change time are as read (STO-IMP-FR-06, plan task 5).
    ///
    /// A file read that fails may be the source going away: the source at
    /// `path` is looked at then and there, so a loss it finds is recorded and
    /// the pass ends in another epoch than it started in.
    pub(super) async fn settle_source(
        &self,
        path: &NativePath,
        root: &Path,
        import_id: Option<Uuid>,
        epoch: u64,
        mut items: Vec<ImportItemRecord>,
        check: ImportCheck,
    ) -> Result<Vec<ImportItemRecord>, LibraryError> {
        let listing = root.to_path_buf();
        if let Some(hook) = check.before_listing {
            hook(root);
        }
        let listed = blocking(move || list_frames(&listing)).await?;
        let present: HashSet<NativePath> = listed
            .iter()
            .map(|(relative, _)| NativePath::from_path(&root.join(relative)))
            .collect();
        add_listed(&mut items, root, &listed, None)?;
        let started = Instant::now();
        let mut returning = HashMap::new();
        let (mut read, mut second) = (Vec::new(), Vec::new());
        for (index, record) in items.iter_mut().enumerate() {
            // A file added from another folder is not in this listing; its
            // own probe finds it missing.
            let elsewhere =
                record.item.source_path.to_path_buf().is_ok_and(|path| !path.starts_with(root));
            if !elsewhere && !present.contains(&record.item.source_path) {
                forget_evidence(record);
                record.item.block = Some(ImportBlock::SourceMissing);
                continue;
            }
            match first_check(record, &check, epoch, &mut returning).await? {
                FirstCheck::Skip => {}
                FirstCheck::Failed => {
                    self.source_epoch(path).await?;
                }
                FirstCheck::Read => read.push(index),
                FirstCheck::Settle => second.push(index),
            }
        }
        let total_bytes =
            read.iter().chain(&second).map(|&index| items[index].item.size_bytes).sum();
        let mut pass = HashPass {
            root,
            import_id,
            epoch,
            check,
            hashed: 0,
            total: u32::try_from(read.len() + second.len()).unwrap_or(u32::MAX),
            hashed_bytes: 0,
            total_bytes,
            returning,
            failed: false,
        };
        for index in read {
            self.capture(&mut items[index], &mut pass).await?;
            self.look_after_failure(path, &mut pass).await?;
        }
        if !second.is_empty() {
            if let Some(hook) = check.between_checks {
                hook(root);
            }
            tokio::time::sleep(check.settle_interval.saturating_sub(started.elapsed())).await;
        }
        for index in second {
            self.second_check(&mut items[index], &mut pass).await?;
            self.look_after_failure(path, &mut pass).await?;
        }
        Ok(items)
    }

    /// Look at the source after a failed file read of `pass`
    /// (STO-IMP-FR-06): a loss found is recorded now, not at the pass's end.
    pub(super) async fn look_after_failure(
        &self,
        path: &NativePath,
        pass: &mut HashPass<'_>,
    ) -> Result<(), LibraryError> {
        if std::mem::take(&mut pass.failed) {
            self.source_epoch(path).await?;
        }
        Ok(())
    }

    pub(super) async fn second_check(
        &self,
        record: &mut ImportItemRecord,
        pass: &mut HashPass<'_>,
    ) -> Result<(), LibraryError> {
        let Some((observed, _)) = probe(record, &pass.check).await? else {
            pass.failed = true;
            return Ok(());
        };
        let held = record
            .observation
            .as_ref()
            .is_some_and(|previous| same_observation(&previous.fingerprint, &observed));
        if held {
            self.capture(record, pass).await
        } else {
            record.observation =
                Some(SettleObservation { fingerprint: observed, checked_at_ms: now_ms() });
            Ok(())
        }
    }

    /// Review a settled file (fingerprint and SHA-256 through custody) and
    /// read its header; any change while it was read leaves it settling.
    pub(super) async fn capture(
        &self,
        record: &mut ImportItemRecord,
        pass: &mut HashPass<'_>,
    ) -> Result<(), LibraryError> {
        let stamped = record.item.source_path.to_path_buf()?;
        let check = pass.check;
        let before = blocking(move || Ok(check.change_time(&stamped))).await?;
        let evidence = match self.review_storage_entry(record.item.source_path.clone()).await {
            Ok(evidence) => evidence,
            Err(error) => {
                intake_failure(record, &error);
                pass.failed = true;
                return Ok(());
            }
        };
        if evidence.kind != EntryKind::File {
            record.item.block =
                Some(ImportBlock::Unreadable { detail: "not a regular file".into() });
            return Ok(());
        }
        let settled = record
            .observation
            .as_ref()
            .is_some_and(|previous| same_observation(&previous.fingerprint, &evidence.fingerprint));
        if !settled {
            record.observation = Some(SettleObservation {
                fingerprint: evidence.fingerprint,
                checked_at_ms: now_ms(),
            });
            return Ok(());
        }
        let path = record.item.source_path.to_path_buf()?;
        let header = blocking(move || {
            let header = read_header(&path);
            let after = inventory::probe_fingerprint(&path);
            Ok((header, after, check.change_time(&path)))
        })
        .await?;
        let (header, after, changed) = header;
        match after {
            // A write while it was read moves the change time even when it
            // keeps the size and mtime: the file settles again (R16).
            Ok(after) if same_observation(&after, &evidence.fingerprint) && changed == before => {}
            Ok(after) => {
                record.observation =
                    Some(SettleObservation { fingerprint: after, checked_at_ms: now_ms() });
                return Ok(());
            }
            Err(error) => {
                intake_failure(record, &error);
                pass.failed = true;
                return Ok(());
            }
        }
        let metadata = match header {
            Ok(metadata) => metadata,
            Err(detail) => {
                record.item.block = Some(ImportBlock::Unreadable { detail });
                return Ok(());
            }
        };
        record.item.size_bytes = evidence.fingerprint.size_bytes;
        record.item.sha256.clone_from(&evidence.sha256);
        record.item.image_type.clone_from(&metadata.image_type);
        record.item.classification = classify(&metadata, &record.item.relative_path);
        record.item.block = None;
        record.evidence = Some(evidence);
        record.metadata = Some(metadata);
        record.read_epoch = Some(pass.epoch);
        record.change_ns = record
            .evidence
            .as_ref()
            .and_then(|evidence| kept_change_time(&evidence.fingerprint, before));
        if let Some((digest, camera)) = pass.returning.remove(&record.item.seq) {
            if digest == record.item.sha256 {
                record.item.camera_choice = camera;
            }
        }
        pass.hashed += 1;
        pass.hashed_bytes += record.item.size_bytes;
        let _ = self.import_hashing.send(ImportHashProgress {
            import_id: pass.import_id,
            path: record.item.source_path.clone(),
            hashed: pass.hashed,
            total: pass.total,
            hashed_bytes: pass.hashed_bytes,
            total_bytes: pass.total_bytes,
        });
        if let Some(hook) = pass.check.after_hash {
            hook(pass.root);
        }
        Ok(())
    }
}
