use super::*;
use crate::{LINUX_SYSTEM_FOLDERS, MACOS_SYSTEM_FOLDERS};

fn unix(text: &str) -> NativePath {
    NativePath::UnixBytes(text.as_bytes().to_vec())
}

fn windows(text: &str) -> NativePath {
    NativePath::WindowsUtf16(text.encode_utf16().collect())
}

fn unix_host(os: HostOs, folders: &[&str]) -> SystemFolders {
    SystemFolders::new(os, Some(unix("/home/sjors")), folders.iter().map(|f| unix(f)).collect())
}

fn windows_host() -> SystemFolders {
    let folders =
        [r"C:\Windows", r"C:\Program Files", r"C:\Program Files (x86)", r"C:\ProgramData"];
    SystemFolders::new(
        HostOs::Windows,
        Some(windows(r"C:\Users\Sjors")),
        folders.iter().map(|f| windows(f)).collect(),
    )
}

/// PREP-AC-43: roots, the home folder itself and operating-system folders
/// are refused, children of the operating-system folders too; a folder
/// inside the home folder and the mount parents are accepted.
#[test]
fn linux_refuses_roots_home_and_system_folders_only() {
    let host = unix_host(HostOs::Linux, LINUX_SYSTEM_FOLDERS);
    let refused = |path: &str| host.refusal(&unix(path));
    assert_eq!(refused("/"), Some(ProjectFolderRefusal::VolumeRoot));
    assert_eq!(refused("/home/sjors"), Some(ProjectFolderRefusal::HomeFolder));
    assert_eq!(refused("/home/sjors/"), Some(ProjectFolderRefusal::HomeFolder));
    for path in ["/usr", "/usr/local/astro", "/var/tmp", "/etc/x", "/boot", "/proc/1", "/dev"] {
        assert_eq!(refused(path), Some(ProjectFolderRefusal::SystemFolder), "{path}");
    }
    for path in ["/home/sjors/Astro", "/mnt/astro", "/mnt", "/media/usb", "/data/projects"] {
        assert_eq!(refused(path), None, "{path}");
    }
    // A name that only starts like a system folder is not inside it.
    assert_eq!(refused("/usrlocal"), None);
    assert_eq!(refused("/Usr"), None, "Linux compares names exactly");
}

#[test]
fn macos_refuses_its_folders_and_folds_case() {
    let host = unix_host(HostOs::MacOs, MACOS_SYSTEM_FOLDERS);
    let refused = |path: &str| host.refusal(&unix(path));
    for path in ["/System", "/Library/Foo", "/Applications", "/private/var/folders", "/var/tmp"] {
        assert_eq!(refused(path), Some(ProjectFolderRefusal::SystemFolder), "{path}");
    }
    assert_eq!(refused("/system"), Some(ProjectFolderRefusal::SystemFolder));
    for path in ["/Volumes", "/Volumes/Work", "/home/sjors/Astro"] {
        assert_eq!(refused(path), None, "{path}");
    }
}

#[test]
fn windows_refuses_drive_roots_home_and_its_system_folders_whatever_the_case() {
    let host = windows_host();
    let refused = |path: &str| host.refusal(&windows(path));
    assert_eq!(refused(r"C:\"), Some(ProjectFolderRefusal::VolumeRoot));
    assert_eq!(refused("D:"), Some(ProjectFolderRefusal::VolumeRoot));
    assert_eq!(refused(r"c:\users\sjors"), Some(ProjectFolderRefusal::HomeFolder));
    for path in [r"C:\Windows", r"C:\Windows\Temp", r"c:\program files\Siril", r"C:\ProgramData"] {
        assert_eq!(refused(path), Some(ProjectFolderRefusal::SystemFolder), "{path}");
    }
    for path in [r"C:\Users\Sjors\Astro", r"D:\Work", r"C:\Windowsx"] {
        assert_eq!(refused(path), None, "{path}");
    }
}

#[test]
fn an_overlapped_location_is_refused_first_and_named() {
    let host = unix_host(HostOs::Linux, LINUX_SYSTEM_FOLDERS);
    assert_eq!(
        parent_refusal(&unix("/usr/x"), Some("Captures"), &host),
        Some(ProjectFolderRefusal::OverlapsLocation { location: "Captures".into() })
    );
    assert_eq!(parent_refusal(&unix("/data/projects"), None, &host), None);
}

#[test]
fn a_folder_that_cannot_be_written_is_refused_and_leaves_no_file() {
    let temp = tempfile::tempdir().unwrap();
    assert_eq!(write_refusal(temp.path()), None);
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0, "the check leaves no file");
    assert_eq!(write_refusal(&temp.path().join("missing")), None, "missing is unavailable");
    let file = temp.path().join("file");
    std::fs::write(&file, b"x").unwrap();
    assert_eq!(write_refusal(&file), Some(ProjectFolderRefusal::NotWritable), "not a folder");
}
