// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// PRJ-AC-30 (D-W43, D-W74, D-W80): four frames with byte-identical extra
/// copies. F1 has one in a Results location. F2, F3 and F4 have one in
/// Captures-B, registered later; F3's B copy is the source of a link in the
/// View of another open Project, F4's the source of a link in the kept View
/// of an Archived Project: only an open Project's View protects a copy. That
/// Project, Veil, holds F4's session and a second session of its own that
/// the Archive moves, so Veil reads Archived while its kept View still
/// links F4's B copy.
///
/// The Trash step offers the Results copy of F1 and the B copies of F2 and
/// F4, each naming the kept A copy, and lists F3's B copy as not selectable;
/// every frame keeps its record, quality and memberships.
#[tokio::test]
#[allow(clippy::too_many_lines, reason = "one scenario: five Projects and a Trash step")]
async fn duplicate_copies_are_offered_but_one_an_open_view_links_is_not_selectable() {
    let world = catalogued(ViewMode::Symlinks).await;
    let (f1, f2, f3, f4) = (HA[0], HA_GAIN_0, OIII[0], HA[1]);
    let spare = "2026-10-15/Ha_001.fits";
    world
        .add_lights(&[(
            spare.into(),
            meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-15"),
            apply_support::frame(spare, false, &["IMAGETYP= 'LIGHT   '", "FILTER  = 'Ha      '"]),
        )])
        .await;
    let (b, b_root) =
        copy_location(&world, "Captures-B", LocationRole::Captures, &[f2, f3, f4]).await;
    let (_, results_root) = copy_location(&world, "Results", LocationRole::Captures, &[f1]).await;
    world.hold(HA[0]).await;
    world.hold(OIII[0]).await;
    world.hold(HA_GAIN_0).await;
    let open = other_project_in(&world, "Sadr region", f3, ViewMode::Symlinks).await;
    repoint_to_copy(&open, &b, f3).await;
    let archived = other_project_in(&world, "Veil", f4, ViewMode::Symlinks).await;
    repoint_to_copy(&archived, &b, f4).await;
    // Veil's second session, which no other Project holds: the Archive moves
    // that one and leaves F4's session, which the open Project holds, in place.
    let ngc = world.catalog().project(world.project).await.unwrap().subjects[0].target_id;
    let veil_own = confirmed(&world, spare, ngc).await;
    add_to(&world, archived.project, &[veil_own.id]).await;
    archived.apply().await;
    archive_selecting(&archived, |offer| offer.kept_by.is_empty()).await;
    let veil = world.library.wrap_up_status(archived.project).await.unwrap();
    assert_eq!(veil.lifecycle, ProjectLifecycle::Archived, "Veil reads Archived, not Closed");
    let b_copy_f4 = b_root.join(f4);
    let kept_links: Vec<PathBuf> = files_below(&archived.parent.join("Veil"))
        .into_iter()
        .filter(|path| {
            // Windows spells a link target with `\` and maybe a `\\?\` prefix.
            let plain = |path: &Path| {
                path.to_string_lossy().replace('\\', "/").trim_start_matches("//?/").to_owned()
            };
            fs::read_link(path).is_ok_and(|target| plain(&target) == plain(&b_copy_f4))
        })
        .collect();
    assert_eq!(kept_links.len(), 1, "Veil's kept View links F4's B copy: {kept_links:#?}");
    assert!(kept_links[0].exists(), "and that link resolves");
    world.apply().await;
    past_clean_up(&world).await;
    let trash = bin(&world);
    let holders = [world.project, open.project, archived.project];
    let copies = [
        copy_ids(&world, f1).await,
        copy_ids(&world, f2).await,
        copy_ids(&world, f3).await,
        copy_ids(&world, f4).await,
    ];
    let before = [
        frame_record(&world, f1, &holders, &copies[0]).await,
        frame_record(&world, f2, &holders, &copies[1]).await,
        frame_record(&world, f3, &holders, &copies[2]).await,
        frame_record(&world, f4, &holders, &copies[3]).await,
    ];
    let held_by = |record: &FrameRecord| {
        holders.iter().filter(|holder| record.memberships.contains(holder)).count()
    };
    assert_eq!(
        before.iter().map(held_by).collect::<Vec<_>>(),
        [2, 1, 2, 2],
        "F1 and F4 share a session Veil holds, F3 is also held by the open Project: {before:#?}"
    );
    assert!(before[2].memberships.contains(&open.project), "{before:#?}");
    assert!(before[3].memberships.contains(&archived.project), "{before:#?}");

    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();

    let duplicates = group(&review, TrashGroup::DuplicateCopies);
    let extra = |root: &Path, light: &str| NativePath::from_path(&root.join(light));
    let mut offered: Vec<(NativePath, Option<NativePath>)> =
        duplicates.items.iter().map(|item| (item.files[0].clone(), item.kept.clone())).collect();
    offered.sort_by_key(|(path, _)| path.display());
    let mut expected = vec![
        (extra(&results_root, f1), Some(NativePath::from_path(&world.light(f1)))),
        (extra(&b_root, f2), Some(NativePath::from_path(&world.light(f2)))),
        (extra(&b_root, f4), Some(NativePath::from_path(&world.light(f4)))),
    ];
    expected.sort_by_key(|(path, _)| path.display());
    assert_eq!(
        offered, expected,
        "3 duplicate copies, each naming its kept A copy: {duplicates:#?}"
    );
    let size: u64 = expected
        .iter()
        .map(|(path, _)| fs::metadata(path.to_path_buf().unwrap()).unwrap().len())
        .sum();
    assert_eq!(duplicates.size_bytes, size, "{duplicates:#?}");
    let [refusal] = duplicates.refused.as_slice() else { panic!("{duplicates:#?}") };
    assert_eq!(refusal.path, extra(&b_root, f3), "F3's B copy is not selectable");
    assert_eq!(refusal.reason.code, ReasonCode::InProjectView, "{refusal:#?}");
    assert!(refusal.reason.detail.contains("Sadr region"), "{refusal:#?}");
    assert!(!refusal.reason.detail.contains("Veil"), "{refusal:#?}");

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::DuplicateCopies],
    };
    let report = world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();
    assert_eq!(report.moved.len(), 3, "{report:#?}");
    assert!(report.refused.is_empty(), "{report:#?}");
    assert!(extra(&b_root, f3).to_path_buf().unwrap().exists(), "F3's B copy stays");
    let after = [
        frame_record(&world, f1, &holders, &copies[0]).await,
        frame_record(&world, f2, &holders, &copies[1]).await,
        frame_record(&world, f3, &holders, &copies[2]).await,
        frame_record(&world, f4, &holders, &copies[3]).await,
    ];
    for (index, (before, after)) in before.iter().zip(&after).enumerate() {
        let one_fewer = usize::from(index != 2);
        assert_eq!(after.quality, before.quality, "F{} keeps its quality", index + 1);
        assert_eq!(after.memberships, before.memberships, "F{} keeps its memberships", index + 1);
        assert_eq!(after.available, before.available - one_fewer, "F{}: {after:#?}", index + 1);
    }
}
