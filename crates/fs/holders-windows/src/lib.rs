// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The applications holding files open, as the Windows Restart Manager
//! names them (astro_plan-b5497, PREP-FR-18): Apply names the tool it waits
//! for.
//!
//! [`holders`] starts a Restart Manager session, registers the files, reads
//! the processes that hold a handle on any of them (`RmGetList`) and ends
//! the session. It only asks: it never restarts or closes anything.
//!
//! The crate allows `unsafe` at those four calls, so `platevault_core` keeps
//! the workspace `forbid`. On every other target it is empty.
#![cfg(windows)]

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR};
use windows_sys::Win32::System::RestartManager::{
    RmEndSession, RmGetList, RmRegisterResources, RmStartSession, CCH_RM_SESSION_KEY,
    RM_PROCESS_INFO,
};

/// One process holding a registered file open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    /// The application's name as Restart Manager gives it; may be empty.
    pub name: String,
}

/// The processes holding any of `files` open, in Restart Manager's order.
///
/// # Errors
/// The Restart Manager error of the call that failed; `InvalidInput` when a
/// path holds a NUL.
pub fn holders(files: &[PathBuf]) -> io::Result<Vec<Holder>> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let wide: Vec<Vec<u16>> =
        files.iter().map(|file| wide(file.as_os_str())).collect::<io::Result<_>>()?;
    let names: Vec<*const u16> = wide.iter().map(Vec::as_ptr).collect();
    let count = u32::try_from(names.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too many files"))?;
    let session = Session::start()?;
    // SAFETY: `names` holds `count` pointers to NUL-terminated UTF-16
    // buffers in `wide`, which outlive the call; no applications or
    // services are passed, so their pointers may be null.
    #[allow(unsafe_code)]
    let registered = unsafe {
        RmRegisterResources(
            session.0,
            count,
            names.as_ptr(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
        )
    };
    check(registered)?;
    session.list()
}

/// A Restart Manager session, ended when dropped.
struct Session(u32);

impl Session {
    fn start() -> io::Result<Self> {
        let mut handle = 0u32;
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        // SAFETY: `handle` is a valid out pointer and `key` holds the
        // `CCH_RM_SESSION_KEY + 1` characters the call writes.
        #[allow(unsafe_code)]
        let started = unsafe { RmStartSession(&raw mut handle, 0, key.as_mut_ptr()) };
        check(started)?;
        Ok(Self(handle))
    }

    /// Every process holding a registered file, asked again while the list
    /// grows between the size query and the read.
    fn list(&self) -> io::Result<Vec<Holder>> {
        let mut infos: Vec<RM_PROCESS_INFO> = Vec::new();
        loop {
            let mut needed = 0u32;
            let mut filled = u32::try_from(infos.len()).unwrap_or(u32::MAX);
            let mut reasons = 0u32;
            // SAFETY: `infos` has room for `filled` records, every out
            // pointer is valid for the call, and a null buffer goes with 0.
            #[allow(unsafe_code)]
            let listed = unsafe {
                RmGetList(
                    self.0,
                    &raw mut needed,
                    &raw mut filled,
                    if infos.is_empty() { std::ptr::null_mut() } else { infos.as_mut_ptr() },
                    &raw mut reasons,
                )
            };
            if listed == ERROR_MORE_DATA {
                infos = vec![RM_PROCESS_INFO::default(); needed as usize];
                continue;
            }
            check(listed)?;
            infos.truncate(filled as usize);
            return Ok(infos.iter().map(holder).collect());
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: `self.0` is the handle `RmStartSession` returned, ended
        // once here.
        #[allow(unsafe_code)]
        unsafe {
            RmEndSession(self.0);
        }
    }
}

fn holder(info: &RM_PROCESS_INFO) -> Holder {
    let name = &info.strAppName;
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    Holder { pid: info.Process.dwProcessId, name: String::from_utf16_lossy(&name[..len]) }
}

fn check(code: WIN32_ERROR) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(i32::try_from(code).unwrap_or(i32::MAX)))
    }
}

/// `path` as the NUL-terminated UTF-16 string Win32 takes.
fn wide(path: &OsStr) -> io::Result<Vec<u16>> {
    let mut wide: Vec<u16> = path.encode_wide().collect();
    if wide.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the path holds a NUL"));
    }
    wide.push(0);
    Ok(wide)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;

    use super::*;

    #[test]
    fn a_file_this_process_holds_names_this_process() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("Light_001.fits");
        fs::write(&file, b"held").unwrap();
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        let found = holders(std::slice::from_ref(&file)).unwrap();
        let me = found.iter().find(|holder| holder.pid == std::process::id());
        assert!(me.is_some_and(|holder| !holder.name.is_empty()), "{found:?}");
        drop(held);
        let after = holders(&[file]).unwrap();
        assert!(after.iter().all(|holder| holder.pid != std::process::id()), "{after:?}");
    }

    #[test]
    fn no_files_hold_nothing() {
        assert_eq!(holders(&[]).unwrap(), Vec::<Holder>::new());
    }
}
