// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The swap, ported from `tauri-plugin-updater` 2.13.3's tests
//! (`replace_bundle_*`, `swap_bundle_*`, `privileged_install_*`,
//! `keep*_backup_*`), with the ownership step this port adds and the
//! privileged install's own checks (astro-plan-ryj83).

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
use flate2::write::GzEncoder;
#[cfg(target_os = "macos")]
use flate2::Compression;

use super::{
    entry_id, exchange, failed_swap, keep_backup_if_not_restored, move_aside, replace,
    staging_dir_among, swap, InstallWording, KeepAside, LaunchedBundle,
};
use crate::update::UpdateError;

/// Where the tests keep what must not be deleted: next to the app, or
/// else in `fallback_dir`, named for [`InstallWording::TEST_SET_ASIDE`].
fn aside(fallback_dir: Option<&Path>) -> KeepAside<'_> {
    KeepAside { set_aside: InstallWording::TEST_SET_ASIDE, fallback_dir }
}

/// Where the tests keep what came out of `App.app`'s place, named as set
/// aside whether it is the previous app or another bundle
/// (astro-plan-rx07l).
const KEPT_APP: &str = "App (set aside).app";

/// A bundle directory at `path` holding a `version` file.
fn bundle(path: &Path, version: &str) {
    fs::create_dir(path).expect("bundle");
    fs::write(path.join("version"), version).expect("version");
}

fn version(path: &Path) -> String {
    fs::read_to_string(path.join("version")).expect("version")
}

/// `app` as a `.app.tar.gz` holding it as `name`.
#[cfg(target_os = "macos")]
fn archive_of(app: &Path, name: &str) -> Vec<u8> {
    let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    builder.append_dir_all(name, app).expect("archive the bundle");
    builder.into_inner().expect("tar").finish().expect("gzip")
}

/// The bundle at `path`, as launched now.
fn launched(path: &Path) -> LaunchedBundle {
    LaunchedBundle::at(path.to_path_buf()).expect("launch")
}

/// Moves the app at `installed` away to `moved-away.app` and puts
/// another bundle, `foreign`, at its name, as a user who drags another
/// copy into the folder does.
#[cfg(target_os = "macos")]
fn replace_installed(dir: &Path, installed: &Path) {
    fs::rename(installed, dir.join("moved-away.app")).expect("move the app away");
    bundle(installed, "foreign");
}

#[cfg(target_os = "macos")]
fn owner(path: &Path) -> (u32, u32) {
    let metadata = fs::symlink_metadata(path).expect("metadata");
    (metadata.uid(), metadata.gid())
}

/// Whether `path` is on APFS, the file system macOS can exchange on.
#[cfg(target_os = "macos")]
fn is_apfs(path: &Path) -> bool {
    let stat = rustix::fs::statfs(path).expect("statfs");
    let name: Vec<u8> = stat
        .f_fstypename
        .iter()
        .take_while(|&&byte| byte != 0)
        .map(|&byte| u8::try_from(byte).unwrap_or(b'?'))
        .collect();
    name == b"apfs"
}

/// The launched bundle is the `.app` directory three levels above the
/// running executable.
#[test]
fn the_launched_bundle_is_the_app_holding_the_executable() {
    let dir = tempfile::tempdir().expect("tempdir");
    let app = dir.path().join("X.app");
    fs::create_dir_all(app.join("Contents/MacOS")).expect("bundle dirs");
    let executable = app.join("Contents/MacOS/x");
    fs::write(&executable, "").expect("executable");
    let entry = fs::symlink_metadata(&app).expect("metadata");

    let launched = LaunchedBundle::holding(&executable).expect("launched bundle");

    assert_eq!(launched.path, app);
    assert_eq!(launched.id, (entry.dev(), entry.ino()));
}

/// The launched app's folder replaced by a file reads as a replaced app,
/// as an empty path does, not as an error reading the file system.
#[test]
fn a_launched_app_whose_folder_became_a_file_is_replaced() {
    let dir = tempfile::tempdir().expect("tempdir");
    let folder = dir.path().join("Applications");
    fs::create_dir(&folder).expect("folder");
    let installed = folder.join("App.app");
    bundle(&installed, "old");
    let launched = launched(&installed);
    fs::rename(&folder, dir.path().join("Moved")).expect("move the folder");
    fs::write(&folder, "a file").expect("a file in its place");

    let error = launched.check_in_place().expect_err("replaced");

    assert!(matches!(error, UpdateError::AppReplaced { .. }), "{error}");
}

#[test]
fn replace_moves_the_update_into_place() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (installed, update, backup) =
        (dir.path().join("App.app"), dir.path().join("update"), dir.path().join("backup"));
    bundle(&installed, "old");
    bundle(&update, "new");

    replace(&installed, &update, &backup).expect("replace");

    assert_eq!(version(&installed), "new");
    assert_eq!(version(&backup), "old");
    assert!(!update.exists());
}

#[test]
fn replace_puts_the_installed_bundle_back_when_the_move_fails() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (installed, backup) = (dir.path().join("App.app"), dir.path().join("backup"));
    bundle(&installed, "old");

    let error = replace(&installed, &dir.path().join("missing"), &backup);

    assert!(matches!(&error, Err(error) if error.kind() == io::ErrorKind::NotFound), "{error:?}");
    assert_eq!(version(&installed), "old");
    assert!(!backup.exists());
}

#[test]
fn a_missing_update_leaves_the_installed_app_intact() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (installed, backup) = (dir.path().join("App.app"), dir.path().join("backup"));
    bundle(&installed, "old");

    let error = swap(&installed, &dir.path().join("missing"), &backup);

    assert!(matches!(&error, Err(error) if error.kind() == io::ErrorKind::NotFound), "{error:?}");
    assert_eq!(version(&installed), "old");
    assert!(!backup.exists());
}

/// The update vanished from staging while the launched app stayed put:
/// the swap restores that app, so the failure is not a replaced app.
#[test]
fn a_missing_update_is_an_io_error_not_a_replaced_app() {
    let dir = tempfile::tempdir().expect("tempdir");
    let installed = dir.path().join("App.app");
    bundle(&installed, "old");
    let launched = launched(&installed);
    let staging = tempfile::tempdir_in(dir.path()).expect("staging");
    let update = staging.path().join("App.app");
    bundle(&update, "new");
    let update_id = entry_id(&update).expect("update");
    let backup = staging.path().join("previous.app");
    fs::remove_dir_all(&update).expect("the update vanishes");

    let swapped = swap(&installed, &update, &backup).expect_err("no update to swap in");
    let error =
        failed_swap(&launched, staging, [&update, &backup], update_id, swapped.into(), aside(None));

    assert!(
        matches!(&error, UpdateError::Io(error) if error.kind() == io::ErrorKind::NotFound),
        "{error:?}"
    );
    assert_eq!(version(&installed), "old");
    assert!(!dir.path().join(KEPT_APP).exists());
}

/// A temp dir on a file system without the exchange proves nothing here,
/// but on APFS it has to work: the install would otherwise always fall
/// back to two moves.
#[cfg(target_os = "macos")]
#[test]
fn the_exchange_swaps_the_two_bundles_in_place() {
    let dir = tempfile::tempdir().expect("tempdir");
    if !is_apfs(dir.path()) {
        return;
    }
    let (installed, update) = (dir.path().join("App.app"), dir.path().join("update"));
    bundle(&installed, "old");
    bundle(&update, "new");

    exchange(&installed, &update).expect("exchange");

    assert_eq!(version(&installed), "new");
    assert_eq!(version(&update), "old");
}

#[test]
fn the_swap_installs_the_update_and_keeps_the_previous_app_in_staging() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (installed, update) = (dir.path().join("App.app"), dir.path().join("update"));
    bundle(&installed, "old");
    bundle(&update, "new");
    let backup = dir.path().join("backup");

    swap(&installed, &update, &backup).expect("swap");

    assert_eq!(version(&installed), "new");
    let previous = if exchange_supported(dir.path()) { update } else { backup };
    assert_eq!(version(&previous), "old", "the previous app waits in the staging dir");
}

fn exchange_supported(dir: &Path) -> bool {
    let (a, b) = (dir.join("probe-a"), dir.join("probe-b"));
    fs::create_dir(&a).expect("probe");
    fs::create_dir(&b).expect("probe");
    let supported = exchange(&a, &b).is_ok();
    fs::remove_dir(&a).expect("probe");
    fs::remove_dir(&b).expect("probe");
    supported
}

#[test]
fn the_staging_dir_is_on_the_installed_apps_volume() {
    let dir = tempfile::tempdir().expect("tempdir");
    let installed = dir.path().join("App.app");
    bundle(&installed, "old");

    // `/dev` is its own file system, so it is passed over.
    let staging = staging_dir_among(&installed, [PathBuf::from("/dev"), dir.path().to_path_buf()])
        .expect("staging dir");

    assert_eq!(staging.path().parent(), Some(dir.path()));
    assert_eq!(
        fs::metadata(staging.path()).expect("staging").dev(),
        fs::metadata(&installed).expect("installed").dev()
    );
}

#[test]
fn no_staging_dir_off_the_installed_apps_volume() {
    let dir = tempfile::tempdir().expect("tempdir");
    let installed = dir.path().join("App.app");
    bundle(&installed, "old");

    let error = staging_dir_among(&installed, [PathBuf::from("/dev")]).expect_err("no dir");

    assert!(matches!(error, crate::update::UpdateError::Install(_)), "{error}");
}

/// The privileged install's tests run its root script as this user,
/// through `sh` and through `osascript` minus `with administrator
/// privileges`, so no prompt appears. What they cannot show is root's own
/// view: the ownership change and the authorization dialog.
#[cfg(target_os = "macos")]
mod privileged {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use sha2::{Digest as _, Sha256};

    use super::super::super::codesign::probe_bundle;
    use super::super::{
        administrator_script, applescript_string, entry_id, Identity, InstallWording,
        PrivilegedInstall, RENAME_JXA,
    };
    use super::{archive_of, bundle, owner, replace_installed, version};
    use crate::update::UpdateError;

    /// Names `sh` and `AppleScript` would both misread unquoted.
    const INSTALLED: &str = "Bob's \"App\".app";
    const UPDATE: &str = "New 'one' $(touch pwned).app";
    const AWKWARD_PROMPT: &str = "PlateVault's \"update\" \\ 0.7.0 $(touch pwned)";

    /// A directory whose name `sh` and `AppleScript` would both misread
    /// unquoted.
    fn awkward_dir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("it's \"a\" \\ $(touch pwned) `dir`\n")
            .tempdir()
            .expect("tempdir")
    }

    /// The files of a privileged install in `dir` as the user context
    /// leaves them: an installed app, and the verified archive of `update`
    /// (as `name`) in a directory of its own.
    fn stage_files(dir: &Path, update: &Path, name: &str) -> (PathBuf, PathBuf) {
        let installed = dir.join(INSTALLED);
        bundle(&installed, "old");
        let payload = dir.join("payload");
        fs::create_dir(&payload).expect("payload dir");
        let archive = payload.join("update.app.tar.gz");
        fs::write(&archive, archive_of(update, name)).expect("archive");
        (installed, archive)
    }

    /// [`PrivilegedInstall::of`] over [`stage_files`]' files, with the
    /// app pinned as `pinned`.
    fn privileged_install(
        dir: &Path,
        (installed, archive): (&Path, &Path),
        pinned: (u64, u64),
        name: &str,
        identity: &Identity,
    ) -> Result<PrivilegedInstall, UpdateError> {
        // The user context's unpacked copy only lends its name.
        let unpacked = dir.join("staging").join(name);
        let bytes = fs::read(archive).expect("archive");
        let size = u64::try_from(bytes.len()).expect("size");
        PrivilegedInstall::of(
            installed,
            pinned,
            archive,
            (size, &format!("{:x}", Sha256::digest(&bytes))),
            &unpacked,
            identity,
            InstallWording::TEST_SET_ASIDE,
        )
    }

    /// A privileged install in `dir` as the user context leaves it, with
    /// the installed app pinned as it is.
    fn stage_with(
        dir: &Path,
        update: &Path,
        name: &str,
        identity: &Identity,
    ) -> (PathBuf, PrivilegedInstall) {
        let (installed, archive) = stage_files(dir, update, name);
        let pinned = entry_id(&installed).expect("pin");
        let install = privileged_install(dir, (&installed, &archive), pinned, name, identity)
            .expect("privileged install");
        (installed, install)
    }

    /// [`stage_with`] for an unsigned update at version `new`.
    fn stage(dir: &Path) -> (PathBuf, PrivilegedInstall) {
        let source = tempfile::tempdir().expect("source");
        let update = source.path().join("update.app");
        bundle(&update, "new");
        stage_with(dir, &update, UPDATE, &Identity::AdHoc)
    }

    /// Run `command` as root would, only as this user.
    fn run(command: &str) -> Option<i32> {
        Command::new("/bin/sh").arg("-c").arg(command).status().expect("sh").code()
    }

    /// What a previous app that cannot be put back is called beside it:
    /// set aside, as anything else kept is (astro-plan-rx07l).
    const KEPT: &str = "Bob's \"App\" (set aside).app";

    /// A rename script for [`PrivilegedInstall::command_with`] that never
    /// exchanges, as on HFS+, leaves each source in `refuse` where it is,
    /// and creates a directory at each destination in `block` just before
    /// moving there, which makes that move fail. Every move it makes is
    /// [`RENAME_JXA`]'s own.
    fn moves_only(block: &[&str], refuse: &[&str]) -> String {
        let real = RENAME_JXA.replacen("function run(argv)", "function real(argv)", 1);
        format!(
            r#"{real}
function run(argv) {{
  if (argv[0] === "swap" || {refuse:?}.indexOf(argv[1]) >= 0) return;
  if ({block:?}.indexOf(argv[2]) >= 0) $.NSFileManager.defaultManager.createDirectoryAtPathWithIntermediateDirectoriesAttributesError(argv[2], false, $(), null);
  real(argv);
}}"#
        )
    }

    /// The names left in `dir`, sorted.
    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .expect("dir")
            .map(|entry| entry.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// The update is installed, and root's directory, holding the
    /// previous app, is gone with nothing run as a command.
    fn assert_installed(dir: &Path, installed: &Path) {
        assert_eq!(version(installed), "new");
        assert_eq!(entries(dir), [INSTALLED, "payload"], "only the app and the payload stay");
    }

    /// The refusal left the installed app and the directory as they were.
    fn assert_refused(dir: &Path, installed: &Path) {
        assert_eq!(version(installed), "old");
        assert_eq!(entries(dir), [INSTALLED, "payload"], "root's directory is gone");
    }

    #[test]
    fn the_root_script_quotes_every_value_and_swaps_in_the_update() {
        let dir = awkward_dir();
        let (installed, install) = stage(dir.path());

        assert_eq!(run(&install.command()), Some(0));

        assert_installed(dir.path(), &installed);
    }

    /// The script as it reaches `AppleScript`, prompt included, only
    /// without `with administrator privileges`.
    #[test]
    fn the_administrator_script_quotes_the_command_and_the_prompt() {
        let dir = awkward_dir();
        let (installed, install) = stage(dir.path());
        let script = administrator_script(&install.command(), AWKWARD_PROMPT);
        assert!(
            script.ends_with(&format!(
                " with prompt {} with administrator privileges",
                applescript_string(AWKWARD_PROMPT)
            )),
            "{script}"
        );
        let unprivileged =
            script.strip_suffix(" with administrator privileges").expect("the admin clause");

        let output = Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(unprivileged)
            .current_dir(dir.path())
            .output()
            .expect("osascript");

        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_installed(dir.path(), &installed);
    }

    /// The whole script, `with administrator privileges` and all,
    /// compiles: `osacompile` checks it without running it.
    #[test]
    fn the_administrator_script_compiles_as_written() {
        let dir = awkward_dir();
        let (_, install) = stage(dir.path());
        let compiled = tempfile::tempdir().expect("out");

        let output = Command::new("/usr/bin/osacompile")
            .arg("-e")
            .arg(administrator_script(&install.command(), AWKWARD_PROMPT))
            .arg("-o")
            .arg(compiled.path().join("install.scpt"))
            .output()
            .expect("osacompile");

        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }

    #[test]
    fn an_installed_app_that_is_a_link_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (installed, install) = stage(dir.path());
        let elsewhere = tempfile::tempdir().expect("elsewhere");
        let moved = elsewhere.path().join(INSTALLED);
        fs::rename(&installed, &moved).expect("move the app away");
        std::os::unix::fs::symlink(&moved, &installed).expect("link");

        assert_eq!(run(&install.command()), Some(1));

        assert_eq!(version(&moved), "old");
        assert!(fs::symlink_metadata(&installed).expect("link").is_symlink());
    }

    /// Root checks the designated requirement again on its own copy:
    /// a real ad-hoc signature for the identifier passes, another
    /// identifier is refused (66), and the installed app stays.
    #[test]
    fn root_checks_the_designated_requirement_on_its_own_copy() {
        let source = tempfile::tempdir().expect("source");
        let update = probe_bundle(source.path(), Some("dev.example.update"));

        let dir = tempfile::tempdir().expect("tempdir");
        let satisfied = Identity::Designated(r#"identifier "dev.example.update""#.to_owned());
        let (installed, install) = stage_with(dir.path(), &update, "Probe.app", &satisfied);
        assert!(install.command().contains(r#"requirement='identifier "dev.example.update"'"#));
        assert_eq!(run(&install.command()), Some(0));
        assert!(installed.join("Contents/MacOS/probe").exists(), "the probe is installed");

        let dir = tempfile::tempdir().expect("tempdir");
        let other = Identity::Designated(r#"identifier "dev.example.other""#.to_owned());
        let (installed, install) = stage_with(dir.path(), &update, "Probe.app", &other);
        assert_eq!(run(&install.command()), Some(66));
        assert_refused(dir.path(), &installed);
        let message = "0:1: execution error: The command exited with a non-zero status. (66)";
        assert!(matches!(
            install.failure(message),
            UpdateError::Identity(detail) if detail.contains("dev.example.other")
        ));
    }

    /// Root reads the owner off the entry it pinned, not from the user
    /// context. Run unprivileged, the `chown` can only hand the update to
    /// its own owner, which proves the step runs, not the ownership change.
    #[test]
    fn the_update_is_handed_to_the_installed_apps_owner() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (installed, install) = stage(dir.path());
        let (uid, gid) = owner(&installed);
        assert!(!install.command().contains(" owner="), "no owner from the user context");
        let script = super::super::PRIVILEGED_INSTALL;
        assert!(
            script.contains(r#"found=$(/usr/bin/stat -f '%d:%i %u:%g' -- "$name""#)
                && script.contains("owner=${found#* }"),
            "the owner comes from the stat that checks the pin"
        );
        assert!(script.contains(r#"/usr/sbin/chown -hR "$owner""#));

        assert_eq!(run(&install.command()), Some(0));

        assert_eq!(owner(&installed), (uid, gid));
        assert_installed(dir.path(), &installed);
    }

    /// A rename script that runs `before` ahead of each rename, with
    /// `installed` naming the app, and then renames as [`RENAME_JXA`]
    /// does, the exchange too unless `exchange` is false.
    fn renames_after(before: &str, exchange: bool) -> String {
        let real = RENAME_JXA.replacen("function run(argv)", "function real(argv)", 1);
        format!(
            r#"{real}
function run(argv) {{
  var installed = {INSTALLED:?};
{before}
  if (argv[0] === "swap" && !{exchange}) return;
  real(argv);
}}"#
        )
    }

    /// The other bundle is there, the app is where it was moved, and
    /// root installed nothing and left nothing behind.
    fn assert_left_as_replaced(dir: &Path, installed: &Path) {
        assert_eq!(version(installed), "foreign", "nothing replaced the other bundle");
        assert_eq!(version(&dir.join("moved-away.app")), "old");
        assert_eq!(entries(dir), [INSTALLED, "moved-away.app", "payload"]);
    }

    /// The installed name now holds another bundle, which the user
    /// dragged in while the password dialog was open. Root refuses it
    /// rather than replacing and deleting it.
    #[test]
    fn an_installed_app_replaced_before_root_runs_is_left_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (installed, install) = stage(dir.path());
        replace_installed(dir.path(), &installed);
        let (dev, ino) = install.app;
        assert!(install.command().contains(&format!(" app={dev}:{ino} ")));

        assert_eq!(run(&install.command()), Some(69));

        assert_left_as_replaced(dir.path(), &installed);
        let message = "0:1: execution error: The command exited with a non-zero status. (69)";
        assert!(matches!(
            install.failure(message),
            UpdateError::AppReplaced { kept, .. } if kept.is_empty()
        ));
    }

    /// While root checks the archive, unpacks it, checks the bundle and
    /// hands it to the installed app's owner, which takes seconds, the
    /// user drags another copy of the app in. Root checked the app at
    /// the start, so only the check just before the first rename finds
    /// it: nothing is moved and the other copy stays.
    #[test]
    fn an_installed_app_replaced_during_the_preparation_is_left_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (installed, install) = stage(dir.path());
        let chown = r#"/usr/sbin/chown -hR "$owner""#;
        let dragged_in = format!(
            r#"/bin/mv -- "../$name" ../moved-away.app && /bin/mkdir "../$name" && printf foreign > "../$name/version"; {chown}"#
        );
        let command = install.command();
        assert!(command.contains(chown));

        assert_eq!(run(&command.replacen(chown, &dragged_in, 1)), Some(69));

        assert_left_as_replaced(dir.path(), &installed);
    }

    /// While the password dialog was open, the staged archive was
    /// written, keeping its size: it is not the one the app verified.
    #[test]
    fn an_archive_changed_after_the_check_is_refused_on_its_digest() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (installed, install) = stage(dir.path());
        let mut changed = fs::read(&install.archive).expect("archive");
        let last = changed.len() - 5;
        changed[last] ^= 0xff;
        fs::write(&install.archive, changed).expect("change the archive");

        assert_eq!(run(&install.command()), Some(65));

        assert_refused(dir.path(), &installed);
        let message = "0:1: execution error: The command exited with a non-zero status. (65)";
        assert!(matches!(install.failure(message), UpdateError::Signature(_)));
    }

    /// An archive that grew, or was replaced by another of another size,
    /// is refused on its size (70) before its digest is read.
    #[test]
    fn an_archive_of_another_size_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (installed, install) = stage(dir.path());
        let mut grown = fs::read(&install.archive).expect("archive");
        grown.extend_from_slice(&[0; 4096]);
        fs::write(&install.archive, grown).expect("grow the archive");

        assert_eq!(run(&install.command()), Some(70));

        assert_refused(dir.path(), &installed);
        let message = "0:1: execution error: The command exited with a non-zero status. (70)";
        assert!(matches!(install.failure(message), UpdateError::Signature(_)));
    }

    /// While the user context reads the app's identity and unpacks the
    /// update, which takes seconds, the user drags a different bundle in.
    /// The pin was taken before, so the privileged install is refused
    /// before it starts.
    #[test]
    fn an_installed_app_replaced_after_the_pin_is_refused_before_root_runs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = tempfile::tempdir().expect("source");
        let update = source.path().join("update.app");
        bundle(&update, "new");
        let (installed, archive) = stage_files(dir.path(), &update, UPDATE);
        let pinned = entry_id(&installed).expect("pin");
        replace_installed(dir.path(), &installed);

        let refused = privileged_install(
            dir.path(),
            (&installed, &archive),
            pinned,
            UPDATE,
            &Identity::AdHoc,
        );

        match refused {
            Err(UpdateError::AppReplaced { kept, .. }) => {
                assert!(kept.is_empty(), "{kept:?}");
            }
            other => panic!("not refused: {other:?}"),
        }
        assert_left_as_replaced(dir.path(), &installed);
    }

    /// A `stat` that fails in root's directory right after the exchange
    /// leaves unknown whether it happened. Root renames nothing more and
    /// says so (71). A directory this user may not search stands in for
    /// the failure, which as root takes a file system fault.
    #[test]
    fn a_failed_stat_after_the_exchange_renames_nothing_more() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (installed, install) = stage(dir.path());
        let before = r#"  ObjC.import("stdlib");
  if (argv[0] === "swap") {
if (!$.NSFileManager.defaultManager.fileExistsAtPath("../stat-fault")) {
  $.system("/usr/bin/touch ../stat-fault; /bin/chmod 000 unpacked");
  return;
}
$.system("/bin/chmod 755 unpacked");
  }"#;
        let command = install.command_with(&renames_after(before, true));

        let status = run(&command);
        let unlocked = Command::new("/bin/chmod")
            .args(["-R", "u+rwx"])
            .arg(dir.path())
            .status()
            .expect("chmod");

        assert!(unlocked.success());
        assert_eq!(status, Some(71));
        assert_eq!(version(&installed), "old", "nothing was installed");
        let message = "0:1: execution error: The command exited with a non-zero status. (71)";
        assert!(matches!(
            install.failure(message),
            UpdateError::Install(detail) if detail.contains("could not be told")
        ));
    }

    /// The previous app can be neither put back nor moved next to the
    /// installed app (68), and its `stat` then fails on the way out, as
    /// after a file system fault: root keeps it, the only copy, rather
    /// than deleting what it cannot identify. The fault is put into
    /// `ident` itself, since this user can make no `stat` fail that
    /// `[ -e ]` passes.
    #[test]
    fn a_kept_app_root_cannot_identify_on_the_way_out_is_kept() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (installed, install) = stage(dir.path());
        // No exchange, and of the moves only the app's out of its place.
        let before = r#"  ObjC.import("stdlib");
  if (argv[0] === "excl" && argv[1] !== "../" + installed) {
if (argv[2] !== "../" + installed) $.system("/usr/bin/touch ../stat-fault");
return;
  }"#;
        let ident = "ident() { /usr/bin/stat";
        let command = install.command_with(&renames_after(before, false));
        assert!(command.contains(ident));
        let command = command.replacen(
            ident,
            r#"ident() { [ "$1" != previous.app ] || [ ! -e ../stat-fault ] || return 1; /usr/bin/stat"#,
            1,
        );

        let output = Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(format!("do shell script {}", applescript_string(&command)))
            .output()
            .expect("osascript");

        let message = String::from_utf8_lossy(&output.stderr);
        assert!(message.trim_end().ends_with("(68)"), "{message}");
        let error = install.failure(message.trim());
        let UpdateError::PreviousAppNotRestored { kept, .. } = error else {
            panic!("{error}");
        };
        assert_eq!(version(&kept), "old", "the app is kept");
        assert!(!installed.exists());
        assert_eq!(entries(kept.parent().expect("root's directory")), ["previous.app"]);
    }

    /// A signal between the moves, such as a shutdown, while the previous
    /// app is the only copy, in root's directory: root keeps it there and
    /// names it (68) instead of deleting it on the way out.
    #[test]
    fn a_signal_between_the_moves_keeps_the_previous_app() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (installed, install) = stage(dir.path());
        // At the move of the update into place, once the previous app is
        // out: end root's shell, as a shutdown would.
        let terminate = r#"  ObjC.import("stdlib");
  if (argv[0] === "excl" && argv[1].indexOf("unpacked/") === 0) { $.system("/bin/kill -TERM $(/bin/ps -o ppid= -p $PPID)"); return; }"#;
        let command = install.command_with(&renames_after(terminate, false));

        let output = Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(format!("do shell script {}", applescript_string(&command)))
            .output()
            .expect("osascript");

        let error = install.failure(String::from_utf8_lossy(&output.stderr).trim());
        let UpdateError::PreviousAppNotRestored { kept, .. } = error else {
            panic!("{error}");
        };
        assert_eq!(version(&kept), "old");
        assert!(!installed.exists());
        assert_eq!(entries(kept.parent().expect("root's directory")), ["previous.app"]);
    }

    /// Where the file system cannot exchange, the script moves the
    /// previous app out, the update in, and deletes the previous app.
    #[test]
    fn without_the_exchange_the_moves_install_the_update() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (installed, install) = stage(dir.path());

        assert_eq!(run(&install.command_with(&moves_only(&[], &[]))), Some(0));

        assert_installed(dir.path(), &installed);
    }

    #[test]
    fn a_failed_move_puts_the_previous_app_back() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (installed, install) = stage(dir.path());
        let script = moves_only(&[], &[&format!("unpacked/{UPDATE}")]);

        assert_eq!(run(&install.command_with(&script)), Some(1));

        assert_refused(dir.path(), &installed);
    }

    /// The first set-aside name beside the app is taken: root keeps the
    /// previous app under the next free one, as the user context's move
    /// does, and names it (67).
    #[test]
    fn a_previous_app_root_cannot_put_back_takes_the_next_free_name() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (installed, install) = stage(dir.path());
        fs::write(dir.path().join(KEPT), "taken").expect("the first name is taken");
        let script = moves_only(&[&format!("../{INSTALLED}")], &[]);
        let command = install.command_with(&script);

        let output = Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(format!("do shell script {}", applescript_string(&command)))
            .output()
            .expect("osascript");

        let message = String::from_utf8_lossy(&output.stderr);
        assert!(message.trim_end().ends_with("(67)"), "{message}");
        let UpdateError::PreviousAppNotRestored { kept, .. } = install.failure(message.trim())
        else {
            panic!("{message}");
        };
        assert_eq!(kept, install.parent.join("Bob's \"App\" (set aside 2).app"));
        assert_eq!(version(&kept), "old");
        assert_eq!(fs::read_to_string(dir.path().join(KEPT)).expect("taken"), "taken");
        assert!(entries(&installed).is_empty(), "nothing went into the blocked directory");
    }

    /// With a name blocked beside the app too, the previous app stays in
    /// root's directory, which `osascript` reports by path (68). Root's
    /// own copy and unused update are gone from it.
    #[test]
    fn a_previous_app_with_nowhere_to_go_stays_in_roots_directory_and_is_named() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (installed, install) = stage(dir.path());
        let script = moves_only(&[&format!("../{INSTALLED}"), &format!("../{KEPT}")], &[]);
        let command = install.command_with(&script);

        let output = Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(format!("do shell script {}", applescript_string(&command)))
            .output()
            .expect("osascript");

        assert!(!output.status.success());
        let error = install.failure(String::from_utf8_lossy(&output.stderr).trim());
        let UpdateError::PreviousAppNotRestored { kept, .. } = error else {
            panic!("{error}");
        };
        assert_eq!(version(&kept), "old");
        assert!(kept.starts_with(&install.parent), "{}", kept.display());
        assert_eq!(entries(kept.parent().expect("root's directory")), ["previous.app"]);
        assert!(entries(&installed).is_empty() && entries(&dir.path().join(KEPT)).is_empty());
    }

    #[test]
    fn each_failure_status_maps_to_its_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (installed, install) = stage(dir.path());
        let failure =
            |status: &str| install.failure(&format!("0:1: execution error: boom ({status})"));

        let kinds: Vec<&str> = ["-128", "65", "70", "66", "69", "71", "1"]
            .into_iter()
            .map(|status| match failure(status) {
                UpdateError::Permission(_) => "permission",
                UpdateError::Signature(_) => "signature",
                UpdateError::Identity(_) => "identity",
                UpdateError::AppReplaced { .. } => "app-replaced",
                UpdateError::Install(_) => "install",
                _ => "other",
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "permission",
                "signature",
                "signature",
                "identity",
                "app-replaced",
                "install",
                "install"
            ]
        );
        assert!(matches!(
            failure("67"),
            UpdateError::PreviousAppNotRestored { kept, .. }
                if kept == install.parent.join(KEPT)
        ));
        let work = install.parent.join(".platevault-update.abc/previous.app");
        let kept_in_work =
            install.failure(&format!("0:65: execution error: kept:{} (68)", work.display()));
        assert!(matches!(
            kept_in_work,
            UpdateError::PreviousAppNotRestored { kept, .. } if kept == work
        ));
        assert_eq!(version(&installed), "old", "mapping runs nothing");
    }
}

/// The launched app moved away after the last check, before the swap, or
/// a folder above it became a file: the exchange and the first move find
/// nothing at the app's path. That is a replaced app, which asks for a
/// restart with nothing kept, not an error reading the file system.
#[test]
fn an_app_gone_before_the_swap_is_replaced() {
    fn move_the_app(dir: &Path) {
        fs::rename(dir.join("Applications/App.app"), dir.join("moved-away.app"))
            .expect("move the launched app away");
    }
    fn file_for_its_folder(dir: &Path) {
        move_the_app(dir);
        fs::remove_dir(dir.join("Applications")).expect("its folder");
        fs::write(dir.join("Applications"), "a file").expect("a file in its place");
    }
    let cases: [(&str, fn(&Path)); 2] =
        [("moved", move_the_app), ("folder became a file", file_for_its_folder)];
    for (case, gone) in cases {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir(dir.path().join("Applications")).expect("Applications");
        let installed = dir.path().join("Applications/App.app");
        bundle(&installed, "old");
        let launched = launched(&installed);
        let staging = tempfile::tempdir_in(dir.path()).expect("staging");
        let update = staging.path().join("App.app");
        bundle(&update, "new");
        let update_id = entry_id(&update).expect("update");
        let backup = staging.path().join("previous.app");
        gone(dir.path());

        let swapped = swap(&installed, &update, &backup).expect_err("nothing to swap");
        let error = failed_swap(
            &launched,
            staging,
            [&update, &backup],
            update_id,
            swapped.into(),
            aside(None),
        );

        assert!(
            matches!(&error, UpdateError::AppReplaced { kept, .. } if kept.is_empty()),
            "{case}: {error:?}"
        );
        assert_eq!(version(&dir.path().join("moved-away.app")), "old", "{case}");
        assert!(!dir.path().join("Applications").join(KEPT_APP).exists(), "{case}");
    }
}

/// The staging dir of a two-moves swap that failed after its first move:
/// the app at the installed path, `old`, launched as it was and then
/// moved to `backup`, and the update, `new`, unpacked next to it.
struct FirstMoveDone {
    staging: tempfile::TempDir,
    launched: LaunchedBundle,
    update: PathBuf,
    backup: PathBuf,
}

impl FirstMoveDone {
    fn at(dir: &Path, installed: &Path) -> Self {
        bundle(installed, "old");
        let launched = launched(installed);
        let staging = tempfile::tempdir_in(dir).expect("staging");
        let update = staging.path().join("App.app");
        bundle(&update, "new");
        let backup = staging.path().join("previous.app");
        fs::rename(installed, &backup).expect("the first move");
        Self { staging, launched, update, backup }
    }

    /// What the failed install makes of it.
    fn settle(self, fallback_dir: Option<&Path>) -> Option<PathBuf> {
        let update_id = entry_id(&self.update).expect("update");
        keep_backup_if_not_restored(
            &self.launched,
            self.staging,
            [&self.update, &self.backup],
            update_id,
            aside(fallback_dir),
        )
    }
}

#[test]
fn a_previous_app_that_was_not_put_back_moves_next_to_the_installed_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let installed = dir.path().join("App.app");
    let moves = FirstMoveDone::at(dir.path(), &installed);
    let staging_path = moves.staging.path().to_path_buf();

    let kept = moves.settle(None);

    let expected = dir.path().join(KEPT_APP);
    assert_eq!(kept.as_deref(), Some(expected.as_path()));
    assert_eq!(version(&expected), "old");
    assert!(!staging_path.exists(), "the staging dir, with the update, is removed");
}

#[test]
fn a_previous_app_that_cannot_go_next_to_the_installed_path_goes_to_the_fallback() {
    let dir = tempfile::tempdir().expect("tempdir");
    let applications = dir.path().join("Applications");
    fs::create_dir(&applications).expect("Applications");
    let installed = applications.join("App.app");
    let moves = FirstMoveDone::at(dir.path(), &installed);
    fs::remove_dir(&applications).expect("no folder to keep it next to");
    let fallback = tempfile::tempdir_in(dir.path()).expect("fallback");

    let kept = moves.settle(Some(fallback.path()));

    let expected = fallback.path().join(KEPT_APP);
    assert_eq!(kept.as_deref(), Some(expected.as_path()));
    assert_eq!(version(&expected), "old");
}

#[test]
fn a_previous_app_that_cannot_move_stays_in_the_kept_staging_dir() {
    let dir = tempfile::tempdir().expect("tempdir");
    let applications = dir.path().join("Applications");
    fs::create_dir(&applications).expect("Applications");
    let installed = applications.join("App.app");
    let moves = FirstMoveDone::at(dir.path(), &installed);
    fs::remove_dir(&applications).expect("no folder to keep it next to");
    let backup = moves.backup.clone();

    let kept = moves.settle(Some(&dir.path().join("missing")));

    assert_eq!(kept.as_deref(), Some(backup.as_path()));
    assert_eq!(version(&backup), "old", "the staging dir was not deleted");
    fs::remove_dir_all(backup.parent().expect("staging")).expect("clean up the kept dir");
}

#[test]
fn a_previous_app_back_in_place_needs_no_backup() {
    let dir = tempfile::tempdir().expect("tempdir");
    let installed = dir.path().join("App.app");
    let moves = FirstMoveDone::at(dir.path(), &installed);
    fs::rename(&moves.backup, &installed).expect("the restore");
    let staging_path = moves.staging.path().to_path_buf();

    assert!(moves.settle(None).is_none());
    assert_eq!(version(&installed), "old");
    assert!(!dir.path().join(KEPT_APP).exists(), "nothing is kept");
    assert!(!staging_path.exists());
}

/// With the app back in place, an entry left in staging that is not the
/// update is still kept aside, not deleted with staging.
#[test]
fn an_unknown_entry_in_staging_is_kept_with_the_app_back_in_place() {
    let dir = tempfile::tempdir().expect("tempdir");
    let installed = dir.path().join("App.app");
    let moves = FirstMoveDone::at(dir.path(), &installed);
    fs::rename(&moves.backup, &installed).expect("the restore");
    bundle(&moves.backup, "stray");

    assert!(moves.settle(None).is_none(), "the app is back");
    assert_eq!(version(&installed), "old");
    assert_eq!(version(&dir.path().join(KEPT_APP)), "stray");
}

/// The two-moves fallback, after the second rename and the restore both
/// failed: the launched app is still in `backup`, and the app's path
/// holds another entry. The launched app is kept aside, not deleted with
/// staging.
#[test]
fn a_previous_app_not_put_back_behind_another_entry_is_kept() {
    let dir = tempfile::tempdir().expect("tempdir");
    let installed = dir.path().join("App.app");
    let moves = FirstMoveDone::at(dir.path(), &installed);
    bundle(&installed, "foreign");

    let kept = moves.settle(None);

    let expected = dir.path().join(KEPT_APP);
    assert_eq!(kept.as_deref(), Some(expected.as_path()), "the launched app is not kept");
    assert_eq!(version(&expected), "old");
    assert_eq!(version(&installed), "foreign", "the other entry is left alone");
}

/// A name a kept app would take is taken: the next numbered name is
/// used, next to the app, rather than the fallback or the temp folder.
#[test]
fn a_kept_app_whose_name_is_taken_gets_a_numbered_name() {
    let dir = tempfile::tempdir().expect("tempdir");
    let installed = dir.path().join("App.app");
    fs::write(dir.path().join(KEPT_APP), "other").expect("taken");
    fs::create_dir(dir.path().join("App (set aside 2).app")).expect("taken, empty");
    let staging = tempfile::tempdir_in(dir.path()).expect("staging");
    let entry = staging.path().join("previous.app");
    bundle(&entry, "old");

    let kept = move_aside(&installed, &entry, aside(None));

    let expected = dir.path().join("App (set aside 3).app");
    assert_eq!(kept.as_deref(), Some(expected.as_path()));
    assert_eq!(version(&expected), "old");
    let empty = dir.path().join("App (set aside 2).app");
    assert_eq!(fs::read_dir(empty).expect("empty").count(), 0, "not moved onto");
}
