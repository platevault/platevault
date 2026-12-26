# Cross-platform path safety matrix (2026-10-16)

> How the path code that `platevault-core` depends on behaves on macOS, Windows
> and Linux: `fs_pathsafe` (`crates/fs/pathsafe`) and `safe-filename`
> (`crates/safe-filename`), declared at `crates/platevault-core/Cargo.toml:15`
> and `:17`, plus the core code that applies them. Describes merged `main`
> at `5732db81`. Spec 001 T100 (bead `astro-plan-cyku`). Setup for a Windows
> machine lives in `windows-native-rust-dev.md`.

## How to read the tables

- **Code** and **Test** cite `file:line` ranges at merged `main` `5732db81`. Paths are relative to `crates/` unless they start with `docs/` or `apps/`.
- **Status** says where each cited test runs.
  - *all*: no platform gate, so it runs in every Stage A job (Windows, Linux, macOS; see `testing.md`).
  - *unix*: `#[cfg(unix)]`, so macOS and Linux only.
  - *Windows only*, *Linux only*, *macOS only*: gated to that platform.
  - *ignored*: `#[ignore]`, run by hand only.
  - **UNTESTED**: no test exercises the behaviour on that platform.
- Platform columns state what the code does there. Where the behaviour comes from
  the operating system rather than PlateVault, the cell says so.

## What platevault-core calls

| Dependency | Entry point | Core call sites |
|---|---|---|
| `safe-filename` | `sanitize_token_value` | `platevault-core/src/layout.rs:38-42`, used for Project, run and chosen folder names at `platevault-core/src/layout.rs:176-179` |
| `safe-filename` (through `patterns`) | `resolve_pattern_str` | naming templates at `platevault-core/src/naming.rs:156` and `:166`; `patterns/src/resolver.rs:23` imports the sanitiser |
| `fs_pathsafe` | `is_link_or_junction_metadata` | every no-follow check: `platevault-core/src/inventory.rs:101,160,296,339,478,575,669,676`, `platevault-core/src/inventory/identity.rs:305`, `platevault-core/src/import.rs:1525`, `platevault-core/src/custody.rs:96`, `platevault-core/src/prepare.rs:1469,1591,1833`, `platevault-core/src/results.rs:193,220`, `platevault-core/src/storage/cleanup.rs:1198` |
| `fs_pathsafe` | `create_symlink` | link probe `platevault-core/src/prepare.rs:1044`, Linked View entries `platevault-core/src/prepare.rs:2047` |

Core does not call the `fs_pathsafe` walkers, `contain` or `export_dest`. Other
crates do; section 6 covers them so the crate is described in full.

## 1. Generated folder and file names

Every rule here runs the same on all three platforms. The Windows rules apply
everywhere so a name made on one machine can be opened on another.

| # | Behaviour | macOS | Windows | Linux | Code | Test | Status |
|---|---|---|---|---|---|---|---|
| N1 | Unicode normalization | Output is NFC. APFS compares names normalization-insensitively, so an NFC name matches its NFD twin (OS behavior). | Output is NFC. NTFS stores the code points given. | Output is NFC. ext4 stores the bytes given. | `safe-filename/src/lib.rs:94-97` | `safe-filename/src/lib.rs:256-259` (NFD input is asserted to compose to NFC) | all |
| N2 | Below U+0020 and U+0080-U+009F, soft hyphen, zero-width, bidi overrides, VS1-VS16 (U+FE00-U+FE0F) and BOM are removed. U+007F DELETE is kept. Supplementary variation selectors U+E0100-U+E01EF are kept. | same | same | same | `safe-filename/src/lib.rs:60-87` | `safe-filename/src/lib.rs:249-266`, `:384-388`, `:430-440` (no test asserts C1 removal, U+007F preservation, or supplementary-selector preservation) | all |
| N3 | The token sanitizer maps `: ? * / \` to `_`. The implementation also maps `" < > |` to `_`, but the tests do not assert each of those mappings directly. | same | same | same | `safe-filename/src/lib.rs:100-122` | `safe-filename/src/lib.rs:273-287` (direct cases for `: \ ? * /`); `:480-493` (property invariant excludes reserved characters) | implemented on all platforms; explicit `" < > |` cases **UNTESTED** |
| N4 | A value never adds a path level: `/` and `\` inside a value become `_`; pattern literals are split on `/` before each piece is sanitised | same | same | same | `safe-filename/src/lib.rs:111-118`; `patterns/src/resolver.rs:233-239` | `safe-filename/src/lib.rs:274-287`, `:290-295`; `patterns/src/resolver.rs:821-827`, `:844-849` | all |
| N5 | Leading and trailing dots and whitespace are trimmed; a value with nothing left is an error, never an empty segment | same | same (Windows refuses a trailing dot or space) | same | `safe-filename/src/lib.rs:119-122`, `:217-224` | `safe-filename/src/lib.rs:278-280`, `:430-440` | all |
| N6 | `.` and `..` are refused, before trimming could hide them; the assembled pattern path is checked again | same | same | same | `safe-filename/src/lib.rs:134-138`, `:217-221`; `patterns/src/resolver.rs:258-266` | `safe-filename/src/lib.rs:300-312`, `:390-394`; `patterns/src/resolver.rs:805-813`; the core-level save/preview checks at `platevault-core/tests/naming.rs:124-164` | all |
| N7 | Device names `CON PRN AUX NUL COM1-9 LPT1-9` are refused, any case, on the text before the first dot (`CON.fits`, `nul.xisf`), including names assembled from a literal and a token | same | same | same | `safe-filename/src/lib.rs:143-169`; `patterns/src/resolver.rs:249-267` | `safe-filename/src/lib.rs:316-342`, `:443-448`; `patterns/src/resolver.rs:545-550`, `:870-873`; `platevault-core/tests/naming.rs:124-164` | all |
| N7a | Windows device names with superscript digits (`COM¹`, `COM²`, `COM³`, `LPT¹`, `LPT²`, `LPT³`) are refused in any case, with an extension and with trailing dots or spaces. | same | same; Windows reserves these names in every folder ([Microsoft: Naming Files](https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file)) | same | `safe-filename/src/lib.rs:143-169` | `safe-filename/src/lib.rs:316-342`, `:402-415` | all |
| N8 | Mixed-script values are refused unless the scripts are only Latin and Greek (Bayer names such as `α Centauri`). A value that `unicode-security` resolves to one augmented script also passes: Han with Hiragana or Katakana (Japanese, `冬の雪`), Han with Hangul (Korean, `日出은`) and Han with Bopomofo are accepted | same | same | same | `safe-filename/src/lib.rs:174-200`, with the single-script check at `:196`; `unicode-security` 0.1.2 `src/mixed_script.rs:21-50`, `:188-190` | Latin/Greek and Cyrillic: `safe-filename/src/lib.rs:348-372`, `:450-454`; the CJK combinations: none | all; CJK combinations **UNTESTED** |
| N9 | Naming-template paths: at most 200 UTF-8 bytes per segment and 200 characters for the whole relative path | same; the OS allows 255 bytes per name | same; the OS allows 255 UTF-16 units per name | same; the OS allows 255 bytes per name | `patterns/src/resolver.rs:42-57`, `:249-283` | `patterns/src/resolver.rs:575-591`; `platevault-core/tests/naming.rs:166-184` | all |
| N10 | Project, run and chosen folder names (`layout::segment`) pass the same sanitiser but have **no length cap**; the `" Results"` and `" (rev N)"` suffixes are added after sanitising | same | same | same | `platevault-core/src/layout.rs:32-58`, `:176-179` | no core test feeds `layout::segment` a refused name; the sanitiser is covered by N1-N8 | **UNTESTED** in platevault-core |
| N11 | Full path length: the 200-character cap covers the relative part only; the destination root adds to it. Core adds no `\\?\` prefix of its own | 1024-byte `PATH_MAX` | paths over 260 characters depend on path handling by Rust's standard library and the processing tool that opens the folder | 4096-byte `PATH_MAX` | none in core | none | **UNTESTED** (WIN-5) |

## 2. Links, junctions and reparse points

`is_link_or_junction_metadata` answers true for a symlink on every platform and,
on Windows, for any entry with `FILE_ATTRIBUTE_REPARSE_POINT`, which covers
junctions and reparse-point kinds `is_symlink()` does not classify.

| # | Behaviour | macOS | Windows | Linux | Code | Test | Status |
|---|---|---|---|---|---|---|---|
| L1 | Classify an entry from `symlink_metadata` | symlink | symlink, junction or other reparse point | symlink | `fs/pathsafe/src/lib.rs:62-75` | symlink: `fs/pathsafe/src/lib.rs:592-603`; Unix directory skip: `:604-627`; junction: `:651-688` | symlink all; directory skip unix; junction Windows only |
| L2 | `is_link_or_junction` fails closed: absent is "not a link", any other stat error is "link" | same | same | same | `fs/pathsafe/src/lib.rs:47-52` | `fs/pathsafe/tests/fail_closed.rs:16-35`, `:37-41`; `fs/pathsafe/tests/proptest_pathsafe.rs:42-47` | unix (whole file is `cfg(unix)`); proptest all |
| L3 | The inventory walker records a link or junction as an issue, "link or junction not followed", and keeps that path uncertain | symlink tested | junction handled by L1 | symlink tested | `platevault-core/src/inventory.rs:478-484` | `platevault-core/tests/inventory.rs:474-525`, `:527-575` (Unix) | unix; Windows junction **UNTESTED** (WIN-1) |
| L4 | A location root that is itself a link or junction is refused; linked ancestors such as macOS `/var` are allowed. On Windows the no-follow handle also refuses a reparse point | same | same, plus handle check | same | `platevault-core/src/inventory/identity.rs:275-279`, `:305-312`, `:838-851` | none | **UNTESTED** (WIN-2) |
| L5 | A retry scope that passes through a link is refused | same | same | same | `platevault-core/src/inventory.rs:292-307` | `platevault-core/tests/inventory.rs:718-724` | unix; Windows **UNTESTED** |
| L6 | A queued folder counts only while it still carries the stamp recorded when it was queued, checked before and after its listing, before and after a header read, and before its queued subfolders are accepted: a drive mounted over it or a folder restored in its place mid-scan brings no other volume's files in, and the folder stays uncertain. A root that stops carrying its recorded stamp mid-scan or mid-lookup reports none of its files. Ancestors are not re-checked, and a folder that became a link between listing and read is out of scope (a deliberate local attacker, ADR-0010, `docs/adr/0010-threat-model.md`). Already delivered scan batches are not retracted when a later check fails; pending work is discarded | same | same | same | `platevault-core/src/inventory.rs` (`still_folder`, `Walk::list`, `Walk::parent_changed`, `list_folder`, `entry_at_with`) | `platevault-core/tests/inventory.rs` (`folder_replaced_after_listing_never_indexes_the_new_files`, `folder_restored_after_listing_never_walks_the_new_subfolders`); `platevault-core/src/inventory.rs` (`a_queued_folder_that_was_replaced_is_not_listed`, `a_root_replaced_during_a_lookup_leaves_the_entry_unobserved`) | unix; Windows **UNTESTED** |
| L7 | Creating a link: Unix `symlink`; Windows `symlink_file` only (no directory junctions); other targets return an error. Core probes the destination first and refuses Linked View with the reason when the probe fails | symlink | file symlink; needs the symlink privilege (Developer Mode or elevation, OS behaviour) | symlink | `fs/pathsafe/src/lib.rs:308-330`; `platevault-core/src/prepare.rs:1012-1045` | `fs/pathsafe/src/lib.rs:592-603`; `platevault-core/src/prepare.rs:3132-3161`, `:3163-3176` | all; Windows without privilege **UNTESTED** (WIN-3) |
| L8 | Hardlink mode: Unix checks same volume and read access; Windows always refuses with "cannot be checked on this platform" | checked | refused | checked | `platevault-core/src/prepare.rs:1603-1638` | none | **UNTESTED** (WIN-4) |
| L9 | Rebuilding a prepared link during archive works on macOS and Linux; Windows refuses and keeps the source | supported | refused | supported | `platevault-core/src/storage/archive.rs:1596-1611` | none for the Windows branch | Windows **UNTESTED** |
| L10 | Trashing a link moves the link, never its target | same | same | same | `platevault-core/src/custody.rs:95-97` | `platevault-core/tests/custody.rs:207-253` (Unix only) | unix; Windows **UNTESTED** |
| L11 | Stale link-probe entries are removed by exact prefix and age; a link is removed, never followed; folders are kept | same | same | same | `platevault-core/src/prepare.rs:1053-1069` | `platevault-core/src/prepare.rs:3181-3210` | unix |

## 3. Volumes, case and Unicode on disk

| # | Behaviour | macOS | Windows | Linux | Code | Test | Status |
|---|---|---|---|---|---|---|---|
| V1 | Each location records whether its volume compares names by case and by normalisation | APFS/HFS+: case from the volume personality, normalisation insensitive; FAT/exFAT: case insensitive, normalisation unknown; shares: both unknown | NTFS, ReFS, FAT, exFAT: case insensitive, normalisation sensitive; others unknown | ext2-4, XFS, Btrfs, F2FS: both sensitive; vfat/exFAT: case insensitive, normalisation unknown; shares: both unknown | `platevault-core/src/inventory/identity.rs:459-475`, `:508-509`, `:629-633`, `:688-689`, `:803-812` | share case only: `platevault-core/src/inventory/identity.rs:921`; the ignored `real_volume_*` tests in `platevault-core/src/inventory/identity.rs` probe the host volume but assert no case values | **UNTESTED** for real volumes. The fake volume fixes both to sensitive |
| V2 | Path equality uses the recorded values: either unknown means exact comparison; insensitive normalisation compares NFC; insensitive case compares lowercase | same | same | same | `platevault-model/src/lib.rs:314-337` | `platevault-core/tests/state_boundaries.rs:89-99` | all |
| V3 | A rescan matches a case or normalisation variant of a known asset only with the same size, mtime and a qualified file ID; path equivalence alone never adopts a record | same | same | same | `persistence/library/src/lib.rs:3746-3768` | `persistence/library/tests/catalog.rs:1151`, `:1227`, `:1258` | all |
| V4 | Names are kept as the OS gives them: Unix bytes or Windows UTF-16, never normalised or lossily converted | NFD name kept | NFD name kept; an unpaired surrogate survives the wire format | arbitrary bytes kept | `platevault-model/src/lib.rs:195-232` | `platevault-core/tests/inventory.rs:403-413`, `:465-466`; `platevault-core/tests/model.rs:79-94`; `platevault-core/tests/state_boundaries.rs:101-118` | all; the Linux byte name (`platevault-core/tests/inventory.rs:405-409`) and the Windows round trip (`platevault-core/tests/state_boundaries.rs:110-117`) run only on their OS |
| V5 | A stored path containing NUL is refused when rebuilt | same | same | same | `platevault-model/src/lib.rs:237-254` | none | **UNTESTED** |
| V6 | Image extensions match ASCII case-insensitively (`.FITS`, `.Xisf`) | same | same | same | `platevault-core/src/inventory.rs:775-779`; `platevault-core/src/import.rs:1693-1694` | none with an upper-case extension | **UNTESTED** |
| V7 | Results discovery skips dot-files, `Thumbs.db` and `desktop.ini`, any case | same | same | same | `platevault-core/src/results.rs:181-186` | none | **UNTESTED** |
| V8 | A scan never crosses into another volume mounted inside the root; that folder becomes an issue and an incomplete scope, so nothing under it is proven absent | a different device number: "a different volume is mounted here; not traversed", `IdentityConflict`; tested with a disk image | a volume mounted on a folder is a reparse point (OS behaviour), so the link branch records "link or junction not followed", `Unreadable`, before the device check runs; a scan scope through it is refused as passing through a link. Stamps carry no device number (`device: None`), so the device check cannot tell volumes apart and the reparse-point check is the only guard | a filesystem mounted inside has a different device number: `IdentityConflict`; a bind mount of the same filesystem keeps its device and is walked | `platevault-core/src/inventory.rs:296-301`, `:478-501`, `:619-623`; `platevault-core/src/inventory/identity.rs:168-185`; `fs/pathsafe/src/lib.rs:62-75` | `platevault-core/tests/inventory.rs:786-807` | macOS only, ignored (MAC-1); Windows and Linux **UNTESTED** (WIN-11, LNX-3) |
| V9 | A location root needs a remount-stable folder ID, so FAT and exFAT roots are refused; on Windows only NTFS qualifies, so ReFS is refused too | FAT, exFAT refused | only NTFS accepted | vfat, exFAT and unknown filesystems refused | `platevault-core/src/inventory/identity.rs:203-205`, `:322-331`, `:815` | `platevault-core/tests/inventory.rs:811-848` | macOS only, ignored (MAC-1); Windows and Linux **UNTESTED** (WIN-7, LNX-4) |

## 4. Roots, prefixes, separators and shares

| # | Behaviour | macOS | Windows | Linux | Code | Test | Status |
|---|---|---|---|---|---|---|---|
| P1 | A location root must be absolute and contain no `..` | `/` prefix | drive letter with `\`, or UNC; `C:foo` and `\foo` are relative (`Path::is_absolute`) | `/` prefix | `platevault-core/src/inventory/identity.rs:287-294` | `platevault-core/tests/inventory.rs:642-643` | all |
| P2 | Network addresses are refused before any filesystem call: any URL scheme of two or more characters, `//server/share`, `\\server\share`, `\\?\UNC\`, `\\.\UNC\`; `C:\`, `\\?\C:\` and `\\.\C:\` stay local | same | same | same | `platevault-model/src/volume.rs:38-71`; `platevault-core/src/inventory/identity.rs:284-286` | `platevault-model/src/volume.rs:86-118`; `platevault-core/src/inventory/identity.rs:1077-1083` | all |
| P3 | A share the OS mounted is identified by server and share, without the user; SMB and AFP names are lowercased, NFS paths keep their case | `smbfs`, `afpfs`, `nfs`, `webdav` | a mapped drive (`DriveType` 4) is Network; a `\\?\UNC\` root ends the volume query unqualified | `nfs`, `nfs4`, `cifs`, `smb3`; `serverino` decides stable file IDs | `platevault-core/src/inventory/identity.rs:492-511`, `:676-690`, `:706-727`, `:734`, `:753-760` | `platevault-core/src/inventory/identity.rs:917-936`, `:966-993`, `:996-1001` | all (parsers only); real Windows query **UNTESTED** (WIN-8) |
| P4 | An unmounted share reads Offline, never Missing; another share at the same path is a conflict | same | same | same | `platevault-core/src/inventory.rs:668-680` | `platevault-core/src/inventory/identity.rs:1042-1074` | all |
| P5 | A stored relative path refuses a prefix, a root and `..` | same | same | same | `platevault-model/src/lib.rs:262-270` | `platevault-core/tests/model.rs:68-77` | all |
| P6 | Stored paths keep the native separator (`\` on Windows); display text is a lossy rendering, never the identity | `/` | `\` | `/` | `platevault-model/src/lib.rs:221-232`, `:272-277` | `platevault-core/tests/inventory.rs:99-103` (helper builds native separators) | all |
| P7 | The inventory walker turns an unreadable or interrupted directory into an issue and an incomplete scope, never into absence; an unreadable scan scope ends the scan with an error | mode-000 folder tested | ACL denial handled by the same branch | mode-000 folder tested | `platevault-core/src/inventory.rs:409-459`, `:470-477` | `platevault-core/tests/inventory.rs:474-525`; `platevault-core/tests/state_boundaries.rs:73-86` | unix (denial assertions skip when run as root); Windows **UNTESTED** (WIN-10) |
| P8 | Results discovery lists unreadable folders and entries, skips links, and reports an unreadable root as unavailable | same | same | same | `platevault-core/src/results.rs:191-234` | none | **UNTESTED** |
| P9 | OS Trash refuses volumes where moving deletes at once | writable local APFS, HFS+, FAT and exFAT only; network volumes refused | fixed drives only, within the Recycle Bin size and policy; removable and network drives refused; UNC paths read as network | own freedesktop Trash: same-device Trash folder, created owner-only, `.trashinfo` paths escaped | `platevault-core/src/custody/trash.rs:155-176`, `:219-231`, `:345-468`, `:492-541`, `:551-552` | `platevault-core/src/custody/trash.rs:706`, `:724`, `:751-754`, `:758-760` | all for the classifiers; `:758-760` Linux only; real Recycle Bin and second-volume Trash **UNTESTED** (WIN-9, LNX-2) |

## 5. Current behavior

The D rows below describe merged `main` at `5732db81`. Their code and test references point to that commit. `real_files_under_reporting` records unreadable directories, interrupted listings and entries whose metadata cannot be read as unknown instead of dropping those paths. `real_dirs_under` still skips unreadable directories. This behavior does not change the `platevault-core` inventory walker.

## 6. fs_pathsafe parts platevault-core does not call

| # | Behaviour | macOS | Windows | Linux | Code | Test | Status |
|---|---|---|---|---|---|---|---|
| D1 | The walkers skip links unless following is on. `real_dirs_under(root, true)` returns `[root]`. With following on, the walker deduplicates directories by canonical path so a cycle ends. | same | same | same | `fs/pathsafe/src/lib.rs:160-188`, `:212-300` | `fs/pathsafe/src/lib.rs:604-649`; `fs/pathsafe/tests/fail_closed.rs:48-72`; `fs/pathsafe/tests/proptest_pathsafe.rs:198-214` | unix for symlink tests; junction Windows only (`fs/pathsafe/src/lib.rs:651-689`); proptests all |
| D2 | Unreadable directories, interrupted listings and entries whose metadata cannot be read are reported as unknown, never silently omitted. `real_dirs_under` still skips unreadable directories. | same | same | same | `fs/pathsafe/src/lib.rs:157-160`, `:172-188`, `:191-224`, `:226-279` | `fs/pathsafe/src/lib.rs:454-475`, `:477-502`, `:508-528`, `:533-554`, `:558-573` | injected listing/stat failures all; Unix permission tests may skip when run as root; no test for `real_dirs_under` skipping unreadable directories |
| D3 | `probe_root` tells a missing, non-directory, gated-link or unreadable root apart from an empty one | same | same | same | `fs/pathsafe/src/lib.rs:121-144` | `fs/pathsafe/src/lib.rs:416-445` | missing/non-directory/empty all; gated link Unix; unreadable root **UNTESTED** |
| D4 | Containment is lexical: the root and the joined path are normalised with `path-clean`, then compared by prefix; nothing follows links or touches the disk. Roots must be absolute, so on Windows they need a drive or UNC prefix | same | same | same | `fs/pathsafe/src/contain.rs:94-155`; `fs/pathsafe/src/test_support.rs:13-27` | `fs/pathsafe/src/contain.rs:211-310` | all |
| D5 | Export destination. The path must be absolute. Its final name cannot be `.`, `..` or a Windows device name on any platform. Validation canonicalizes the parent and refuses an existing destination. Writing uses a temporary file inside that canonical parent. `persist_noclobber` installs without replacement on Linux (`renameat2`/`RENAME_NOREPLACE`), macOS (`renameatx_np`/`RENAME_EXCL`) and Windows (`MoveFileExW` without `MOVEFILE_REPLACE_EXISTING`). When a Unix volume lacks this rename, the code tries `link_or_copy`. If the volume also lacks hard-link support, `copy_into_new` claims the name with `create_new` and copies. Readers can see that copy as it is written. A crash during the copy can leave it truncated. If copying fails and the destination still names the export's file, the function empties it when possible and returns `LeftUnfinished` with the canonical destination path. The error's `details.path` carries that path to the UI. The inode check only shapes the report. A concurrent swap after the check can cause the error to report an entry that is no longer the export's. | same; APFS case variants are rejected | same | same; case variants remain distinct | `fs/pathsafe/src/export_dest.rs:60-101`, `:133-160`, `:212-242`, `:282-355`, `:358-399`; `app/errors/src/lib.rs:166-179` | `fs/pathsafe/src/export_dest.rs:557-601`, `:719-731`, `:761-795`, `:797-821`, `:824-884`, `:888-894`, `:896-922`; `app/errors/src/lib.rs:246-266` | existing-name refusals all; simulated fallback routes Unix; Windows case-variant tests Windows only; macOS APFS case variant **MANUAL** (MAC-2) |
| D6 | `wire_path` preserves a valid UTF-8 path's text except on Windows, where `\` becomes `/`; non-UTF-8 paths use lossy UTF-8. On macOS and Linux `\` remains a name character, distinct from `/`. Inbox scan and classify use this platform-correct wire text. Only on macOS/Linux does the scan retire an unconfirmed legacy row, and it does so only when it proves that row's old backslash-to-slash path stale. It keeps rows when it cannot account for the path, when a plan links the row, or when the same text names a current path. If old text collides with a real nested master, the scan refreshes that row from the nested master. If confirm finds a stale legacy master before planning, it deletes the row. On Windows, `retire_stale_master` returns false. | keeps `\` in names; retires proven-stale legacy rows | converts separators; no legacy rows to retire | keeps `\` in names; retires proven-stale legacy rows | `fs/pathsafe/src/lib.rs:336-384`, `:388-392`; `app/inbox/src/scan.rs:266-267`; `app/inbox/src/classify.rs:791-795`; `app/inbox/src/legacy_rows.rs:4-62`, `:103-188`, `:193-247`, `:242-300`; `apps/desktop/src-tauri/src/commands/inbox.rs:407-415` | `fs/pathsafe/src/lib.rs:692-758`; inbox scan tests: `app/inbox/src/scan.rs:1034-1077`, `:1085-1104`, `:1115-1138`, `:1149-1183`, `:1195-1231`, `:1241-1264`. Integration tests: `apps/desktop/src-tauri/tests/inbox_scan_legacy_rows.rs:190-266`, `:287-384` | all for wire path; legacy retirement unix only; Windows wire test Windows only |

## 7. Manual verification checklist

Run on a real machine; record the result, date and build next to each item.
Item ids: WIN Windows, LNX Linux, MAC macOS. The row id in brackets is the
matrix row the item proves.

### Windows (NTFS system drive unless stated)

- [ ] **WIN-1 (L3)** In a capture location, run `mklink /J linked C:\Elsewhere`
  with a FITS file in `C:\Elsewhere`. Scan. Expect an issue at `linked` reading
  "link or junction not followed" and no file from `C:\Elsewhere` in the results.
- [ ] **WIN-2 (L4)** Register a junction itself as a location root. Expect
  `invalid_input`, "location root is a link or junction".
- [ ] **WIN-3 (L7)** With Developer Mode off and a standard account, review a
  preparation. Expect Linked View (symlink) refused with the OS reason and Copy
  offered. Turn Developer Mode on and repeat: expect Linked View offered and each
  prepared entry a file symlink (`dir /AL`).
- [ ] **WIN-4 (L8)** Choose hardlink mode. Expect "hardlink eligibility … cannot
  be checked on this platform; choose another mode".
- [ ] **WIN-5 (N11)** Choose an output parent deep enough that a prepared file
  path exceeds 260 characters, with long paths disabled in the registry. Prepare
  with Copy. Record whether PlateVault writes the files and whether the
  processing tool opens them.
- [ ] **WIN-6 (N7a)** Name a run `COM¹` and review its preparation. Expect
  PlateVault to refuse the reserved device name during review, before folder
  creation; this is already automated by N7a's all-platform tests.
- [ ] **WIN-7 (V9)** Register a root on an NTFS USB disk, an exFAT USB disk and
  a ReFS volume if one exists. Expect NTFS accepted; exFAT and ReFS refused with
  "no remount-stable folder ID".
  In Import's Add existing library folder, the refusal arrives as
  `identity_conflict` with the typed reason `no_stable_folder_id`; the dialog
  explains it and offers Import from that folder instead (STO-IMP-FR-01).
- [ ] **WIN-8 (P2, P3)** Register a folder on a mapped drive (`Z:\Astro`):
  expect volume kind Network. Register `\\server\share\Astro`: expect the
  network-address refusal before any file access.
- [ ] **WIN-9 (P9)** Move a reviewed entry to the Recycle Bin from a fixed
  drive, a USB stick and a mapped drive. Expect the fixed drive to work and the
  other two refused because Windows would delete at once. A USB disk that
  reports itself as fixed counts as fixed.
- [ ] **WIN-10 (P7)** Deny the current user read on a subfolder (`icacls sub
  /deny %USERNAME%:(RX)`). Scan. Expect an `unreadable` issue at that folder,
  an incomplete scope, and siblings reconciled.
- [ ] **WIN-11 (V8)** Mount a second volume (a USB disk or a VHD) on an empty
  NTFS folder inside a location root (`mountvol` or Disk Management). Put a FITS
  file on that volume. Scan. Expect an `unreadable` issue at that folder reading
  "link or junction not followed", no file from the mounted volume, and
  siblings reconciled.

### Linux (ext4 home unless stated)

- [ ] **LNX-1 (V4)** `cargo test -p platevault_core --test it
  progressive_scan_reports_real_headers_and_per_file_errors_without_writing`
  runs the byte-name branch. Then create a FITS file named with a `0xFF` byte in
  a location and scan in the app: expect it indexed and shown with a replacement
  character.
- [ ] **LNX-2 (P9)** Trash an entry on a second ext4 volume (expect
  `.Trash-$UID` at its top folder, mode 700) and on a vfat USB stick.
- [ ] **LNX-3 (V8)** Mount a USB disk on a folder inside a location root. Scan.
  Expect that folder as a boundary scope with `identity_conflict`.
- [ ] **LNX-4 (V9)** Register a root on a vfat and on an exFAT stick. Expect
  both refused.
- [ ] **LNX-5 (P3)** Register a folder on a CIFS mount with `serverino`, then
  remount with `noserverino`. Expect the second refused as a root without stable
  folder IDs.

### macOS

- [ ] **MAC-1 (V8, V9)** Run the ignored disk-image tests; they attach and
  detach images with `hdiutil`:
  `cargo test -p platevault_core --test it -- --ignored nested_foreign_volume_is_a_boundary_scope roots_without_stable_folder_ids_are_refused_before_any_batch`.
- [ ] **MAC-2 (D5)** On the default case-insensitive APFS volume, export the
  log to `export.JSON` in a folder holding `Export.json`. Expect the export to
  fail with “destination already exists”; verify `Export.json` is unchanged.
  `persist_noclobber` provides the no-replace race guard. This manual check
  verifies APFS's case-insensitive name comparison.

## 8. Verification record

On 2026-10-16, on macOS arm64 at `408b204d`, this command passed with no
failures. Only the two `hdiutil` tests in MAC-1 were ignored. The `unix` and
`all` rows ran; the Windows-only and Linux-only rows did not. This historical
record describes only the test run; the matrix behavior and code citations
above describe merged `main` at `5732db81`.

```bash
cargo test -p fs_pathsafe -p safe-filename -p patterns -p platevault_model \
  -p persistence_library -p platevault_core --no-fail-fast
```

`cargo nextest` was not installed on that machine, so `cargo test` ran the same
unit and integration tests.
