// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The COM calls of the folder picker. The vtables are the leading slots of
//! `IFileOpenDialog` and `IShellItem` as `shobjidl_core.h` orders them, the
//! same hand-written layout rfd 0.16.0 uses; slots this crate never calls are
//! `usize` placeholders.

use std::ffi::c_void;

use windows_sys::core::{GUID, HRESULT, PWSTR};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows_sys::Win32::UI::Shell::{
    FileOpenDialog, FILEOPENDIALOGOPTIONS, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN,
    SIGDN_FILESYSPATH,
};

use super::{is_cancel, units_before_nul, PickerError};

/// `IID_IFileOpenDialog`.
const IID_FILE_OPEN_DIALOG: GUID = GUID::from_u128(0xd57c7288_d4ad_4768_be02_9d969532d960);

/// `IUnknown`.
#[repr(C)]
struct UnknownVtbl {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(this: *mut c_void) -> u32,
}

/// `IFileOpenDialog` up to `GetResult` (`IFileDialog` slot order).
#[repr(C)]
struct FileDialogVtbl {
    base: UnknownVtbl,
    show: unsafe extern "system" fn(this: *mut c_void, owner: HWND) -> HRESULT,
    set_file_types: usize,
    set_file_type_index: usize,
    get_file_type_index: usize,
    advise: usize,
    unadvise: usize,
    set_options:
        unsafe extern "system" fn(this: *mut c_void, options: FILEOPENDIALOGOPTIONS) -> HRESULT,
    get_options: unsafe extern "system" fn(
        this: *mut c_void,
        options: *mut FILEOPENDIALOGOPTIONS,
    ) -> HRESULT,
    set_default_folder: usize,
    set_folder: usize,
    get_folder: usize,
    get_current_selection: usize,
    set_file_name: usize,
    get_file_name: usize,
    set_title: usize,
    set_ok_button_label: usize,
    set_file_name_label: usize,
    get_result: unsafe extern "system" fn(this: *mut c_void, item: *mut *mut c_void) -> HRESULT,
}

/// `IShellItem` up to `GetDisplayName`.
#[repr(C)]
struct ShellItemVtbl {
    base: UnknownVtbl,
    bind_to_handler: usize,
    get_parent: usize,
    get_display_name:
        unsafe extern "system" fn(this: *mut c_void, form: SIGDN, name: *mut PWSTR) -> HRESULT,
}

/// A COM object pointer, released on drop. `V` is its vtable layout.
struct Com<V> {
    object: *mut *const V,
}

impl<V> Com<V> {
    fn vtbl(&self) -> &V {
        // SAFETY: `object` came from a successful COM call, so it points at a
        // live object whose first field is its vtable pointer, and this
        // wrapper holds the reference that keeps it alive.
        #[allow(unsafe_code)]
        unsafe {
            &**self.object
        }
    }

    fn this(&self) -> *mut c_void {
        self.object.cast()
    }
}

impl<V> Drop for Com<V> {
    fn drop(&mut self) {
        // SAFETY: every vtable starts with `IUnknown`'s three slots, and this
        // is the one reference the wrapper owns.
        #[allow(unsafe_code)]
        unsafe {
            let unknown = &**self.object.cast::<*const UnknownVtbl>();
            (unknown.release)(self.this());
        }
    }
}

/// COM initialised on this thread until dropped.
struct Apartment;

impl Apartment {
    fn enter() -> Result<Self, PickerError> {
        // SAFETY: a plain call; a success (S_OK or S_FALSE) is balanced by
        // the `CoUninitialize` in `drop`.
        #[allow(unsafe_code)]
        let result = unsafe {
            CoInitializeEx(
                std::ptr::null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            )
        };
        check(result).map(|()| Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balances the successful `CoInitializeEx` of `enter`.
        #[allow(unsafe_code)]
        unsafe {
            CoUninitialize();
        }
    }
}

fn check(result: HRESULT) -> Result<(), PickerError> {
    if result >= 0 {
        Ok(())
    } else {
        Err(PickerError(result))
    }
}

/// Show the folder picker and answer the chosen folder's UTF-16 units, with no
/// terminating NUL and no decoding: `Ok(None)` only when the user canceled.
/// Blocks until the dialog closes, so call it off an async worker.
///
/// # Errors
/// [`PickerError`] when COM or the dialog could not run, or the chosen item
/// has no file system path.
pub fn pick_folder() -> Result<Option<Vec<u16>>, PickerError> {
    let _apartment = Apartment::enter()?;
    let dialog = create_dialog()?;
    // Keep the defaults the dialog starts with and add folder mode; rfd
    // overwrites them, which drops the path-must-exist check.
    let mut options: FILEOPENDIALOGOPTIONS = 0;
    // SAFETY: `dialog` is a live `IFileOpenDialog` and `options` outlives the call.
    #[allow(unsafe_code)]
    check(unsafe { (dialog.vtbl().get_options)(dialog.this(), &raw mut options) })?;
    // SAFETY: as above.
    #[allow(unsafe_code)]
    check(unsafe {
        (dialog.vtbl().set_options)(dialog.this(), options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
    })?;
    // SAFETY: as above; a null owner is the dialog the plugin showed.
    #[allow(unsafe_code)]
    let shown = unsafe { (dialog.vtbl().show)(dialog.this(), std::ptr::null_mut()) };
    if is_cancel(shown) {
        return Ok(None);
    }
    check(shown)?;
    let mut item: *mut c_void = std::ptr::null_mut();
    // SAFETY: as above; on success `item` is an owned `IShellItem`.
    #[allow(unsafe_code)]
    check(unsafe { (dialog.vtbl().get_result)(dialog.this(), &raw mut item) })?;
    let item = Com::<ShellItemVtbl> { object: item.cast() };
    path_units(&item).map(Some)
}

fn create_dialog() -> Result<Com<FileDialogVtbl>, PickerError> {
    let mut object: *mut c_void = std::ptr::null_mut();
    // SAFETY: the class and interface ids are `FileOpenDialog` and its IID;
    // on success `object` is an owned `IFileOpenDialog`.
    #[allow(unsafe_code)]
    let created = unsafe {
        CoCreateInstance(
            &FileOpenDialog,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_FILE_OPEN_DIALOG,
            &raw mut object,
        )
    };
    check(created)?;
    Ok(Com { object: object.cast() })
}

/// The file system path of a chosen item, as the wide units Windows holds.
fn path_units(item: &Com<ShellItemVtbl>) -> Result<Vec<u16>, PickerError> {
    let mut name: PWSTR = std::ptr::null_mut();
    // SAFETY: `item` is a live `IShellItem`; on success `name` is a
    // NUL-terminated wide string that `CoTaskMemFree` releases.
    #[allow(unsafe_code)]
    check(unsafe {
        (item.vtbl().get_display_name)(item.this(), SIGDN_FILESYSPATH, &raw mut name)
    })?;
    // SAFETY: the string is NUL-terminated (read up to its end only) and
    // freed once, after the copy.
    #[allow(unsafe_code)]
    let units = unsafe {
        let mut length = 0;
        while *name.add(length) != 0 {
            length += 1;
        }
        let units = units_before_nul(std::slice::from_raw_parts(name, length)).to_vec();
        CoTaskMemFree(name.cast());
        units
    };
    Ok(units)
}
