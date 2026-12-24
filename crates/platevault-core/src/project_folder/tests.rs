use super::*;
use crate::{UnresolvableReason, LINUX_SYSTEM_FOLDERS, MACOS_SYSTEM_FOLDERS};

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

/// The guard runs on the normalised path, so `..` cannot step into a system
/// folder, out of the home folder or around a root.
#[test]
fn dot_dot_cannot_hide_a_system_home_or_root_path() {
    let linux = unix_host(HostOs::Linux, LINUX_SYSTEM_FOLDERS);
    let judged = |host: &SystemFolders, path: NativePath| {
        host.refusal(&normalise_parent(&path).expect("normalises"))
    };
    for path in ["/data/../usr", "/home/sjors/../../usr/local", "/usr/local/../.."] {
        let expected = if path == "/usr/local/../.." {
            ProjectFolderRefusal::VolumeRoot
        } else {
            ProjectFolderRefusal::SystemFolder
        };
        assert_eq!(judged(&linux, unix(path)), Some(expected), "{path}");
    }
    assert_eq!(
        judged(&linux, unix("/home/sjors/Astro/..")),
        Some(ProjectFolderRefusal::HomeFolder)
    );
    assert_eq!(judged(&linux, unix("/../..")), Some(ProjectFolderRefusal::VolumeRoot));
    assert_eq!(judged(&linux, unix("/data/x/../projects")), None);

    let host = windows_host();
    for path in
        [r"C:\Users\Sjors\Astro\..\..\..\Windows", r"C:\Users\Sjors\Astro\..\..\..\Windows\.."]
    {
        let expected = if path.ends_with("..") && path.contains(r"Windows\..") {
            ProjectFolderRefusal::VolumeRoot
        } else {
            ProjectFolderRefusal::SystemFolder
        };
        assert_eq!(judged(&host, windows(path)), Some(expected), "{path}");
    }
    assert_eq!(
        judged(&host, windows(r"C:\Users\Sjors\..\Sjors")),
        Some(ProjectFolderRefusal::HomeFolder)
    );
    assert_eq!(
        judged(&host, windows(r"C:\Users\Sjors\..\..\..\..")),
        Some(ProjectFolderRefusal::VolumeRoot)
    );
}

#[test]
fn windows_prefixes_and_trailing_dots_resolve_before_the_guard() {
    let host = windows_host();
    let judged = |path: &str| host.refusal(&normalise_parent(&windows(path)).expect("normalises"));
    assert_eq!(judged(r"\\?\C:\Windows"), Some(ProjectFolderRefusal::SystemFolder));
    assert_eq!(judged(r"\\?\C:\"), Some(ProjectFolderRefusal::VolumeRoot));
    assert_eq!(judged(r"\\.\C:\Windows"), Some(ProjectFolderRefusal::SystemFolder));
    assert_eq!(judged(r"C:\Windows."), Some(ProjectFolderRefusal::SystemFolder));
    assert_eq!(judged(r"C:\Windows "), Some(ProjectFolderRefusal::SystemFolder));
    assert_eq!(judged("C:/Windows/Temp"), Some(ProjectFolderRefusal::SystemFolder));
    assert_eq!(judged(r"\\?\C:\Users\Sjors\Astro"), None);
    assert_eq!(
        normalise_parent(&windows(r"\\?\UNC\srv\share\a\..\b")).unwrap(),
        windows(r"\\srv\share\b")
    );
}

#[test]
fn what_text_cannot_resolve_is_refused_with_a_named_reason() {
    assert_eq!(
        normalise_parent(&windows(r"\\.\PhysicalDrive0")),
        Err(UnresolvableReason::DevicePath)
    );
    assert_eq!(normalise_parent(&windows(r"C:\PROGRA~1")), Err(UnresolvableReason::ShortName));
    let refusal = ProjectFolderRefusal::UnresolvablePath { cause: UnresolvableReason::ShortName };
    assert!(refusal.describe().contains("8.3"));
    // A missing folder is judged by text; the same refusal comes back from `resolve_parent`.
    let missing = unix("/definitely/missing/../here");
    assert_eq!(resolve_parent(&missing), Ok(unix("/definitely/here")));
}

/// An existing folder is judged by what it is: a link to a system folder, and
/// a `..` through a link, resolve before the guard.
#[cfg(unix)]
#[test]
fn an_existing_parent_is_canonicalised_before_the_guard() {
    let temp = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(temp.path()).unwrap();
    let link = real.join("to-usr");
    std::os::unix::fs::symlink("/usr", &link).unwrap();
    let resolved = resolve_parent(&NativePath::from_path(&link)).unwrap();
    assert_eq!(resolved, NativePath::from_path(Path::new("/usr")));
    let host = unix_host(HostOs::Linux, LINUX_SYSTEM_FOLDERS);
    assert_eq!(host.refusal(&resolved), Some(ProjectFolderRefusal::SystemFolder));
    // `link/../x` goes through the link: canonical `/usr/..` is `/`, not the temp folder.
    let through = NativePath::from_path(&link.join(".."));
    assert_eq!(resolve_parent(&through).unwrap(), NativePath::from_path(Path::new("/")));
    // A folder that does not exist yet keeps its text.
    let missing = NativePath::from_path(&real.join("new"));
    assert_eq!(resolve_parent(&missing).unwrap(), missing);
}

/// PREP-AC-41: a stored default that is a file, or that no longer parses for
/// this operating system, is `Missing`.
#[test]
fn a_stored_default_that_is_a_file_or_does_not_parse_is_missing() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("file");
    std::fs::write(&file, b"x").unwrap();
    assert_eq!(
        default_unavailable(&NativePath::from_path(&file), None),
        Some(DefaultUnavailable::Missing),
        "a file is not a folder"
    );
    let other_os =
        if cfg!(windows) { unix("/data/projects") } else { windows(r"C:\Users\Sjors\Astro") };
    assert_eq!(default_unavailable(&other_os, None), Some(DefaultUnavailable::Missing));
}
