// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The UUID of the volume holding a path on macOS (astro-plan-ocyuc.8), read
//! with `getattrlist(2)` and `ATTR_VOL_UUID`: no process is spawned, so a read
//! costs microseconds where the `diskutil info` query that reports the same
//! `VolumeUUID` took tens of milliseconds.
//!
//! [`volume_uuid`] answers for the entry the path names, never following a
//! link, in the encoding `diskutil` prints: upper case, hyphenated. A volume
//! swapped in at the same mount path reports another UUID, which is why the
//! UUID, and not a device number (macOS reuses those), can key a cached probe.
//!
//! The crate allows `unsafe` at that one call, so `platevault_core` keeps the
//! workspace `forbid`. On every other target [`volume_uuid`] is a safe stub
//! that fails with `Unsupported`.
#![allow(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

use std::io;
use std::path::Path;

/// Bytes of the reply: the `u32` length `getattrlist` leads with, then the
/// 16-byte `uuid_t`.
#[cfg(any(target_os = "macos", test))]
const REPLY_LEN: usize = 4 + 16;

/// The UUID of the volume holding the entry at `path`, never following a
/// link it names, as `XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX`.
///
/// # Errors
/// The entry can't be reached (`NotFound`, `PermissionDenied`, ...), the path
/// holds a NUL (`InvalidInput`), the volume has no UUID (`Unsupported`, as
/// some network and FAT volumes), or the reply is malformed (`InvalidData`).
/// On a target other than macOS: `Unsupported`.
pub fn volume_uuid(path: &Path) -> io::Result<String> {
    #[cfg(target_os = "macos")]
    {
        macos::volume_uuid(path)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// The text of `uuid`, upper case and hyphenated as `diskutil` prints it.
#[cfg(any(target_os = "macos", test))]
fn format_uuid(uuid: [u8; 16]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(36);
    for (index, byte) in uuid.iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            text.push('-');
        }
        // Writing to a `String` never fails.
        let _ = write!(text, "{byte:02X}");
    }
    text
}

/// The UUID in a `getattrlist` reply, or `InvalidData` when the reply is
/// shorter than it says, or than a UUID needs.
#[cfg(any(target_os = "macos", test))]
fn parse_reply(reply: &[u8; REPLY_LEN]) -> io::Result<String> {
    let [a, b, c, d, rest @ ..] = *reply;
    let length = u32::from_ne_bytes([a, b, c, d]) as usize;
    if length < REPLY_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("getattrlist answered {length} bytes, a volume UUID needs {REPLY_LEN}"),
        ));
    }
    Ok(format_uuid(rest))
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::CString;
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use super::{parse_reply, REPLY_LEN};

    pub fn volume_uuid(path: &Path) -> io::Result<String> {
        let name = CString::new(path.as_os_str().as_bytes())?;
        let mut request = libc::attrlist {
            bitmapcount: libc::ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: 0,
            // `ATTR_VOL_INFO` marks the volume attribute group; the UUID is
            // the one attribute asked for in it.
            volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID,
            dirattr: 0,
            fileattr: 0,
            forkattr: 0,
        };
        let mut reply = [0_u8; REPLY_LEN];
        // SAFETY: `name` is NUL-terminated and outlives the call. `request`
        // is a fully initialised `attrlist` that `getattrlist` only reads,
        // and `reply` is a writable buffer of exactly `REPLY_LEN` bytes whose
        // size is passed as `attrBufSize`, so the kernel writes no more than
        // that. None of the pointers is kept past the call.
        #[allow(unsafe_code)]
        let status = unsafe {
            libc::getattrlist(
                name.as_ptr(),
                std::ptr::from_mut(&mut request).cast(),
                reply.as_mut_ptr().cast(),
                reply.len(),
                libc::FSOPT_NOFOLLOW,
            )
        };
        if status != 0 {
            return Err(io::Error::last_os_error());
        }
        parse_reply(&reply)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_temp_folders_volume_has_a_stable_uuid() {
            let temp = std::env::temp_dir();
            let first = volume_uuid(&temp).expect("temp dir volume UUID");
            assert_eq!(first.len(), 36, "{first}");
            assert_eq!(first, first.to_ascii_uppercase());
            assert_eq!(volume_uuid(&temp).unwrap(), first);
        }

        #[test]
        fn a_missing_entry_is_not_found() {
            let error = volume_uuid(Path::new("/nonexistent/platevault-ocyuc8")).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
        }

        #[test]
        fn a_path_with_a_nul_is_invalid_input() {
            let error = volume_uuid(Path::new("/tmp/a\0b")).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_text_is_upper_case_and_hyphenated_like_diskutil() {
        let uuid = [
            0x0A, 0x1B, 0x2C, 0x3D, 0x4E, 0x5F, 0x60, 0x71, 0x82, 0x93, 0xA4, 0xB5, 0xC6, 0xD7,
            0xE8, 0xF9,
        ];
        assert_eq!(format_uuid(uuid), "0A1B2C3D-4E5F-6071-8293-A4B5C6D7E8F9");
    }

    #[test]
    fn a_reply_shorter_than_a_uuid_is_refused() {
        let mut reply = [0_u8; REPLY_LEN];
        reply[..4].copy_from_slice(&8_u32.to_ne_bytes());
        assert_eq!(parse_reply(&reply).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_full_reply_yields_its_uuid() {
        let mut reply = [0xAB_u8; REPLY_LEN];
        reply[..4].copy_from_slice(&u32::try_from(REPLY_LEN).unwrap().to_ne_bytes());
        assert_eq!(parse_reply(&reply).unwrap(), "ABABABAB-ABAB-ABAB-ABAB-ABABABABABAB");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn other_targets_report_unsupported() {
        let error = volume_uuid(Path::new("/")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }
}
