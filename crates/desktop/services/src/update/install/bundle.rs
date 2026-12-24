// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The macOS install: swap the running `.app` for the verified update
//! (decision D4, astro-plan-eub2i).
//!
//! Before the swap, the new bundle must satisfy the installed app's
//! designated requirement: the identity its code signature pins. That is on
//! top of the minisign check, which already passed for every payload. Failing
//! it aborts the swap and keeps the installed app.
//!
//! An ad-hoc signed (or unsigned) installed copy has no stable identity: its
//! designated requirement is its own code hash, which no other build
//! satisfies. The check is skipped for it, which is what lets ad-hoc installs
//! move to the self-signed identity once (astro-plan-sl25q).
//!
//! The app replaced is the one this process was launched from
//! (astro-plan-uyguq): [`LaunchedBundle`] reads its device and inode at
//! launch, and the install goes ahead only while the app at that path still
//! has them. They are checked before the app's identity is read, again just
//! before the swap, and by [`PrivilegedInstall`]. A bundle put there after
//! launch, such as a copy the user dragged in, is refused and left alone
//! ([`UpdateError::AppReplaced`]).
//!
//! The swap is the one `tauri-plugin-updater` 2.13.3 made: the two bundles are
//! exchanged in one step where the file system can (APFS), so the app path
//! never stands empty, and moved with a restore elsewhere. A previous app
//! that could not be put back is kept, never deleted: it counts as back only
//! when its device and inode are at the app's path again, and every kept
//! entry moves onto nothing, under the next free numbered name when one is
//! taken. The error is [`UpdateError::PreviousAppNotRestored`].
//!
//! An app the user may not rename is installed by [`PrivilegedInstall`], a
//! root script that checks the archive against the size and SHA-256 the app
//! verified, unpacks it, and checks again, as root, that the app is the one
//! launched and that the bundle satisfies its designated requirement, under a
//! prompt worded by the app (astro-plan-dwwup).
//!
//! Compiled on every Unix for tests; only macOS installs through it.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;

#[cfg(test)]
use super::{InstallMode, Installer};
use super::{InstallWording, Installed};
use crate::update::signature::Payload;
use crate::update::UpdateError;

/// The code-signing identity of an installed app.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Identity {
    /// Ad-hoc signed: no identity survives an update.
    AdHoc,
    Unsigned,
    /// Signed with a certificate; the designated requirement in `codesign`
    /// requirement language.
    Designated(String),
}

/// Reads and checks code signatures: `codesign` on macOS, a fake in tests.
pub trait CodeSigning: Send + Sync {
    /// How the app at `bundle` is signed.
    fn identity(&self, bundle: &Path) -> Result<Identity, UpdateError>;

    /// Whether the code at `bundle` has a valid signature that satisfies
    /// `requirement`.
    fn satisfies(&self, bundle: &Path, requirement: &str) -> Result<bool, UpdateError>;
}

/// Install the `.app.tar.gz` `payload` over `launched`, the app bundle this
/// process was launched from, with `wording`'s administrator prompt if it
/// must ask for those rights.
#[cfg(target_os = "macos")]
pub(super) fn install_launched_app(
    launched: &LaunchedBundle,
    payload: &mut Payload<'_>,
    wording: &InstallWording,
) -> Result<Installed, UpdateError> {
    install_bundle(launched, payload, &super::codesign::Codesign, wording)
}

/// An app bundle this process was launched from, and the device and inode it
/// had then: the install replaces that entry or nothing (astro-plan-uyguq).
#[derive(Clone, Debug)]
pub struct LaunchedBundle {
    path: PathBuf,
    id: (u64, u64),
}

impl LaunchedBundle {
    /// The bundle holding this executable, as it is now: read at launch.
    #[cfg(target_os = "macos")]
    pub(super) fn running() -> Result<Self, UpdateError> {
        Self::holding(&std::env::current_exe()?)
    }

    /// The `.app` directory holding `executable` (`X.app/Contents/MacOS/x`),
    /// as it is now. The bundle is found from the executable's path by name
    /// alone, made absolute so it names the same place whatever the working
    /// directory is by the time of the install.
    fn holding(executable: &Path) -> Result<Self, UpdateError> {
        let executable = std::path::absolute(executable)?;
        let bundle = executable
            .ancestors()
            .nth(3)
            .filter(|bundle| bundle.extension().is_some_and(|extension| extension == "app"))
            .ok_or_else(|| {
                UpdateError::Install(format!(
                    "{} is not inside an app bundle, so it cannot update itself",
                    executable.display()
                ))
            })?;
        Ok(Self::at(bundle.to_path_buf())?)
    }

    /// The bundle at `path` as it is now, read as the install reads it: the
    /// entry at `path` itself, a link if it is one ([`entry_id`]).
    pub fn at(path: PathBuf) -> io::Result<Self> {
        let id = entry_id(&path)?;
        Ok(Self { path, id })
    }

    /// Refuse to go on unless the entry at the bundle's path is still the one
    /// launched.
    fn check_in_place(&self) -> Result<(), UpdateError> {
        if still_at(&self.path, self.id)? {
            Ok(())
        } else {
            Err(app_replaced(&self.path, Vec::new()))
        }
    }
}

/// Whether the entry at `path` is still the one whose device and inode are
/// `id`. An empty path is not, and nor is one whose directory was replaced
/// by a file.
fn still_at(path: &Path, id: (u64, u64)) -> io::Result<bool> {
    match entry_id(path) {
        Ok(found) => Ok(found == id),
        Err(error)
            if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

/// The error for an `installed` path that no longer holds the app this
/// process was launched from; `kept` is where what came out of its place and
/// could not be put back is kept.
fn app_replaced(installed: &Path, kept: Vec<PathBuf>) -> UpdateError {
    UpdateError::AppReplaced { app: installed.to_path_buf(), kept }
}

/// Replace the app `launched` names with the bundle in the `.app.tar.gz`
/// `payload`, once the app at its path is found to be still the one launched
/// and the new bundle passes the identity check against it. An app this user
/// may not rename goes through [`PrivilegedInstall`], whose authorization
/// dialog says `wording`'s administrator prompt. Whenever this fails, the
/// installed app is left as it was, except when the previous app could not
/// be put back after a failed move: it is then kept where
/// [`UpdateError::PreviousAppNotRestored`] says. Another bundle found at the
/// app's path is refused ([`UpdateError::AppReplaced`]) and left there. A
/// bundle kept aside is named for `wording`'s `set_aside`
/// ([`kept_aside_name`]).
pub fn install_bundle(
    launched: &LaunchedBundle,
    payload: &mut Payload<'_>,
    signing: &dyn CodeSigning,
    wording: &InstallWording,
) -> Result<Installed, UpdateError> {
    let installed = launched.path.as_path();
    let identity = identify_launched(launched, signing)?;
    let staging = staging_dir(installed)?;
    tar::Archive::new(GzDecoder::new(payload.reader())).unpack(staging.path())?;
    let update = single_bundle(staging.path())?;
    check_identity(signing, &update, &identity)?;
    // The unpack and the identity check can take seconds, in which the user
    // could drop another copy of the app in.
    launched.check_in_place()?;
    move_into_place(launched, payload, &update, staging, &identity, wording)?;
    #[cfg(target_os = "macos")]
    {
        // A fresh modification date makes Launch Services re-read the bundle.
        let _ = std::process::Command::new("/usr/bin/touch").arg(installed).status();
    }
    Ok(Installed::Relaunch { kept_aside: Vec::new() })
}

/// Put `update`, the verified bundle unpacked into `staging`, in place of the
/// app `launched` names, as [`install_bundle`] says.
#[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
fn move_into_place(
    launched: &LaunchedBundle,
    payload: &Payload<'_>,
    update: &Path,
    staging: tempfile::TempDir,
    identity: &Identity,
    wording: &InstallWording,
) -> Result<(), UpdateError> {
    // What tells the update apart from what a failed swap leaves in staging.
    let update_id = entry_id(update)?;
    let backup = staging.path().join("previous.app");
    let home = std::env::home_dir();
    let aside = KeepAside { set_aside: &wording.set_aside, fallback_dir: home.as_deref() };
    // Only a permission error, which neither the exchange nor the moves get
    // past, needs the administrator.
    let error = match swap(&launched.path, update, &backup) {
        Ok(()) => return Ok(()),
        #[cfg(target_os = "macos")]
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            tracing::debug!(%error, "this user cannot move the app; asking for administrator rights");
            match PrivilegedInstall::new(launched, payload, update, identity, &wording.set_aside)
                .and_then(|install| install.run(&wording.admin_prompt))
            {
                Ok(()) => return Ok(()),
                Err(error) => error,
            }
        }
        Err(error) => error.into(),
    };
    Err(failed_swap(launched, staging, [update, &backup], update_id, error, aside))
}

/// What a swap that put nothing in place because of `error` reports, once
/// [`keep_backup_if_not_restored`] kept what it left in `staging`:
/// [`UpdateError::PreviousAppNotRestored`] when the launched app is among
/// what was kept, [`UpdateError::AppReplaced`] with nothing kept when the
/// error is that nothing is at the app's path, or a folder above it became a
/// file, and the app is indeed no longer the launched one (the user moved it
/// away since the last check), else `error`: a missing update with the
/// launched app in place stays an I/O error.
fn failed_swap(
    launched: &LaunchedBundle,
    staging: tempfile::TempDir,
    left: [&Path; 2],
    update_id: (u64, u64),
    error: UpdateError,
    aside: KeepAside<'_>,
) -> UpdateError {
    match keep_backup_if_not_restored(launched, staging, left, update_id, aside) {
        Some(kept) => {
            tracing::error!(%error, kept = %kept.display(), "the update failed and the previous app could not be put back");
            UpdateError::PreviousAppNotRestored { kept, cause: Box::new(error) }
        }
        None => match error {
            UpdateError::Io(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) && matches!(still_at(&launched.path, launched.id), Ok(false)) =>
            {
                app_replaced(&launched.path, Vec::new())
            }
            error => error,
        },
    }
}

/// Keep aside, with [`move_aside`], each of `entries` in `staging` that is
/// there and is not `ours`, which includes one whose device and inode cannot
/// be read. Should one not move, `staging` is kept rather than deleted. Where
/// each kept entry is now.
fn keep_all_but(
    installed: &Path,
    staging: tempfile::TempDir,
    entries: [&Path; 2],
    ours: (u64, u64),
    aside: KeepAside<'_>,
) -> Vec<PathBuf> {
    let mut kept = Vec::new();
    let mut keep_staging = false;
    for entry in entries {
        match entry_id(entry) {
            Ok(id) if id == ours => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            _ => {}
        }
        kept.push(move_aside(installed, entry, aside).unwrap_or_else(|| {
            keep_staging = true;
            entry.to_path_buf()
        }));
    }
    if keep_staging {
        let _ = staging.keep();
    }
    kept
}

/// The identity of the app `launched` names, read only once the entry at its
/// path has been found to be still the one launched: a bundle put there after
/// launch is refused here, whatever identity it has, and so is an empty path.
fn identify_launched(
    launched: &LaunchedBundle,
    signing: &dyn CodeSigning,
) -> Result<Identity, UpdateError> {
    launched.check_in_place()?;
    signing.identity(&launched.path)
}

/// The device and inode of the entry at `path`, a link itself if it is one.
fn entry_id(path: &Path) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt as _;

    let metadata = fs::symlink_metadata(path)?;
    Ok((metadata.dev(), metadata.ino()))
}

/// Refuse an `update` that does not satisfy the designated requirement of an
/// installed app signed as `identity`; one without a stable identity pins
/// nothing.
fn check_identity(
    signing: &dyn CodeSigning,
    update: &Path,
    identity: &Identity,
) -> Result<(), UpdateError> {
    match identity {
        Identity::Designated(requirement) => {
            if !signing.satisfies(update, requirement)? {
                return Err(UpdateError::Identity(format!(
                    "the update is not signed by the identity of the installed app ({requirement})"
                )));
            }
        }
        Identity::AdHoc | Identity::Unsigned => tracing::info!(
            ?identity,
            "the installed app has no stable code-signing identity; skipping the designated-requirement check"
        ),
    }
    Ok(())
}

/// A private directory on the installed bundle's volume, so the swap needs
/// no copy: the system temp dir when it is there, next to the app otherwise.
fn staging_dir(installed: &Path) -> Result<tempfile::TempDir, UpdateError> {
    let candidates = [Some(std::env::temp_dir()), installed.parent().map(Path::to_path_buf)];
    staging_dir_among(installed, candidates.into_iter().flatten())
}

/// [`staging_dir`] in the first of `candidates` on `installed`'s volume.
fn staging_dir_among(
    installed: &Path,
    candidates: impl IntoIterator<Item = PathBuf>,
) -> Result<tempfile::TempDir, UpdateError> {
    use std::os::unix::fs::MetadataExt as _;

    let device = fs::symlink_metadata(installed)?.dev();
    let root = candidates
        .into_iter()
        .find(|dir| dir.metadata().is_ok_and(|metadata| metadata.dev() == device))
        .ok_or_else(|| {
            UpdateError::Install(
                "no temporary directory shares the installed app's volume".to_owned(),
            )
        })?;
    Ok(tempfile::Builder::new().prefix("platevault-update-app-").tempdir_in(root)?)
}

/// The one `.app` directory the archive unpacked into `dir`.
fn single_bundle(dir: &Path) -> Result<PathBuf, UpdateError> {
    let mut bundles = fs::read_dir(dir)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?
        .into_iter()
        .filter(|path| {
            path.extension().is_some_and(|extension| extension == "app") && path.is_dir()
        });
    match (bundles.next(), bundles.next()) {
        (Some(bundle), None) => Ok(bundle),
        _ => Err(UpdateError::Manifest(
            "the update archive does not hold exactly one app bundle".to_owned(),
        )),
    }
}

/// Put `update` at the app's path `installed`. Where the file system can, the
/// two are exchanged in one step and the previous app ends up at `update`;
/// elsewhere the app moves to `backup` first and comes back if the second
/// move fails.
fn swap(installed: &Path, update: &Path, backup: &Path) -> io::Result<()> {
    // File systems report a missing exchange differently (`ENOTSUP` on HFS+,
    // `EINVAL` elsewhere), so anything but a permission error, which the
    // moves would hit too, gets the fallback.
    match exchange(installed, update) {
        Err(error) if error.kind() != io::ErrorKind::PermissionDenied => {
            tracing::debug!(%error, "cannot exchange the app bundles; moving them instead");
            replace(installed, update, backup)
        }
        result => result,
    }
}

/// Exchange `installed` and `update` atomically (`renamex_np` with
/// `RENAME_SWAP` on macOS, `renameat2` with `RENAME_EXCHANGE` on Linux).
fn exchange(installed: &Path, update: &Path) -> io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};

    renameat_with(CWD, update, CWD, installed, RenameFlags::EXCHANGE).map_err(io::Error::from)
}

/// Move `from` to `to` only while nothing is at `to` (`RENAME_EXCL` on macOS,
/// `RENAME_NOREPLACE` on Linux): a plain rename replaces an empty directory,
/// which an earlier kept app's name must not lose. A file system without an
/// exclusive rename gets the check that nothing is at `to` and a plain
/// rename.
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    use rustix::io::Errno;

    // `ENOTSUP` and `EOPNOTSUPP` are one value on Linux, so they are compared
    // rather than matched as patterns.
    let unsupported = [Errno::NOTSUP, Errno::OPNOTSUPP, Errno::INVAL, Errno::NOSYS];
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Err(errno) if unsupported.contains(&errno) => {
            if fs::symlink_metadata(to).is_ok() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            fs::rename(from, to)
        }
        other => other.map_err(io::Error::from),
    }
}

/// Move `update` to the app's path `installed`, keeping what was there in
/// `backup` until that has succeeded. Should the second move fail, the
/// previous app moves back; when it cannot, the failed install keeps it
/// ([`keep_backup_if_not_restored`]).
fn replace(installed: &Path, update: &Path, backup: &Path) -> io::Result<()> {
    fs::rename(installed, backup)?;
    fs::rename(update, installed).inspect_err(|_| {
        // Best effort: the error worth reporting is the failed move, and a
        // failed restore is caught by `keep_backup_if_not_restored`.
        let _ = fs::rename(backup, installed);
    })
}

/// `AppleScript`'s "User canceled" error: the authorization prompt was
/// dismissed.
#[cfg(target_os = "macos")]
const USER_CANCELED: i32 = -128;
/// [`PRIVILEGED_INSTALL`]'s exit statuses besides 0 and 1.
#[cfg(target_os = "macos")]
const PAYLOAD_CHANGED: i32 = 65;
#[cfg(target_os = "macos")]
const IDENTITY_REFUSED: i32 = 66;
#[cfg(target_os = "macos")]
const KEPT_NEXT_TO_APP: i32 = 67;
#[cfg(target_os = "macos")]
const KEPT_IN_WORK_DIR: i32 = 68;
#[cfg(target_os = "macos")]
const APP_CHANGED: i32 = 69;
#[cfg(target_os = "macos")]
const PAYLOAD_SIZE_CHANGED: i32 = 70;
#[cfg(target_os = "macos")]
const OUTCOME_UNKNOWN: i32 = 71;
/// What [`PRIVILEGED_INSTALL`] writes before the path of an entry it kept:
/// in its own directory ([`KEPT_IN_WORK_DIR`], [`APP_CHANGED`],
/// [`OUTCOME_UNKNOWN`]), or next to the installed app ([`KEPT_NEXT_TO_APP`]).
#[cfg(target_os = "macos")]
const KEPT_MARKER: &str = "kept:";
/// The only `PATH` the privileged install's processes see; every program it
/// runs is named by absolute path anyway.
#[cfg(target_os = "macos")]
const SAFE_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// The root shell script of a [`PrivilegedInstall`], run with only the
/// values [`PrivilegedInstall::command`] sets in an otherwise empty
/// environment.
///
/// The user may take a while to type a password, and the unpack and the
/// ownership change that follow take seconds. Root works in a directory only
/// it can enter, made with `mktemp -d` next to the installed app (so on its
/// volume, for the exchange), so that the unpacked update is root's own and
/// the exchange stays on one volume:
///
/// 1. It enters the installed app's directory with `cd -P`. The app must not
///    be a link, and must be the entry this process was launched from, which
///    the user context found there again before it read the app's identity:
///    its device and inode (`$app`, `APP_CHANGED`, 69). The same `stat` reads
///    its owner, which the update is given.
/// 2. It checks the archive's size (`PAYLOAD_SIZE_CHANGED`, 70) and SHA-256
///    (`PAYLOAD_CHANGED`, 65) against the bytes the app verified, so a write
///    or corruption while the password dialog was open is not unpacked.
/// 3. It unpacks the archive.
/// 4. For a certificate-signed installed app it checks the bundle against its
///    designated requirement with `codesign` as root (`IDENTITY_REFUSED`,
///    66).
/// 5. It checks the app's device and inode again immediately before its first
///    rename, after the unpack, the check and the ownership change, in which
///    the user may have dragged another copy in: a different entry there is
///    left alone and nothing is moved (`APP_CHANGED`, 69).
/// 6. It swaps the update in as [`swap`] does. Every rename goes through
///    [`RENAME_JXA`]: the exchange, or else exclusive moves (`RENAME_EXCL`),
///    which fail on a name that is taken instead of moving into the
///    directory there, as `mv` would. Whether the exchange happened is told
///    by the update's device and inode: the pinned app's means it did, its
///    own that it did not. An entry whose device and inode cannot be read,
///    or that is neither, is not renamed again: what happened is unknown
///    (`OUTCOME_UNKNOWN`, 71).
///
/// Leaving, whatever the reason, including a signal, root deletes only what
/// it can tell is its own: its unused update, and the previous app once one
/// of the two renames that install the update has succeeded. The pinned app
/// at any other time, and anything root cannot identify, stay in its
/// directory, which is then opened to the user and
/// named on standard error: the app as `KEPT_IN_WORK_DIR` (68), anything
/// else with 69 unless root was already leaving with 68 or 71. A previous
/// app that cannot be put back is first moved next to the installed app,
/// onto the first of the [`KEPT_NAMES`] [`kept_aside_name`]s nothing is at,
/// and named there (`KEPT_NEXT_TO_APP`, 67); a move there that fails leaves
/// it in root's directory (68).
#[cfg(target_os = "macos")]
const PRIVILEGED_INSTALL: &str = r#"ident() { /usr/bin/stat -f %d:%i -- "$1" 2>/dev/null; }
there() { [ -e "$1" ] || [ -L "$1" ]; }
rn() { /usr/bin/osascript -l JavaScript -e "$rename" "$@" </dev/null >/dev/null 2>&1; }
cd -P -- "$parent" && [ -d "$name" ] && [ ! -L "$name" ] || exit 1
found=$(/usr/bin/stat -f '%d:%i %u:%g' -- "$name" 2>/dev/null) && [ "${found% *}" = "$app" ] || exit 69
owner=${found#* }
work=$(/usr/bin/mktemp -d .platevault-update.XXXXXXXX) && cd -P -- "$work" && here=$(ident .) || exit 1
cleanup() {
  status=$1
  trap - EXIT HUP INT TERM
  keep=
  if [ -n "$renaming" ]; then
    for entry in previous.app "unpacked/$bundle"; do
      there "$entry" || continue
      id=$(ident "$entry")
      if [ "$id" = "$new" ] || { [ -n "$done" ] && [ "$id" = "$app" ]; }; then
        /bin/rm -rf -- "$entry"
      elif [ "$id" = "$app" ]; then
        keep=$entry status=68
      else
        [ -n "$keep" ] || keep=$entry
        case "$status" in 68|71) ;; *) status=69;; esac
      fi
    done
  fi
  if [ -z "$keep" ]; then
    /bin/rm -rf -- unpacked previous.app
    cd -P .. && [ "$(ident "$work")" = "$here" ] && /bin/rmdir -- "$work"
    exit "$status"
  fi
  /bin/rmdir unpacked 2>/dev/null
  /bin/chmod 755 .
  printf 'kept:%s/%s/%s' "$parent" "$work" "$keep" >&2
  exit "$status"
}
trap 'cleanup $?' EXIT
trap 'exit 1' HUP INT TERM
[ "$(/usr/bin/stat -f %z -- "$archive" 2>/dev/null)" = "$size" ] || exit 70
digest=$(/usr/bin/shasum -a 256 < "$archive") || exit 1
[ "$digest" = "$sha256  -" ] || exit 65
/bin/mkdir unpacked && /usr/bin/tar -x --no-same-owner -z -f "$archive" -C unpacked || exit 1
[ -d "unpacked/$bundle" ] && [ ! -L "unpacked/$bundle" ] && new=$(ident "unpacked/$bundle") || exit 1
[ -z "$requirement" ] || /usr/bin/codesign --verify --deep --strict --test-requirement "=$requirement" "unpacked/$bundle" || exit 66
/usr/sbin/chown -hR "$owner" "unpacked/$bundle" || exit 1
[ "$(ident "../$name")" = "$app" ] || exit 69
renaming=yes
rn swap "unpacked/$bundle" "../$name"
case "$(ident "unpacked/$bundle")" in
"$app") done=yes; exit 0;;
"$new") ;;
*) exit 71;;
esac
rn excl "../$name" previous.app
there previous.app || exit 1
rn excl "unpacked/$bundle" "../$name"
there "unpacked/$bundle" || { done=yes; exit 0; }
rn excl previous.app "../$name"
there previous.app || exit 1
n=1
while [ "$n" -le "$kept_names" ]; do
  aside=$kept_head
  [ "$n" = 1 ] || aside="$aside $n"
  aside=$aside$kept_tail
  if ! there "../$aside"; then
    rn excl previous.app "../$aside"
    there previous.app && exit 68
    printf 'kept:%s/%s' "$parent" "$aside" >&2
    exit 67
  fi
  n=$((n + 1))
done
exit 68"#;

/// The renames of the privileged install: the shell has no command for an
/// exchange or an exclusive move, but `osascript` running this JavaScript
/// for Automation can call `renamex_np`. `swap A B` exchanges the two paths
/// like [`exchange`] (`RENAME_SWAP`, 2); `excl A B` moves `A` to `B` only
/// while nothing is at `B` (`RENAME_EXCL`, 4). Neither follows a link.
#[cfg(target_os = "macos")]
const RENAME_JXA: &str = r#"function run(argv) {
  ObjC.import("stdio");
  $.renamex_np(argv[1], argv[2], argv[0] === "swap" ? 2 : 4);
}"#;

/// `/usr/bin/osascript` with an empty environment but [`SAFE_PATH`]: what
/// `do shell script` runs, root included, inherits it, so root does not
/// start with the user's shell variables, such as `PERL5OPT` or exported
/// shell functions.
#[cfg(target_os = "macos")]
fn osascript() -> std::process::Command {
    let mut command = std::process::Command::new("/usr/bin/osascript");
    command.env_clear().env("PATH", SAFE_PATH);
    command
}

/// The install with administrator rights, for an app this user may not
/// rename: [`PRIVILEGED_INSTALL`] as root under `do shell script ... with
/// administrator privileges`, where macOS shows its own authorization
/// prompt.
#[cfg(target_os = "macos")]
#[derive(Debug)]
struct PrivilegedInstall {
    /// The installed app's directory, with every link resolved, and the app's
    /// name there.
    parent: PathBuf,
    name: OsString,
    /// The installed app's device and inode at launch, which the user context
    /// found again before it read the app's identity: root replaces only
    /// that entry.
    app: (u64, u64),
    /// The verified `.app.tar.gz`, as an absolute path with every link
    /// resolved, and the size and SHA-256 of the bytes that were verified.
    archive: PathBuf,
    size: u64,
    sha256: String,
    /// The app bundle's name in the archive.
    bundle: OsString,
    /// The installed app's designated requirement; `None` when it is ad-hoc
    /// signed or unsigned, as in [`install_bundle`].
    requirement: Option<String>,
    /// The [`kept_aside_name`]s a previous app that cannot be put back is
    /// kept under, next to the installed app, in the parts either side of
    /// their number ([`kept_aside_parts`]).
    kept: (OsString, OsString),
}

#[cfg(target_os = "macos")]
impl PrivilegedInstall {
    /// The privileged install of `payload`'s bundle, unpacked by the user
    /// context at `update`, over the app `launched` names, signed as
    /// `identity`, keeping a previous app it cannot put back named for
    /// `set_aside`.
    fn new(
        launched: &LaunchedBundle,
        payload: &Payload<'_>,
        update: &Path,
        identity: &Identity,
        set_aside: &str,
    ) -> Result<Self, UpdateError> {
        Self::of(
            &launched.path,
            launched.id,
            payload.path(),
            (payload.size(), payload.sha256()),
            update,
            identity,
            set_aside,
        )
    }

    /// [`Self::new`] for the verified archive at `archive`, which was
    /// `size` bytes long and hashed to `sha256`. Refused when `installed` is
    /// no longer the entry `pinned` names, the one launched: the identity
    /// check, the unpack and the failed swap may have taken seconds, in which
    /// the user could drag another bundle in.
    fn of(
        installed: &Path,
        pinned: (u64, u64),
        archive: &Path,
        (size, sha256): (u64, &str),
        update: &Path,
        identity: &Identity,
        set_aside: &str,
    ) -> Result<Self, UpdateError> {
        if !still_at(installed, pinned)? {
            return Err(app_replaced(installed, Vec::new()));
        }
        let (parent, name) = resolved_location(installed)?;
        let archive = fs::canonicalize(archive)?;
        let bundle = update.file_name().ok_or_else(|| {
            UpdateError::Install(format!("{} has no file name", update.display()))
        })?;
        Ok(Self {
            parent,
            name,
            app: pinned,
            archive,
            size,
            sha256: sha256.to_owned(),
            bundle: bundle.to_os_string(),
            requirement: match identity {
                Identity::Designated(requirement) => Some(requirement.clone()),
                Identity::AdHoc | Identity::Unsigned => None,
            },
            kept: kept_aside_parts(installed, set_aside),
        })
    }

    /// Run the install as root once the user authorized it in a dialog that
    /// says `prompt`.
    fn run(&self, prompt: &str) -> Result<(), UpdateError> {
        let output =
            osascript().arg("-e").arg(administrator_script(&self.command(), prompt)).output()?;
        if output.status.success() {
            return Ok(());
        }
        Err(self.failure(String::from_utf8_lossy(&output.stderr).trim()))
    }

    /// The shell command that runs as root: [`PRIVILEGED_INSTALL`] in a fresh
    /// `sh` whose environment holds [`SAFE_PATH`] and each value, and
    /// nothing else, whatever the shell that starts it was given.
    fn command(&self) -> String {
        self.command_with(RENAME_JXA)
    }

    /// [`Self::command`] with `rename` as the renames' script, which tests
    /// replace to make moves fail and to reach the fallback moves on APFS.
    fn command_with(&self, rename: &str) -> String {
        let text = |value: &OsString| sh_quote(&value.to_string_lossy());
        let path = |value: &Path| sh_quote(&value.to_string_lossy());
        let (dev, ino) = self.app;
        format!(
            "exec /usr/bin/env -i PATH={SAFE_PATH} parent={} name={} app={dev}:{ino} archive={} size={} sha256={} bundle={} requirement={} kept_head={} kept_tail={} kept_names={KEPT_NAMES} rename={} /bin/sh -c {}",
            path(&self.parent),
            text(&self.name),
            path(&self.archive),
            self.size,
            sh_quote(&self.sha256),
            text(&self.bundle),
            sh_quote(self.requirement.as_deref().unwrap_or_default()),
            text(&self.kept.0),
            text(&self.kept.1),
            sh_quote(rename),
            sh_quote(PRIVILEGED_INSTALL),
        )
    }

    /// The shell's exit status a failed run's `message` ends with, or
    /// [`USER_CANCELED`], in parentheses: `AppleScript` words it as
    /// `0:40: execution error: … (65)`.
    fn exit_status(message: &str) -> Option<i32> {
        message
            .rsplit_once('(')
            .and_then(|(_, status)| status.strip_suffix(')'))
            .and_then(|status| status.parse::<i32>().ok())
    }

    /// The entry the script kept, which `message` names after
    /// [`KEPT_MARKER`].
    fn kept_named(message: &str) -> Option<PathBuf> {
        message
            .split_once(KEPT_MARKER)
            .and_then(|(_, rest)| rest.rsplit_once(" ("))
            .map(|(kept, _)| PathBuf::from(kept))
    }

    /// The error a failed run's `message` stands for.
    fn failure(&self, message: &str) -> UpdateError {
        let status = Self::exit_status(message);
        let named = Self::kept_named(message);
        let not_restored = |kept: PathBuf| UpdateError::PreviousAppNotRestored {
            kept,
            cause: Box::new(UpdateError::Install(
                "the update could not be moved into place with administrator rights".to_owned(),
            )),
        };
        let changed = "before it could be installed with administrator rights";
        match status {
            Some(USER_CANCELED) => UpdateError::Permission(
                "the administrator prompt to move the update into place was cancelled".to_owned(),
            ),
            Some(PAYLOAD_CHANGED) => {
                UpdateError::Signature(format!("the update changed {changed}"))
            }
            Some(PAYLOAD_SIZE_CHANGED) => {
                UpdateError::Signature(format!("the update changed size {changed}"))
            }
            Some(IDENTITY_REFUSED) => UpdateError::Identity(format!(
                "the update is not signed by the identity of the installed app ({})",
                self.requirement.as_deref().unwrap_or_default()
            )),
            // Should the message not parse, the first name is where the
            // script kept it, and the installed app's directory is where its
            // own directory is.
            Some(KEPT_NEXT_TO_APP) => not_restored(named.unwrap_or_else(|| {
                let (mut first, tail) = self.kept.clone();
                first.push(tail);
                self.parent.join(first)
            })),
            Some(KEPT_IN_WORK_DIR) => not_restored(named.unwrap_or_else(|| self.parent.clone())),
            Some(APP_CHANGED) => {
                app_replaced(&self.parent.join(&self.name), named.into_iter().collect())
            }
            Some(OUTCOME_UNKNOWN) => UpdateError::Install(format!(
                "whether the update was moved into place with administrator rights could not be told{}",
                named.map_or_else(String::new, |kept| format!(
                    "; what was found is kept at {}",
                    kept.display()
                ))
            )),
            _ => UpdateError::Install(format!(
                "the update could not be moved into place with administrator rights: {message}"
            )),
        }
    }
}

/// `path`'s directory with every symbolic link resolved, and its name there:
/// the root script refuses a directory it does not find at that path.
#[cfg(target_os = "macos")]
fn resolved_location(path: &Path) -> Result<(PathBuf, OsString), UpdateError> {
    match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) => Ok((fs::canonicalize(dir)?, name.to_os_string())),
        _ => Err(UpdateError::Install(format!("{} has no directory", path.display()))),
    }
}

/// The `AppleScript` that runs `command` as root once the user authorized it
/// in a dialog that says `prompt`. `osascript` runs it in a process of its
/// own, so without the prompt macOS would say that "osascript" wants to make
/// changes (astro-plan-dwwup).
#[cfg(target_os = "macos")]
fn administrator_script(command: &str, prompt: &str) -> String {
    format!(
        "do shell script {} with prompt {} with administrator privileges",
        applescript_string(command),
        applescript_string(prompt)
    )
}

/// `text` as one `sh` word, whatever characters it holds.
#[cfg(target_os = "macos")]
fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// `text` as a string literal in `osascript`'s language.
#[cfg(target_os = "macos")]
fn applescript_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', r"\\").replace('"', "\\\""))
}

/// How many numbered names [`move_aside`], and root for a previous app it
/// cannot put back, try in one directory.
const KEPT_NAMES: u32 = 100;

/// `<name> (<set_aside>).app`, or `<name> (<set_aside> <number>).app` from 2
/// on: what a bundle kept aside during an update is called where it is
/// kept. `set_aside` is the user's word for that, not for what the bundle
/// is: it may be the previous app or whatever else was found in the app's
/// place (astro-plan-rx07l).
fn kept_aside_name(installed: &Path, set_aside: &str, number: u32) -> OsString {
    let (mut name, tail) = kept_aside_parts(installed, set_aside);
    if number > 1 {
        name.push(format!(" {number}"));
    }
    name.push(tail);
    name
}

/// [`kept_aside_name`] either side of the ` <number>` it takes from 2 on:
/// `<name> (<set_aside>` and `).app`, which the root script, which numbers
/// them alike, is given.
fn kept_aside_parts(installed: &Path, set_aside: &str) -> (OsString, OsString) {
    let mut head = installed.file_stem().unwrap_or_default().to_os_string();
    head.push(format!(" ({set_aside}"));
    let mut tail = OsString::from(")");
    if let Some(extension) = installed.extension() {
        tail.push(".");
        tail.push(extension);
    }
    (head, tail)
}

/// Where and under what name [`move_aside`] keeps an entry that came out of
/// the app's path: next to the installed app, or else in `fallback_dir` (the
/// home folder), named for `set_aside` ([`kept_aside_name`]).
#[derive(Clone, Copy, Debug)]
struct KeepAside<'a> {
    set_aside: &'a str,
    fallback_dir: Option<&'a Path>,
}

/// After a failed swap, where the launched app is kept when it is no longer
/// at its path, `None` when it is ([`still_at`]). Whatever else is at the
/// app's path does not count as the app back in place. Every
/// entry at `left`, the two places in `staging` a swap moves things to, that
/// is not the update (`update_id`) is kept aside by [`keep_all_but`], so
/// nothing is deleted with `staging`: the launched app, should it not have
/// gone back, and anything else found there.
fn keep_backup_if_not_restored(
    launched: &LaunchedBundle,
    staging: tempfile::TempDir,
    left: [&Path; 2],
    update_id: (u64, u64),
    aside: KeepAside<'_>,
) -> Option<PathBuf> {
    let installed = launched.path.as_path();
    let restored = still_at(installed, launched.id).unwrap_or(false);
    let kept = keep_all_but(installed, staging, left, update_id, aside);
    let previous = kept.iter().find(|kept| entry_id(kept).is_ok_and(|id| id == launched.id));
    if restored || previous.is_none() {
        if !kept.is_empty() {
            tracing::warn!(
                ?kept,
                restored,
                "the failed swap left entries in staging that are not the update; they are kept"
            );
        }
        return None;
    }
    previous.cloned()
}

/// Move `entry`, which came out of the app's path at `installed` and must not
/// be deleted, out of the staging dir, which is deleted on drop and sits in
/// the system temp dir that macOS empties on its own: next to `installed`, or
/// into `aside`'s fallback dir (the home folder) when that is not writable,
/// under the first [`kept_aside_name`] not taken there. Where it went; `None`
/// when neither worked.
fn move_aside(installed: &Path, entry: &Path, aside: KeepAside<'_>) -> Option<PathBuf> {
    [installed.parent(), aside.fallback_dir]
        .into_iter()
        .flatten()
        .find_map(|dir| move_into(dir, installed, aside.set_aside, entry))
}

/// Move `entry` into `dir` under the first free [`kept_aside_name`] for
/// `installed` and `set_aside`, never onto anything already there; `None`
/// when `dir` takes none of them.
fn move_into(dir: &Path, installed: &Path, set_aside: &str, entry: &Path) -> Option<PathBuf> {
    for number in 1..=KEPT_NAMES {
        let kept = dir.join(kept_aside_name(installed, set_aside, number));
        match rename_noreplace(entry, &kept) {
            Ok(()) => return Some(kept),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                tracing::debug!(%error, dir = %dir.display(), "cannot keep the entry here");
                return None;
            }
        }
    }
    None
}

/// The macOS installer over an explicit launched bundle, for tests.
#[cfg(test)]
pub struct BundleInstaller<C> {
    pub launched: LaunchedBundle,
    pub signing: C,
}

#[cfg(test)]
impl<C: CodeSigning> Installer for BundleInstaller<C> {
    fn install(
        &self,
        mut payload: Payload<'_>,
        _mode: InstallMode,
        wording: &InstallWording,
    ) -> Result<Installed, UpdateError> {
        install_bundle(&self.launched, &mut payload, &self.signing, wording)
    }
}

#[cfg(test)]
mod tests;
