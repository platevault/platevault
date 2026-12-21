// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Native path helpers: the lossless storage key and component containment.

use super::{LibraryError, NativePath, Result, VolumeIdentity};

/// Lossless storage key: encoding tag byte followed by the native payload.
pub fn path_key(path: &NativePath) -> Vec<u8> {
    match path {
        NativePath::UnixBytes(bytes) => {
            let mut key = Vec::with_capacity(bytes.len() + 1);
            key.push(0);
            key.extend_from_slice(bytes);
            key
        }
        NativePath::WindowsUtf16(units) => {
            let mut key = Vec::with_capacity(units.len() * 2 + 1);
            key.push(1);
            for unit in units {
                key.extend_from_slice(&unit.to_le_bytes());
            }
            key
        }
    }
}

pub fn path_from_key(key: &[u8]) -> Result<NativePath> {
    match key.split_first() {
        Some((0, bytes)) => Ok(NativePath::UnixBytes(bytes.to_vec())),
        Some((1, bytes)) if bytes.len() % 2 == 0 => Ok(NativePath::WindowsUtf16(
            bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect(),
        )),
        _ => Err(LibraryError::PersistenceFailure("corrupt native path key".into())),
    }
}

pub fn is_root(path: &NativePath) -> bool {
    match path {
        NativePath::UnixBytes(bytes) => bytes.is_empty(),
        NativePath::WindowsUtf16(units) => units.is_empty(),
    }
}

pub const fn root_scope(location_path: &NativePath) -> NativePath {
    match location_path {
        NativePath::UnixBytes(_) => NativePath::UnixBytes(Vec::new()),
        NativePath::WindowsUtf16(_) => NativePath::WindowsUtf16(Vec::new()),
    }
}

pub fn components(path: &NativePath) -> Vec<NativePath> {
    match path {
        NativePath::UnixBytes(bytes) => bytes
            .split(|byte| *byte == b'/')
            .filter(|part| !part.is_empty() && *part != b".")
            .map(|part| NativePath::UnixBytes(part.to_vec()))
            .collect(),
        NativePath::WindowsUtf16(units) => units
            .split(|unit| *unit == 0x2f || *unit == 0x5c)
            .filter(|part| !part.is_empty() && *part != [0x2e])
            .map(|part| NativePath::WindowsUtf16(part.to_vec()))
            .collect(),
    }
}

/// Exact component containment of scan paths (same scanner encoding).
pub fn within(path: &NativePath, scope: &NativePath) -> bool {
    let (path, scope) = (components(path), components(scope));
    scope.len() <= path.len() && path.iter().zip(&scope).all(|(left, right)| left == right)
}

/// Same, ancestor or descendant roots using the volume's case/normalization rules.
pub fn roots_overlap(left: &NativePath, right: &NativePath, volume: &VolumeIdentity) -> bool {
    let (left, right) = (components(left), components(right));
    left.iter().zip(&right).all(|(a, b)| a.same_on(b, volume))
}
