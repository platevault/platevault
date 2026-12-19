// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Windows folder picker, answering the chosen folder as its UTF-16 units
//! (astro_plan-0l2j1).
//!
//! The dialog plugin's rfd 0.16.0 adapter reads the chosen path with
//! `String::from_utf16(..).unwrap()` (`win_cid/file_dialog/com.rs`,
//! `read_to_string`), so a folder whose name holds an unpaired surrogate, which
//! NTFS allows, panics the dialog thread and no path ever returns. This crate
//! shows the same `IFileOpenDialog` (folder mode, file system items only) and
//! copies the name `IShellItem::GetDisplayName(SIGDN_FILESYSPATH)` hands back
//! as the wide units it is, with no decoding. Windows only; empty elsewhere.

/// The picker could not run: the failed COM call's `HRESULT`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PickerError(pub i32);

impl std::fmt::Display for PickerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The bit pattern is what Windows documents, so `as u32` is the point.
        #[allow(clippy::cast_sign_loss)]
        let code = self.0 as u32;
        write!(formatter, "the folder dialog failed (HRESULT 0x{code:08X})")
    }
}

impl std::error::Error for PickerError {}

/// `HRESULT_FROM_WIN32(ERROR_CANCELLED)`: what `IModalWindow::Show` answers
/// when the user closes the dialog.
const CANCELLED: i32 = 0x8007_04C7_u32.cast_signed();

/// Whether a `Show` answer is the user's cancel, not a failure.
#[must_use]
pub const fn is_cancel(hresult: i32) -> bool {
    hresult == CANCELLED
}

/// The units of a NUL-terminated wide string, without the NUL.
#[must_use]
pub fn units_before_nul(units: &[u16]) -> &[u16] {
    let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
    &units[..end]
}

#[cfg(windows)]
mod dialog;

#[cfg(windows)]
pub use dialog::pick_folder;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_win32_cancel_is_a_cancel() {
        assert!(is_cancel(0x8007_04C7_u32.cast_signed()));
        assert!(!is_cancel(0x8000_4005_u32.cast_signed()));
        assert!(!is_cancel(0));
    }

    #[test]
    fn a_name_is_cut_at_its_nul_and_keeps_a_lone_surrogate() {
        let wide = [0x43, 0x3A, 0x5C, 0xD800, 0x4C, 0, 0x58];
        assert_eq!(units_before_nul(&wide), &[0x43, 0x3A, 0x5C, 0xD800, 0x4C]);
        assert_eq!(units_before_nul(&[0x41]), &[0x41]);
    }
}
