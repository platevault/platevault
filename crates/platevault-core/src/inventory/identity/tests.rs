// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

#[test]
fn mounted_shares_are_identified_by_server_and_share_without_the_user() {
    let smb = mac_share("smbfs", "//Astro@NAS.local/Captures", || Ok(true)).unwrap().unwrap();
    assert_eq!(smb.stable_id.as_deref(), Some("smb://nas.local/captures"));
    assert!(smb.file_ids_stable);
    assert_eq!(smb.case, PathSensitivity::Unknown);
    let other_user =
        mac_share("smbfs", "//guest;WORK@nas.local/CAPTURES/", || Ok(true)).unwrap().unwrap();
    assert_eq!(other_user.stable_id, smb.stable_id, "a remount as another user is the same share");
    assert!(!mac_share("smbfs", "//nas/Captures", || Ok(false)).unwrap().unwrap().file_ids_stable);
    let nfs = mac_share("nfs", "NAS:/export/Astro", || unreachable!()).unwrap().unwrap();
    assert_eq!(nfs.stable_id.as_deref(), Some("nfs://nas/export/Astro"));
    assert!(nfs.file_ids_stable);
    let dav =
        mac_share("webdav", "https://user@nas.local/dav/", || unreachable!()).unwrap().unwrap();
    assert_eq!(dav.stable_id.as_deref(), Some("webdav://nas.local/dav"));
    assert!(!dav.file_ids_stable, "WebDAV folder IDs are made per mount");
    assert!(mac_share("autofs", "map auto_home", || Ok(true)).unwrap().is_none());
    assert_eq!(share_address("smb", "//@/x"), None);
}

#[test]
fn network_mounts_get_a_per_share_per_mount_cache_handle() {
    let handle = |fstype, source, on: &str, dev: u32, fsid| {
        mac_network_handle(0, fstype, source, on, dev, fsid)
    };
    let a = handle("smbfs", "//Astro@NAS.local/Captures", "/Volumes/Captures", 7, [1, 2]).unwrap();
    // The id is the very stable id the probe records, so probe_keyed keeps the key.
    let probed = mac_share("smbfs", "//Astro@NAS.local/Captures", || Ok(true)).unwrap().unwrap();
    assert_eq!(Some(a.id.as_str()), probed.stable_id.as_deref());
    // Another share on the same server and mount device never collides.
    let b = handle("smbfs", "//Astro@NAS.local/Darks", "/Volumes/Darks", 7, [1, 2]).unwrap();
    assert_ne!(a, b);
    // The same address remounted (new device, fsid or mount point) misses.
    for other in [
        handle("smbfs", "//nas.local/captures", "/Volumes/Captures", 8, [1, 2]),
        handle("smbfs", "//nas.local/captures", "/Volumes/Captures", 7, [1, 3]),
        handle("smbfs", "//nas.local/captures", "/Volumes/Captures-1", 7, [1, 2]),
    ] {
        let other = other.unwrap();
        assert_eq!(other.id, a.id);
        assert_ne!(other.mount, a.mount);
    }
    // A local mount, or a file system with no share identity, is never keyed here.
    assert!(mac_network_handle(MNT_LOCAL, "smbfs", "//nas/x", "/m", 1, [0, 0]).is_none());
    assert!(handle("autofs", "map auto_home", "/home", 1, [0, 0]).is_none());
    assert!(handle("smbfs", "//@/x", "/m", 1, [0, 0]).is_none());
}

#[test]
fn a_failed_smbutil_probe_is_an_error_not_a_no() {
    let failed = mac_share("smbfs", "//nas/Captures", || Err("smbutil exited 1".into()));
    assert_eq!(failed.unwrap_err(), "smbutil exited 1");
}

/// One share as macOS 13+ `smbutil statshares -f json` prints it: every
/// capability a JSON boolean (`SMBClient` 382+ `display_json`).
fn modern_share(name: &str, file_ids: Option<serde_json::Value>) -> serde_json::Value {
    let mut share = serde_json::json!({
        "share_name": name,
        "SERVER_NAME": "nas.local",
        "USER_ID": 501,
        "SMB_NEGOTIATE": ["SMBV_NEG_SMB3_ENABLED"],
        "SMB_VERSION": "SMB_3.1.1",
        "SMB_SHARE_TYPE": "DISK",
        "SIGNING_SUPPORTED": true,
        "OS_X_SERVER": false,
        "SESSION_RECONNECT_TIME": "0:0",
    });
    if let Some(value) = file_ids {
        share["FILE_IDS_SUPPORTED"] = value;
    }
    share
}

/// One share as macOS 12 prints it: a set capability is the string
/// `"TRUE"`, an unset one is left out (`SMBClient` 286/287).
fn macos12_share(name: &str, file_ids: bool) -> serde_json::Value {
    let mut share = serde_json::json!({
        "share_name": name,
        "SERVER_NAME": "nas.local",
        "USER_ID": "501",
        "SMB_NEGOTIATE": ["AUTO_NEGOTIATE"],
        "SMB_VERSION": "SMB_3.0.2",
        "SMB_SHARE_TYPE": "DISK",
        "SIGNING_SUPPORTED": "TRUE",
    });
    if file_ids {
        share["FILE_IDS_SUPPORTED"] = "TRUE".into();
    }
    share
}

fn listing(shares: &[serde_json::Value]) -> String {
    serde_json::to_string_pretty(shares).unwrap()
}

#[test]
fn smb_servers_qualify_folders_only_when_they_report_file_ids() {
    // Apple's exact layout: NSJSONSerialization pretty-printed, sorted.
    let apple =
        "[\n  {\n    \"FILE_IDS_SUPPORTED\" : true,\n    \"SERVER_NAME\" : \"nas.local\",\n    \
                 \"SMB_VERSION\" : \"SMB_3.1.1\",\n    \"USER_ID\" : 501,\n    \
                 \"share_name\" : \"Captures\"\n  }\n]";
    assert_eq!(smb_file_ids(apple), Ok(true));
    assert_eq!(smb_file_ids(&apple.replace("true", "false")), Ok(false));
    let yes = listing(&[modern_share("Captures", Some(true.into()))]);
    assert_eq!(smb_file_ids(&yes), Ok(true));
    let no = listing(&[modern_share("Captures", Some(false.into()))]);
    assert_eq!(smb_file_ids(&no), Ok(false));
    assert_eq!(smb_file_ids(&listing(&[macos12_share("Captures", true)])), Ok(true));
    assert_eq!(smb_file_ids(&listing(&[macos12_share("Captures", false)])), Ok(false));
}

#[test]
fn no_share_name_is_read_as_the_capability() {
    for name in [" Captures", "FILE_IDS_SUPPORTED", " FILE_IDS_SUPPORTED", "TRUE", "\n  x "] {
        for supported in [true, false] {
            let modern = listing(&[modern_share(name, Some(supported.into()))]);
            assert_eq!(smb_file_ids(&modern), Ok(supported), "{name:?}");
            let macos12 = listing(&[macos12_share(name, supported)]);
            assert_eq!(smb_file_ids(&macos12), Ok(supported), "{name:?}");
        }
    }
    let mut server = modern_share("Captures", Some(false.into()));
    server["SERVER_NAME"] = "FILE_IDS_SUPPORTED".into();
    assert_eq!(smb_file_ids(&listing(&[server])), Ok(false));
}

#[test]
fn an_unexpected_listing_is_an_error_not_a_no() {
    let share = modern_share("Captures", Some(false.into()));
    let mut nameless = share.clone();
    nameless.as_object_mut().unwrap().remove("share_name");
    let bare = serde_json::json!([{ "share_name": "Captures" }]);
    let mut mixed = macos12_share("Captures", true);
    mixed["OS_X_SERVER"] = false.into();
    let text_table = format!(
        "\n{0}\n{1:30}{2:30}VALUE\n{0}\nCaptures\n{3:30}{4:30}FALSE\n\n{5}\n",
        "=".repeat(98),
        "SHARE",
        "ATTRIBUTE TYPE",
        "",
        "FILE_IDS_SUPPORTED",
        "-".repeat(98)
    );
    let full = listing(std::slice::from_ref(&share));
    let errors = [
        String::new(),
        "[\n\n]".into(),
        listing(&[share.clone(), share.clone()]),
        listing(&[modern_share("Captures", None)]),
        listing(&[nameless]),
        bare.to_string(),
        listing(&[mixed]),
        listing(&[modern_share("Captures", Some("TRUE".into()))]),
        listing(&[modern_share("Captures", Some(serde_json::Value::Null))]),
        listing(&[modern_share("Captures", Some(1.into()))]),
        text_table,
        full[..full.len() - 1].to_owned(),
        format!("{full}\nCaptures"),
        share.to_string(),
    ];
    for (index, listing) in errors.iter().enumerate() {
        assert!(smb_file_ids(listing).is_err(), "fixture {index}: {listing}");
    }
    let mut padded = macos12_share("Captures", false);
    padded["FILE_IDS_SUPPORTED"] = " TRUE ".into();
    assert!(smb_file_ids(&listing(&[padded])).is_err(), "Apple never pads the value");
}

#[test]
fn a_missing_key_is_a_no_only_in_a_complete_macos12_listing() {
    let incomplete_modern =
        r#"[{"share_name":"Captures","SMB_VERSION":"SMB_3.1.1","USER_ID":501}]"#;
    let without_user = r#"[{"share_name":"Captures","SMB_VERSION":"SMB_3.1.1"}]"#;
    let mut mixed = macos12_share("Captures", false);
    mixed["OS_X_SERVER"] = false.into();
    let mut user_number = macos12_share("Captures", false);
    user_number["USER_ID"] = 501.into();
    let mut no_user = macos12_share("Captures", false);
    no_user.as_object_mut().unwrap().remove("USER_ID");
    let mut legacy_true_no_user = macos12_share("Captures", true);
    legacy_true_no_user.as_object_mut().unwrap().remove("USER_ID");
    for (name, text) in [
        ("modern without the key", listing(&[modern_share("Captures", None)])),
        ("partial modern", incomplete_modern.to_owned()),
        ("no USER_ID", without_user.to_owned()),
        ("mixed", listing(&[mixed])),
        ("numeric USER_ID, no booleans", listing(&[user_number])),
        ("legacy object without USER_ID", listing(&[no_user])),
        ("legacy TRUE without USER_ID", listing(&[legacy_true_no_user])),
    ] {
        assert!(smb_file_ids(&text).is_err(), "{name}: {text}");
    }
    assert_eq!(smb_file_ids(&listing(&[macos12_share("Captures", false)])), Ok(false));
    assert_eq!(smb_file_ids(&listing(&[macos12_share("Captures", true)])), Ok(true));
    for supported in [true, false] {
        let modern = listing(&[modern_share("Captures", Some(supported.into()))]);
        assert_eq!(smb_file_ids(&modern), Ok(supported));
    }
}

#[test]
fn the_era_decides_which_file_id_value_is_valid() {
    use serde_json::{json, Value};
    // (value form, macOS 12 result, macOS 13+ result); None is absent.
    let forms = [
        ("bool true", Some(json!(true)), Err(()), Ok(true)),
        ("bool false", Some(json!(false)), Err(()), Ok(false)),
        ("\"TRUE\"", Some(json!("TRUE")), Ok(true), Err(())),
        ("other string", Some(json!("FALSE")), Err(()), Err(())),
        ("absent", None, Ok(false), Err(())),
        ("null", Some(Value::Null), Err(()), Err(())),
        ("number", Some(json!(1)), Err(()), Err(())),
        ("padded string", Some(json!(" TRUE ")), Err(()), Err(())),
    ];
    for (form, value, monterey, modern) in forms {
        for (era, user_id, want) in
            [("macOS 12", json!("501"), monterey), ("macOS 13+", json!(501), modern)]
        {
            let mut share = json!({
                "share_name": "Captures",
                "SMB_VERSION": "SMB_3.1.1",
                "USER_ID": user_id,
            });
            if let Some(value) = value.clone() {
                share["FILE_IDS_SUPPORTED"] = value;
            }
            let got = smb_file_ids(&listing(&[share])).map_err(|_| ());
            assert_eq!(got, want, "{era} with {form}");
        }
    }
    // No era at all, or a USER_ID of another type, is never a yes or a no.
    for user_id in [None, Some(json!(null)), Some(json!(true)), Some(json!([501]))] {
        for value in [None, Some(json!(true)), Some(json!(false)), Some(json!("TRUE"))] {
            let mut share = json!({"share_name": "Captures", "SMB_VERSION": "SMB_3.1.1"});
            if let Some(user_id) = user_id.clone() {
                share["USER_ID"] = user_id;
            }
            if let Some(value) = value {
                share["FILE_IDS_SUPPORTED"] = value;
            }
            assert!(smb_file_ids(&listing(&[share.clone()])).is_err(), "{share}");
        }
    }
}

#[test]
fn a_boolean_never_skips_the_era_check() {
    // r4: a string USER_ID beside a boolean mixes both formats, and a
    // boolean with no USER_ID has no era.
    let mut mixed = macos12_share("Captures", false);
    mixed["FILE_IDS_SUPPORTED"] = true.into();
    assert!(smb_file_ids(&listing(&[mixed])).is_err());
    let partial =
        r#"[{"share_name":"Captures","SMB_VERSION":"SMB_3.1.1","FILE_IDS_SUPPORTED":false}]"#;
    assert!(smb_file_ids(partial).is_err());
}

/// What a scan recorded for `source`, as `probe_volume` records it.
fn scanned(source: &str, ids: bool) -> VolumeIdentity {
    mac_share("smbfs", source, || Ok(ids)).unwrap().unwrap()
}

#[test]
fn a_held_smb_file_carries_the_recorded_file_id_answer_for_its_own_share() {
    for ids in [true, false] {
        let recorded = scanned("//astro@NAS.local/Captures", ids);
        // The held fd's f_mntfromname, remounted as another user.
        let held =
            held_mac_share("smbfs", "//guest;WORK@nas.local/CAPTURES/", Some(&recorded)).unwrap();
        assert_eq!(held, recorded, "apply reads what the scan recorded");
    }
    // No record: nothing is asked, so no stable file IDs.
    let unrecorded = held_mac_share("smbfs", "//nas.local/Captures", None).unwrap();
    assert!(!unrecorded.file_ids_stable);
}

#[test]
fn a_held_smb_file_on_another_share_is_refused() {
    let recorded = scanned("//astro@nas.local/Captures", true);
    for other in ["//astro@nas.local/Darks", "//astro@other.local/Captures"] {
        let refused = held_mac_share("smbfs", other, Some(&recorded)).unwrap_err();
        assert!(refused.contains("not the recorded share smb://nas.local/captures"), "{refused}");
    }
    // A recorded NFS volume never lends its answer to an SMB mount.
    let nfs = mac_share("nfs", "nas.local:/Captures", || unreachable!()).unwrap().unwrap();
    assert!(held_mac_share("smbfs", "//nas.local/Captures", Some(&nfs)).is_err());
}

#[test]
fn a_held_file_on_a_non_smb_share_answers_as_a_scan_does() {
    let unrelated = scanned("//nas.local/Captures", true);
    for (fstype, source) in [
        ("nfs", "NAS:/export/Astro"),
        ("afpfs", "//nas.local/Astro"),
        ("webdav", "https://nas.local/dav/"),
    ] {
        let scan = mac_share(fstype, source, || unreachable!()).unwrap().unwrap();
        for recorded in [None, Some(&unrelated), Some(&scan)] {
            assert_eq!(held_mac_share(fstype, source, recorded).unwrap(), scan, "{fstype}");
        }
    }
    assert!(held_mac_share("autofs", "map auto_home", None).is_err());
}

#[test]
fn macos_disk_info_classifies_removable_and_internal_disks() {
    let plist = "<plist><dict><key>Internal</key><true/><key>RemovableMedia</key><false/>\
                 <key>VolumeUUID</key><string>ABC</string><key>Nested</key><dict>\
                 <key>Internal</key><false/></dict></dict></plist>";
    let info = plist_values(plist);
    assert_eq!(info.get("Internal").map(String::as_str), Some("true"));
    assert_eq!(info.get("VolumeUUID").map(String::as_str), Some("ABC"));
    assert_eq!(mac_disk_kind(&info), VolumeKind::Local);
    let external = plist_values(&plist.replacen("<true/>", "<false/>", 1));
    assert_eq!(mac_disk_kind(&external), VolumeKind::Removable);
    let card = plist_values(
        &plist.replace("<key>RemovableMedia</key><false/>", "<key>RemovableMedia</key><true/>"),
    );
    assert_eq!(mac_disk_kind(&card), VolumeKind::Removable);
    let image = plist_values(&plist.replacen("<true/>", "<false/>", 1).replace(
        "<key>VolumeUUID</key>",
        "<key>BusProtocol</key><string>Disk Image</string>\
         <key>Ejectable</key><true/><key>VolumeUUID</key>",
    ));
    assert_eq!(image.get("BusProtocol").map(String::as_str), Some("Disk Image"));
    assert_eq!(mac_disk_kind(&image), VolumeKind::Local, "a mounted disk image");
    assert_eq!(MNT_LOCAL, 0x1000);
}

#[cfg(target_os = "macos")]
#[test]
fn a_bounded_query_returns_its_output_or_is_killed_at_its_deadline() {
    use std::process::Command;
    use std::time::{Duration, Instant};

    let mut echo = Command::new("/bin/echo");
    echo.arg("mounted");
    assert_eq!(run_bounded(echo, Duration::from_secs(5)).unwrap(), b"mounted\n");
    assert!(run_bounded(Command::new("/usr/bin/false"), Duration::from_secs(5)).is_err());

    let mut sleep = Command::new("/bin/sleep");
    sleep.arg("30");
    let started = Instant::now();
    let refused = run_bounded(sleep, Duration::from_millis(200)).unwrap_err();
    assert!(refused.starts_with("did not answer"), "{refused}");
    assert!(started.elapsed() < Duration::from_secs(5));

    // Output closed, process still running: the rest of the deadline
    // bounds the exit wait.
    let mut lingering = Command::new("/bin/sh");
    lingering.args(["-c", "exec >&-; exec sleep 30"]);
    let started = Instant::now();
    let refused = run_bounded(lingering, Duration::from_millis(300)).unwrap_err();
    assert!(refused.starts_with("did not answer"), "{refused}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn linux_mountinfo_names_network_shares_and_removable_disks() {
    let nfs = "36 25 0:52 / /mnt/nas rw,relatime shared:1 - nfs4 nas:/export/astro rw,vers=4.2";
    let entry = mount_entry(nfs, "0:52").unwrap();
    assert!(mount_entry(nfs, "0:53").is_none());
    let share = linux_share(&entry).unwrap();
    assert_eq!(share.stable_id.as_deref(), Some("nfs://nas/export/astro"));
    assert!(share.file_ids_stable);
    let cifs = "40 25 0:60 / /mnt/smb rw - cifs //NAS/Astro rw,vers=3.1.1,serverino,mapposix";
    let share = linux_share(&mount_entry(cifs, "0:60").unwrap()).unwrap();
    assert_eq!(share.stable_id.as_deref(), Some("smb://nas/astro"));
    assert!(share.file_ids_stable);
    let client_ids = cifs.replace("serverino", "noserverino");
    assert!(!linux_share(&mount_entry(&client_ids, "0:60").unwrap()).unwrap().file_ids_stable);
    let ext4 = "29 1 8:1 / / rw,relatime - ext4 /dev/sda1 rw,errors=remount-ro";
    assert!(linux_share(&mount_entry(ext4, "8:1").unwrap()).is_none());

    let usb = "/sys/devices/pci0000:00/0000:00:14.0/usb2/2-1/2-1:1.0/host0/block/sdb/sdb1";
    assert_eq!(sysfs_kind(usb, Some("0\n")), VolumeKind::Removable);
    assert_eq!(
        sysfs_kind("/sys/devices/virtual/block/mmcblk0/mmcblk0p1", Some("1\n")),
        VolumeKind::Removable
    );
    assert_eq!(
        sysfs_kind("/sys/devices/pci0000:00/nvme/nvme0n1/nvme0n1p2", Some("0\n")),
        VolumeKind::Local
    );
    assert_eq!(sysfs_kind("/sys/devices/pci0000:00/nvme0n1", None), VolumeKind::Local);
}

#[test]
fn windows_drive_types_name_removable_and_mapped_network_drives() {
    assert_eq!(windows_kind(3), Some(VolumeKind::Local));
    assert_eq!(windows_kind(6), Some(VolumeKind::Local), "RAM disk");
    assert_eq!(windows_kind(2), Some(VolumeKind::Removable));
    assert_eq!(windows_kind(5), Some(VolumeKind::Removable));
    assert_eq!(windows_kind(4), Some(VolumeKind::Network));
    assert_eq!(windows_kind(0), None, "DRIVE_UNKNOWN");
    assert_eq!(windows_kind(1), None, "DRIVE_NO_ROOT_DIR");
}

/// astro-plan-f2di3: the Win32 probe qualifies a folder on a host drive,
/// in its plain and its `\\?\` spelling alike, and refuses the same folder
/// reached through a share however that is spelled, as the CIM query did.
#[cfg(windows)]
#[test]
fn the_windows_probe_qualifies_a_drive_folder_and_refuses_its_share() {
    let dir = tempfile::tempdir().unwrap();
    let meta = fs::symlink_metadata(dir.path()).unwrap();
    let probed = probe_volume(dir.path(), &meta).unwrap();
    assert_eq!(probed.volume.filesystem, "ntfs", "{probed:?}");
    assert!(probed.volume.file_ids_stable);
    assert_eq!(probed.kind, VolumeKind::Local);
    assert_eq!(
        probed.volume.stable_id,
        RealVolumes.handle_volume(dir.path(), &meta).map(|handle| handle.id)
    );
    let verbatim = fs::canonicalize(dir.path()).unwrap();
    assert_eq!(probe_volume(&verbatim, &meta).unwrap().volume, probed.volume);

    let text = dir.path().to_str().unwrap();
    let (drive, rest) = (&text[..1], &text[2..]);
    for share in
        [format!(r"\\localhost\{drive}${rest}"), format!(r"\\?\UNC\localhost\{drive}${rest}")]
    {
        let refused = probe_volume(Path::new(&share), &meta).unwrap_err();
        assert_eq!(refused.code().as_str(), "identity_conflict", "{share}: {refused}");
    }
}

/// A drive letter mapped for one test, unmapped on drop.
#[cfg(windows)]
struct MappedDrive {
    name: String,
    unmap: fn(&str),
}

#[cfg(windows)]
impl Drop for MappedDrive {
    fn drop(&mut self) {
        (self.unmap)(&self.name);
    }
}

/// Map the first free letter of `letters` with `map`; `None` where the
/// runner maps none. Each test gets its own letters, as nextest runs them
/// at once and a mapping is shared by the logon session.
#[cfg(windows)]
fn map_drive(letters: &str, map: impl Fn(&str) -> bool, unmap: fn(&str)) -> Option<MappedDrive> {
    letters
        .chars()
        .map(|letter| format!("{letter}:"))
        .find(|name| {
            fs_volume_windows::drive_type(Path::new(&format!(r"{name}\")))
                .is_ok_and(|kind| kind == 1)
                && map(name)
        })
        .map(|name| MappedDrive { name, unmap })
}

/// A drive test the runner cannot set up skips off CI; on CI it fails, so
/// a green run proves it ran.
#[cfg(windows)]
fn skip_off_ci(why: &str) {
    assert!(std::env::var_os("CI").is_none(), "Windows CI must run this test, but {why}");
    eprintln!("skipped: {why}");
}

#[cfg(windows)]
fn quietly(program: &str, args: &[&str]) -> bool {
    std::process::Command::new(program)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// astro-plan-f2di3: a SUBST drive names a folder of another volume, not
/// a volume, so its root and the folders below it are refused, as the
/// `Win32_Volume` query found no volume for them. Below the root
/// `GetVolumePathNameW` already fails (`ERROR_DIRECTORY_NOT_SUBDIRECTORY`
/// on windows-latest); otherwise the `\\?\Volume{GUID}\` rule refuses it.
#[cfg(windows)]
#[test]
fn the_windows_probe_refuses_a_subst_drive() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("Captures")).unwrap();
    let target = dir.path().to_str().unwrap();
    let Some(drive) = map_drive(
        "PQRS",
        |name| quietly("subst", &[name, target]),
        |name| {
            let _ = quietly("subst", &[name, "/D"]);
        },
    ) else {
        skip_off_ci("the runner could not create a SUBST drive");
        return;
    };
    let meta = fs::symlink_metadata(dir.path()).unwrap();
    for root in [format!(r"{}\", drive.name), format!(r"{}\Captures", drive.name)] {
        let refused = probe_volume(Path::new(&root), &meta).unwrap_err();
        assert_eq!(refused.code().as_str(), "identity_conflict", "{root}: {refused}");
    }
    assert!(probe_volume(&dir.path().join("Captures"), &meta).is_ok(), "its target qualifies");
}

/// astro-plan-f2di3: a mapped network drive qualifies as a Network volume
/// with the serial its server reports, which the entry's handle reports
/// too, as the `Win32_LogicalDisk` fallback of the CIM query did.
#[cfg(windows)]
#[test]
fn the_windows_probe_qualifies_a_mapped_drive_as_a_network_volume() {
    let dir = tempfile::tempdir().unwrap();
    let text = dir.path().to_str().unwrap();
    let share = format!(r"\\localhost\{}$", &text[..1]);
    let Some(drive) = map_drive(
        "WXYZ",
        |name| quietly("net", &["use", name, &share]),
        |name| {
            let _ = quietly("net", &["use", name, "/delete", "/y"]);
        },
    ) else {
        skip_off_ci(&format!("the runner could not map {share}"));
        return;
    };
    let root = PathBuf::from(format!("{}{}", drive.name, &text[2..]));
    let meta = fs::symlink_metadata(&root).unwrap();
    let probed = probe_volume(&root, &meta).unwrap();
    assert_eq!(probed.kind, VolumeKind::Network, "{probed:?}");
    assert_eq!(
        probed.volume.stable_id,
        RealVolumes.handle_volume(&root, &meta).map(|handle| handle.id),
        "{probed:?}"
    );
}

#[test]
fn a_file_growing_while_its_id_is_read_is_observed_again_not_unreadable() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("light_002.fits");
    fs::write(&path, [0_u8; 2880]).unwrap();
    let meta = fs::symlink_metadata(&path).unwrap();
    assert!(unchanged_length(&meta, meta.len()).is_ok());
    let folder_meta = fs::symlink_metadata(folder.path()).unwrap();
    assert!(unchanged_length(&folder_meta, folder_meta.len() + 1).is_ok(), "folders differ");

    let kind = |error: &std::io::Error| file_id_error(&path, error).code().as_str();
    let grew = unchanged_length(&meta, meta.len() + 2880).unwrap_err();
    assert_eq!(kind(&grew), "identity_conflict", "a file still being written settles again");
    let elsewhere = std::io::Error::other("entry is not on the qualified volume");
    assert_eq!(kind(&elsewhere), "source_unavailable");
    let link = std::io::Error::new(std::io::ErrorKind::InvalidInput, "entry is a reparse point");
    assert_eq!(kind(&link), "invalid_input");
}

fn observation(stable_id: &str, kind: VolumeKind) -> RootObservation {
    let meta = fs::symlink_metadata(std::env::temp_dir()).unwrap();
    RootObservation {
        identity: FileIdentity {
            volume: VolumeIdentity {
                filesystem: "smbfs".into(),
                stable_id: Some(stable_id.into()),
                file_ids_stable: true,
                case: PathSensitivity::Unknown,
                normalization: PathSensitivity::Unknown,
            },
            file_id: Some("7".into()),
        },
        stamp: stamp(&meta),
        kind,
    }
}

#[test]
fn an_unmounted_share_reads_offline_and_another_share_conflicts() {
    let registered = observation("smb://nas/astro", VolumeKind::Network);
    let location = Location {
        id: uuid::Uuid::new_v4(),
        name: "NAS".into(),
        path: NativePath::from_path(Path::new("/mnt/nas")),
        role: crate::LocationRole::Captures,
        identity: registered.identity.clone(),
        decision_revision: 1,
        availability: crate::Availability::Available,
        free_bytes: None,
        used_bytes: None,
        low_space: None,
        last_observed_at: None,
        lifecycle: crate::LocationLifecycle::Active,
        volume_kind: VolumeKind::Network,
    };
    let root = Path::new("/mnt/nas");
    assert!(compare(&location, &registered, root).is_ok());
    let kind = |error: LibraryError| error.code().as_str();

    // The mount point folder left on the local disk: the share is unmounted.
    let mut left_behind = observation("LOCAL-UUID", VolumeKind::Local);
    left_behind.identity.volume.filesystem = "apfs".into();
    assert_eq!(kind(compare(&location, &left_behind, root).unwrap_err()), "source_unavailable");
    // Another share mounted there, or another folder on the share, is a conflict.
    let other = observation("smb://nas/other", VolumeKind::Network);
    assert_eq!(kind(compare(&location, &other, root).unwrap_err()), "identity_conflict");
    let mut replaced = observation("smb://nas/astro", VolumeKind::Network);
    replaced.identity.file_id = Some("8".into());
    assert_eq!(kind(compare(&location, &replaced, root).unwrap_err()), "identity_conflict");
    // A local location never reads a changed volume as merely offline.
    let local = Location { volume_kind: VolumeKind::Removable, ..location };
    assert_eq!(kind(compare(&local, &left_behind, root).unwrap_err()), "identity_conflict");
    assert!(!share_unmounted(VolumeKind::Local, VolumeKind::Local));
}

#[test]
fn share_addresses_are_refused_before_the_filesystem_is_touched() {
    for address in ["smb://nas/astro", "//nas/astro", "afp://nas/astro"] {
        let refused = observe(Path::new(address), &RealVolumes).err().unwrap();
        assert_eq!(refused.code().as_str(), "invalid_input", "{address}");
        assert!(refused.to_string().contains("mounts no share"), "{address}: {refused}");
    }
}

/// What a fake volume's handles report and what its probe answers.
struct Mounted {
    handle: Option<&'static str>,
    mount: &'static str,
    answer: &'static str,
    kind: VolumeKind,
    probes: usize,
}

impl Mounted {
    fn new(handle: Option<&'static str>, answer: &'static str) -> Self {
        Self { handle, mount: "m1", answer, kind: VolumeKind::Local, probes: 0 }
    }
}

struct FakeVolumes(std::sync::Arc<Mutex<Mounted>>);

impl VolumeProbe for FakeVolumes {
    fn probe(&self, _path: &Path, _meta: &Metadata) -> Result<Probed, LibraryError> {
        let mut mounted = self.0.lock().unwrap();
        mounted.probes += 1;
        Ok(Probed {
            volume: VolumeIdentity {
                filesystem: "apfs".into(),
                stable_id: Some(mounted.answer.into()),
                file_ids_stable: true,
                case: PathSensitivity::Unknown,
                normalization: PathSensitivity::Unknown,
            },
            kind: mounted.kind,
        })
    }

    fn handle_volume(&self, _path: &Path, _meta: &Metadata) -> Option<HandleVolume> {
        let mounted = self.0.lock().unwrap();
        let mount = mounted.mount.to_owned();
        mounted.handle.map(|id| HandleVolume { id: id.to_owned(), mount })
    }
}

#[test]
fn a_root_probe_is_reused_below_it_only_while_its_handles_report_the_probed_id() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("captures");
    let elsewhere = folder.path().join("elsewhere");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&elsewhere).unwrap();
    let frame = root.join("light_001.fits");
    fs::write(&frame, [0_u8; 2880]).unwrap();
    let meta = |path: &Path| fs::symlink_metadata(path).unwrap();
    let state = std::sync::Arc::new(Mutex::new(Mounted::new(Some("A"), "A")));
    let cache = VolumeCache::over(FakeVolumes(std::sync::Arc::clone(&state)));
    let set = |handle, answer| {
        let mut mounted = state.lock().unwrap();
        (mounted.handle, mounted.answer) = (handle, answer);
    };
    let probes = || state.lock().unwrap().probes;
    let volume = |path: &Path| volume_of(path, &meta(path), &cache).unwrap().stable_id;

    for _ in 0..3 {
        assert_eq!(volume(&root).as_deref(), Some("A"));
        assert_eq!(volume(&frame).as_deref(), Some("A"));
    }
    assert_eq!(probes(), 1, "the root and every frame below it share one probe");
    assert_eq!(volume(&elsewhere).as_deref(), Some("A"));
    assert_eq!(probes(), 2, "a folder outside the probed root is probed itself");

    set(Some("B"), "B");
    assert_eq!(volume(&frame).as_deref(), Some("B"), "a swapped volume is probed again");
    assert_eq!(volume(&root).as_deref(), Some("B"));
    assert_eq!(volume(&frame).as_deref(), Some("B"));
    assert_eq!(probes(), 4, "a frame probed alone is not kept; its root is");

    set(Some("C"), "D");
    assert_eq!(volume(&root).as_deref(), Some("D"));
    assert_eq!(volume(&root).as_deref(), Some("D"));
    assert_eq!(probes(), 6, "a probe answering another id than the handle is not kept");

    set(None, "A");
    assert_eq!(volume(&root).as_deref(), Some("A"));
    assert_eq!(volume(&root).as_deref(), Some("A"));
    assert_eq!(probes(), 8, "without a native volume id every lookup probes");
}

/// A filesystem UUID names a filesystem, not a disk: a clone mounted in
/// place of the cached disk reports the same UUID on another mount
/// instance, and is probed afresh rather than answered from the cache.
#[test]
fn an_equal_uuid_on_another_mount_instance_is_probed_afresh() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let meta = fs::symlink_metadata(root).unwrap();
    let state = std::sync::Arc::new(Mutex::new(Mounted::new(Some("A"), "A")));
    let cache = VolumeCache::over(FakeVolumes(std::sync::Arc::clone(&state)));
    let kind = || cache.probe(root, &meta).unwrap().kind;

    assert_eq!(kind(), VolumeKind::Local);
    assert_eq!(kind(), VolumeKind::Local);
    assert_eq!(state.lock().unwrap().probes, 1);
    {
        let mut mounted = state.lock().unwrap();
        (mounted.mount, mounted.kind) = ("m2", VolumeKind::Removable);
    }
    assert_eq!(kind(), VolumeKind::Removable, "the clone's own kind, not the cached one");
    assert_eq!(state.lock().unwrap().probes, 2);
    assert_eq!(kind(), VolumeKind::Removable);
    assert_eq!(state.lock().unwrap().probes, 2, "the clone's probe is kept for its mount");
}

/// A Linux volume as its native reads see it (the mount `statx` reports,
/// the UUID) and what its probe answers, with the real handle and key
/// rules (`linux_handle`, `linux_key`) between them.
#[cfg(target_os = "linux")]
struct LinuxMount {
    seen: Option<MountSeen>,
    uuid: Option<&'static str>,
    filesystem: &'static str,
    kind: VolumeKind,
    /// `false`: some sysfs input could not be read (`linux_block_kind`).
    complete: bool,
    /// A change the probe observes after the key was read.
    during_probe: Option<fn(&mut Self)>,
    probes: usize,
}

#[cfg(target_os = "linux")]
impl LinuxMount {
    fn on(seen: MountSeen, filesystem: &'static str) -> Self {
        Self {
            seen: Some(seen),
            uuid: Some("same-uuid"),
            filesystem,
            kind: VolumeKind::Local,
            complete: true,
            during_probe: None,
            probes: 0,
        }
    }
}

#[cfg(target_os = "linux")]
struct FakeLinux(std::sync::Arc<Mutex<LinuxMount>>);

#[cfg(target_os = "linux")]
impl VolumeProbe for FakeLinux {
    fn probe(&self, path: &Path, meta: &Metadata) -> Result<Probed, LibraryError> {
        self.probe_keyed(path, meta).map(|(probed, _)| probed)
    }

    fn handle_volume(&self, _path: &Path, _meta: &Metadata) -> Option<HandleVolume> {
        let mounted = self.0.lock().unwrap();
        linux_handle(mounted.seen?, mounted.uuid?.to_owned())
    }

    fn probe_keyed(
        &self,
        _path: &Path,
        _meta: &Metadata,
    ) -> Result<(Probed, Option<CacheKey>), LibraryError> {
        let mut mounted = self.0.lock().unwrap();
        let seen = mounted.seen;
        if let Some(change) = mounted.during_probe.take() {
            change(&mut mounted);
        }
        mounted.probes += 1;
        let probed = Probed {
            volume: VolumeIdentity {
                filesystem: mounted.filesystem.into(),
                stable_id: mounted.uuid.map(Into::into),
                file_ids_stable: true,
                case: PathSensitivity::Sensitive,
                normalization: PathSensitivity::Sensitive,
            },
            kind: mounted.kind,
        };
        let key = linux_key(seen, &probed, mounted.complete).map(CacheKey::new);
        drop(mounted);
        Ok((probed, key))
    }
}

/// Review 3 of astro-plan-ocyuc.8: an ext4 mount is unmounted and an
/// XFS filesystem with the same UUID on the same device is mounted at
/// the same path, and the kernel hands it the same reusable mount id
/// (30 to 30). Review 4: a reader that read the old mount's reusable id
/// could still meet the new mount's entry. So only a never-reused mount
/// id is cached; a reusable one is probed afresh on every lookup and
/// never enters the cache.
#[cfg(target_os = "linux")]
#[test]
fn a_reused_mount_id_never_answers_from_the_old_mount() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let meta = fs::symlink_metadata(root).unwrap();
    let run = |old: MountSeen, new: MountSeen| {
        let state = std::sync::Arc::new(Mutex::new(LinuxMount::on(old, "ext4")));
        let cache = VolumeCache::over(FakeLinux(std::sync::Arc::clone(&state)));
        let filesystem = || cache.probe(root, &meta).unwrap().volume.filesystem;
        assert_eq!(filesystem(), "ext4");
        assert_eq!(filesystem(), "ext4");
        let warm = state.lock().unwrap().probes;
        {
            let mut mounted = state.lock().unwrap();
            (mounted.seen, mounted.filesystem) = (Some(new), "xfs");
        }
        let now = filesystem();
        let kept = cache.roots.lock().unwrap().len();
        (warm, now, kept)
    };
    let reusable = |id| MountSeen { id, unique: false };
    let unique = |id| MountSeen { id, unique: true };

    let (warm, now, kept) = run(reusable(30), reusable(30));
    assert_eq!((warm, now.as_str(), kept), (2, "xfs", 0), "30 to 30: no hit, nothing kept");
    let (warm, now, kept) = run(reusable(30), reusable(47));
    assert_eq!((warm, now.as_str(), kept), (2, "xfs", 0), "a changed reusable id");
    let (warm, now, kept) = run(unique((1 << 32) + 30), unique((1 << 32) + 31));
    assert_eq!((warm, now.as_str(), kept), (1, "xfs", 2), "a unique id names the new mount");
}

/// Review 3 of astro-plan-ocyuc.8: sysfs cannot be read during one miss,
/// so that probe reports a removable disk as local. Its answer is not
/// kept, and the next lookup probes the disk afresh as removable.
#[cfg(target_os = "linux")]
#[test]
fn a_probe_that_could_not_read_sysfs_is_not_kept() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let meta = fs::symlink_metadata(root).unwrap();
    let mut mounted = LinuxMount::on(MountSeen { id: 1 << 40, unique: true }, "ext4");
    mounted.kind = VolumeKind::Removable;
    mounted.during_probe =
        Some(|mounted| (mounted.kind, mounted.complete) = (VolumeKind::Local, false));
    let state = std::sync::Arc::new(Mutex::new(mounted));
    let cache = VolumeCache::over(FakeLinux(std::sync::Arc::clone(&state)));
    let kind = || cache.probe(root, &meta).unwrap().kind;

    assert_eq!(kind(), VolumeKind::Local, "the fresh probe's own fallback");
    {
        let mut mounted = state.lock().unwrap();
        (mounted.kind, mounted.complete) = (VolumeKind::Removable, true);
    }
    assert_eq!(kind(), VolumeKind::Removable, "probed afresh, not answered from the cache");
    assert_eq!(kind(), VolumeKind::Removable);
    assert_eq!(state.lock().unwrap().probes, 2, "the complete probe is kept");
}

/// Review 4 of astro-plan-ocyuc.8: a USB disk whose `removable` flags
/// cannot be read is still removable, so Import lists it, and its probe
/// is not kept.
#[cfg(target_os = "linux")]
#[test]
fn a_usb_disk_with_no_readable_removable_flag_is_removable_and_not_kept() {
    use std::os::unix::fs::symlink;
    let sys = tempfile::tempdir().unwrap();
    let disk = |path: &str, wanted: &str| {
        let node = sys.path().join(path);
        fs::create_dir_all(&node).unwrap();
        fs::create_dir_all(sys.path().join("dev/block")).unwrap();
        symlink(&node, sys.path().join("dev/block").join(wanted)).unwrap();
        node
    };
    let usb = disk("devices/pci0000:00/usb2/2-1/2-1:1.0/host0/block/sda/sda1", "8:1");
    let nvme = disk("devices/pci0000:00/nvme/nvme0n1/nvme0n1p2", "259:2");
    let kind = |wanted| linux_block_kind(sys.path(), wanted);

    assert_eq!(kind("8:1"), (VolumeKind::Removable, false), "USB, neither flag readable");
    assert_eq!(kind("259:2"), (VolumeKind::Local, false), "not USB, neither flag readable");
    assert_eq!(kind("8:9"), (VolumeKind::Local, false), "no sysfs node");
    fs::write(usb.parent().unwrap().join("removable"), "0\n").unwrap();
    assert_eq!(kind("8:1"), (VolumeKind::Removable, true), "the partition inherits the flag");
    fs::write(nvme.join("removable"), "1\n").unwrap();
    assert_eq!(kind("259:2"), (VolumeKind::Removable, true));

    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let meta = fs::symlink_metadata(root).unwrap();
    let mut mounted = LinuxMount::on(MountSeen { id: 1 << 40, unique: true }, "exfat");
    (mounted.kind, mounted.complete) = (VolumeKind::Removable, false);
    let state = std::sync::Arc::new(Mutex::new(mounted));
    let cache = VolumeCache::over(FakeLinux(std::sync::Arc::clone(&state)));
    assert_eq!(cache.probe(root, &meta).unwrap().kind, VolumeKind::Removable);
    assert_eq!(cache.probe(root, &meta).unwrap().kind, VolumeKind::Removable);
    assert_eq!(state.lock().unwrap().probes, 2, "probed afresh each time");
    assert!(cache.roots.lock().unwrap().is_empty(), "nothing kept");
}

#[cfg(target_os = "linux")]
#[test]
fn a_linux_key_needs_a_complete_probe_with_a_uuid_on_a_mount_that_cannot_be_reused() {
    let unique = MountSeen::from_statx(STATX_MNT_ID_UNIQUE | 0x7ff, 9);
    assert_eq!(unique, Some(MountSeen { id: 9, unique: true }));
    let reusable = MountSeen::from_statx(rustix::fs::StatxFlags::MNT_ID.bits() | 0x7ff, 30);
    assert_eq!(reusable, Some(MountSeen { id: 30, unique: false }));
    assert_eq!(MountSeen::from_statx(0x7ff, 30), None, "a kernel before 5.8");

    let probed = |uuid: Option<&str>| Probed {
        volume: VolumeIdentity {
            filesystem: "ext4".into(),
            stable_id: uuid.map(Into::into),
            file_ids_stable: true,
            case: PathSensitivity::Sensitive,
            normalization: PathSensitivity::Sensitive,
        },
        kind: VolumeKind::Local,
    };
    let with_uuid = probed(Some("u"));
    let handle = linux_key(unique, &with_uuid, true).unwrap();
    assert_eq!((handle.id.as_str(), handle.mount.as_str()), ("u", "mount unique 9"));
    assert!(linux_key(reusable, &with_uuid, true).is_none(), "a reusable id");
    assert!(linux_handle(reusable.unwrap(), "u".into()).is_none(), "no lookup handle either");
    assert!(linux_key(unique, &with_uuid, false).is_none(), "incomplete");
    assert!(linux_key(unique, &probed(None), true).is_none(), "no UUID");
    assert!(linux_key(None, &with_uuid, true).is_none(), "no mount read");
}

/// The mount read is bound to the caller's entry: another entry's
/// metadata (here `/proc/self`, on another device) reads no mount, so
/// a path that moved to another device since is probed afresh. A kernel
/// with no mount id reads none for either.
#[cfg(target_os = "linux")]
#[test]
fn a_linux_mount_read_refuses_the_metadata_of_another_entry() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let own = fs::symlink_metadata(root).unwrap();
    let other = fs::symlink_metadata("/proc/self").unwrap();
    let _ = linux_mount_seen(rustix::fs::CWD, root, &own);
    assert_eq!(linux_mount_seen(rustix::fs::CWD, root, &other), None);
    assert_eq!(RealVolumes.handle_volume(root, &other), None);
}

/// The live key names the mount the lookup reads afterwards, and exists
/// only on a never-reused mount id. A kernel with no such id, or a volume
/// with no UUID, gets neither a key nor a lookup handle.
#[cfg(target_os = "linux")]
#[test]
fn a_live_linux_key_matches_the_lookup_on_a_mount_that_cannot_be_reused() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let meta = fs::symlink_metadata(root).unwrap();
    let handle = RealVolumes.handle_volume(root, &meta);
    if let Some(handle) = &handle {
        assert!(handle.mount.starts_with("mount unique "), "{handle:?}");
    }
    if let Ok((_, Some(key))) = RealVolumes.probe_keyed(root, &meta) {
        assert_eq!(handle.as_ref(), Some(&key.handle));
    }
}

/// This host's temp folder, whatever volume it is on: a local UUID, a
/// volume with none (tmpfs), a network share (whose share address the
/// native read never reports; `linux_mountinfo_names_network_shares…`
/// covers share ids) or a volume the probe refuses. A local volume gets a
/// handle naming its UUID only on a never-reused mount id; without one
/// (no `statx`, or a reusable id) it gets none and the cache probes it
/// afresh, keeping nothing.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "real volume probe: platform-tests and release-candidate"]
fn real_volume_linux_handle_agrees_with_the_probe_on_the_temp_folder() {
    handle_agrees_with_probe(None);
}

/// macOS: the `getattrlist` volume UUID is the `diskutil` `VolumeUUID` the
/// probe records, so the handle names the probed id and the cache reuses
/// one probe for the folder and an entry below it (astro-plan-ocyuc.8).
/// A local volume whose two reads differ gets no key and is probed afresh,
/// which this test reports instead of hiding. Needs a Mac: not run on CI
/// Linux.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "real volume probe: platform-tests and release-candidate"]
fn real_volume_macos_handle_agrees_with_the_probe_on_the_temp_folder() {
    let folder = tempfile::tempdir().unwrap();
    let frame = folder.path().join("light_001.fits");
    fs::write(&frame, [0_u8; 2880]).unwrap();
    let meta = fs::symlink_metadata(folder.path()).unwrap();
    let probed = RealVolumes.probe(folder.path(), &meta).expect("the temp volume qualifies");
    let handle = RealVolumes.handle_volume(folder.path(), &meta);
    if probed.kind == VolumeKind::Network {
        assert_eq!(handle, None, "a share has no native id: {probed:?}");
        return;
    }
    let handle = handle.expect("a local volume reports a UUID");
    assert_eq!(Some(handle.id), probed.volume.stable_id, "{probed:?}");
    let cache = VolumeCache::over(RealVolumes);
    let frame_meta = fs::symlink_metadata(&frame).unwrap();
    cache.probe(folder.path(), &meta).unwrap();
    cache.probe(&frame, &frame_meta).unwrap();
    assert_eq!(cache.roots.lock().unwrap().len(), 1, "one probe serves the folder and a frame");
}

/// The real probe of this host's temp folder, on any OS: it qualifies the
/// volume (and the identity passes `validate`) or refuses with
/// `IdentityConflict`, and never panics.
#[test]
#[ignore = "real volume probe: platform-tests and release-candidate"]
fn real_volume_probe_qualifies_or_refuses_the_temp_folder() {
    let folder = tempfile::tempdir().unwrap();
    let meta = fs::symlink_metadata(folder.path()).unwrap();
    match RealVolumes.probe(folder.path(), &meta) {
        Ok(probed) => probed.volume.validate().expect("a qualified volume validates"),
        Err(refused) => {
            assert!(format!("{refused:?}").contains("IdentityConflict"), "{refused:?}");
        }
    }
}

/// `/proc/self/mountinfo` has an entry for the temp folder's device and
/// the probe's file system type is that entry's.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "real volume probe: platform-tests and release-candidate"]
fn real_volume_linux_mountinfo_describes_the_temp_folder_device() {
    use std::os::unix::fs::MetadataExt;
    let folder = tempfile::tempdir().unwrap();
    let meta = fs::symlink_metadata(folder.path()).unwrap();
    let wanted = linux_device_name(meta.dev());
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").unwrap();
    let entry = mountinfo
        .lines()
        .find_map(|line| mount_entry(line, &wanted))
        .unwrap_or_else(|| panic!("no mountinfo entry for device {wanted}"));
    assert_ne!(entry.filesystem, "");
    if let Ok(probed) = RealVolumes.probe(folder.path(), &meta) {
        if probed.kind != VolumeKind::Network {
            assert_eq!(probed.volume.filesystem, entry.filesystem);
        }
    }
}

/// The probe's volume id is the `/dev/disk/by-uuid` link of the temp
/// folder's device, or none when this host has no such link (tmpfs,
/// overlay, a missing by-uuid directory in a container).
#[cfg(target_os = "linux")]
#[test]
#[ignore = "real volume probe: platform-tests and release-candidate"]
fn real_volume_linux_volume_id_is_the_by_uuid_link_of_the_temp_device() {
    use std::os::unix::fs::MetadataExt;
    let folder = tempfile::tempdir().unwrap();
    let meta = fs::symlink_metadata(folder.path()).unwrap();
    let Ok(probed) = RealVolumes.probe(folder.path(), &meta) else {
        return;
    };
    if probed.kind == VolumeKind::Network {
        return;
    }
    let by_uuid = linux_uuid_of(Path::new(LINUX_BY_UUID), meta.dev()).ok().flatten();
    assert_eq!(probed.volume.stable_id, by_uuid);
}

/// The probe's kind is the one `/sys` gives the temp folder's device.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "real volume probe: platform-tests and release-candidate"]
fn real_volume_linux_kind_is_the_sysfs_kind_of_the_temp_device() {
    use std::os::unix::fs::MetadataExt;
    let folder = tempfile::tempdir().unwrap();
    let meta = fs::symlink_metadata(folder.path()).unwrap();
    let Ok(probed) = RealVolumes.probe(folder.path(), &meta) else {
        return;
    };
    if probed.kind != VolumeKind::Network {
        let (kind, _) = linux_block_kind(Path::new("/sys"), &linux_device_name(meta.dev()));
        assert_eq!(probed.kind, kind);
    }
}

/// Review 5 of astro-plan-ocyuc.8: with `statx` failing `ENOSYS` (the
/// `STATX_ENOSYS` seam), a local UUID is still probed but has no handle.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "real volume probe: platform-tests and release-candidate"]
fn real_volume_linux_handle_agrees_with_the_probe_when_statx_is_missing() {
    STATX_ENOSYS.with(|missing| missing.set(true));
    handle_agrees_with_probe(Some(false));
}

/// `unique` is whether the folder must read a never-reused mount id;
/// `None` takes whatever this kernel reports.
#[cfg(target_os = "linux")]
fn handle_agrees_with_probe(unique: Option<bool>) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path();
    let meta = fs::symlink_metadata(path).unwrap();
    let seen_unique =
        linux_mount_seen(rustix::fs::CWD, path, &meta).is_some_and(|seen| seen.unique);
    if let Some(unique) = unique {
        assert_eq!(seen_unique, unique, "the statx seam took effect");
    }
    let handle = RealVolumes.handle_volume(path, &meta).map(|handle| handle.id);
    match RealVolumes.probe(path, &meta) {
        Ok(probed) if probed.kind == VolumeKind::Network => {
            assert_eq!(handle, None, "a share has no native id: {probed:?}");
        }
        Ok(probed) if seen_unique => {
            assert_eq!(handle, probed.volume.stable_id, "{probed:?}");
        }
        Ok(probed) => {
            assert_eq!(handle, None, "no unique mount id, no handle: {probed:?}");
            let cache = VolumeCache::over(RealVolumes);
            let uncached = cache.probe(path, &meta).unwrap();
            assert_eq!(
                (&uncached.volume, uncached.kind),
                (&probed.volume, probed.kind),
                "the cache answers with a fresh probe"
            );
            assert_eq!(cache.roots.lock().unwrap().len(), 0, "and keeps nothing");
        }
        Err(refused) => {
            let cached = VolumeCache::over(RealVolumes).probe(path, &meta);
            assert!(cached.is_err(), "the cache refuses what the probe refuses: {refused}");
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_linux_volume_id_follows_the_uuid_mapped_to_the_device_number() {
    use std::os::unix::fs::{symlink, MetadataExt};

    let by_uuid = tempfile::tempdir().unwrap();
    let device = fs::metadata("/dev/zero").unwrap().rdev();
    let map = |uuid: &str, node: &str| {
        for link in fs::read_dir(by_uuid.path()).unwrap() {
            fs::remove_file(link.unwrap().path()).unwrap();
        }
        symlink("/dev/null", by_uuid.path().join("1111-AAAA")).unwrap();
        symlink(node, by_uuid.path().join(uuid)).unwrap();
    };
    let id = || linux_uuid_of(by_uuid.path(), device).unwrap();

    map("580A229B-OLD", "/dev/zero");
    assert_eq!(id().as_deref(), Some("580a229b-old"));
    // Another disk in the same slot keeps the device number, not the UUID.
    map("77ee-new", "/dev/zero");
    assert_eq!(id().as_deref(), Some("77ee-new"), "a swapped disk reports its own id");
    map("77ee-new", "/dev/full");
    assert_eq!(id(), None, "a device with no UUID link has no native id");
}

/// exFAT has no remount-stable folder ID: the refusal stays `identity_conflict`
/// and carries a typed reason, so the Add library folder dialog can explain it
/// and offer Import (astro_plan-lly9a).
#[test]
fn an_exfat_root_is_refused_with_the_typed_no_stable_folder_id_reason() {
    use crate::testing::volumes::{on, VolumeSpec};
    let folder = tempfile::tempdir().unwrap();
    let _guard = on(folder.path(), VolumeSpec::removable("USB-9"));
    let Err(refused) = observe(folder.path(), &OsVolumes) else { panic!("exFAT cannot be a root") };
    assert_eq!(refused.code(), platevault_model::LibraryErrorCode::IdentityConflict);
    assert_eq!(
        refused.response(None, None).identity_reason,
        Some(platevault_model::IdentityConflictReason::NoStableFolderId)
    );
}
