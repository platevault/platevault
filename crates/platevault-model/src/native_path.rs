#![allow(clippy::wildcard_imports)] // pure move: the parent module's imports are shared
use super::*;

/// Native payload is authoritative; display text is never used for identity.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Deserialize)]
#[serde(tag = "encoding", content = "payload", rename_all = "kebab-case")]
pub enum NativePath {
    UnixBytes(Vec<u8>),
    WindowsUtf16(Vec<u16>),
}

/// The record [`NativePath`]'s `Serialize` writes: the native payload plus its
/// display text. Deserialize never reads `display`.
#[cfg(feature = "wire")]
#[derive(specta::Type, schemars::JsonSchema)]
#[serde(rename = "NativePath", tag = "encoding", rename_all = "kebab-case")]
#[allow(dead_code, reason = "only the IPC type derives read it")]
enum NativePathWire {
    UnixBytes { payload: Vec<u8>, display: String },
    WindowsUtf16 { payload: Vec<u16>, display: String },
}

#[cfg(feature = "wire")]
wire_as!(NativePath => NativePathWire);

impl Serialize for NativePath {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut record = serializer.serialize_struct("NativePath", 3)?;
        match self {
            Self::UnixBytes(bytes) => {
                record.serialize_field("encoding", "unix-bytes")?;
                record.serialize_field("payload", bytes)?;
            }
            Self::WindowsUtf16(units) => {
                record.serialize_field("encoding", "windows-utf16")?;
                record.serialize_field("payload", units)?;
            }
        }
        record.serialize_field("display", &self.display())?;
        record.end()
    }
}

impl NativePath {
    #[must_use]
    pub fn from_path(path: &Path) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            Self::UnixBytes(path.as_os_str().as_bytes().to_vec())
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            Self::WindowsUtf16(path.as_os_str().encode_wide().collect())
        }
    }
    /// Reconstruct a path without losing native encoding.
    ///
    /// # Errors
    /// Refuses NUL bytes and payloads from another operating system.
    pub fn to_path_buf(&self) -> Result<PathBuf, LibraryError> {
        match self {
            #[cfg(unix)]
            Self::UnixBytes(bytes) => {
                use std::os::unix::ffi::OsStringExt;
                if bytes.contains(&0) {
                    return Err(LibraryError::InvalidInput("NUL in path".into()));
                }
                Ok(std::ffi::OsString::from_vec(bytes.clone()).into())
            }
            #[cfg(windows)]
            Self::WindowsUtf16(units) => {
                use std::os::windows::ffi::OsStringExt;
                if units.contains(&0) {
                    return Err(LibraryError::InvalidInput("NUL in path".into()));
                }
                Ok(std::ffi::OsString::from_wide(units).into())
            }
            _ => Err(LibraryError::InvalidInput("path encoding belongs to another OS".into())),
        }
    }
    /// Validate a location-relative path.
    ///
    /// # Errors
    /// Refuses absolute paths, parent traversal and invalid native payloads.
    pub fn relative_path(&self) -> Result<PathBuf, LibraryError> {
        let path = self.to_path_buf()?;
        if path.components().any(|part| {
            matches!(part, Component::Prefix(_) | Component::RootDir | Component::ParentDir)
        }) {
            return Err(LibraryError::InvalidInput("relative path escapes its location".into()));
        }
        Ok(path)
    }
    #[must_use]
    pub fn display(&self) -> String {
        match self {
            Self::UnixBytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            Self::WindowsUtf16(units) => String::from_utf16_lossy(units),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct VolumeIdentity {
    pub filesystem: String,
    pub stable_id: Option<String>,
    pub file_ids_stable: bool,
    pub case: PathSensitivity,
    pub normalization: PathSensitivity,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum PathSensitivity {
    Sensitive,
    Insensitive,
    Unknown,
}

impl VolumeIdentity {
    /// Whether both name one volume: the same filesystem and a recorded,
    /// equal stable id. An unrecorded id proves nothing.
    #[must_use]
    pub fn same_volume(&self, other: &Self) -> bool {
        self.filesystem == other.filesystem
            && self.stable_id.is_some()
            && self.stable_id == other.stable_id
    }

    /// Validate remount-stable identity before making absence claims.
    ///
    /// # Errors
    /// Refuses absent/empty stable identity and filesystem type.
    pub fn validate(&self) -> Result<(), LibraryError> {
        if self.filesystem.is_empty() || self.stable_id.as_deref().is_none_or(str::is_empty) {
            return Err(LibraryError::IdentityConflict("volume identity is unqualified".into()));
        }
        Ok(())
    }
}

/// A path as a volume tells names apart: two paths are the same file name on
/// that volume exactly when their identities are equal. The native payload is
/// folded only where the volume's recorded capabilities are both known: Unicode
/// NFC where it is normalization-insensitive, lowercase where it is
/// case-insensitive. Otherwise, and for a payload that is not valid text, the
/// identity is the native payload itself.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct PathIdentity(PathIdentityKey);

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
enum PathIdentityKey {
    Native(NativePath),
    Folded(String),
}

impl NativePath {
    /// This path's identity on `volume`; see [`PathIdentity`].
    #[must_use]
    pub fn identity_on(&self, volume: &VolumeIdentity) -> PathIdentity {
        if volume.case == PathSensitivity::Unknown
            || volume.normalization == PathSensitivity::Unknown
        {
            return PathIdentity(PathIdentityKey::Native(self.clone()));
        }
        let text = match self {
            Self::UnixBytes(bytes) => std::str::from_utf8(bytes).ok().map(str::to_owned),
            Self::WindowsUtf16(units) => String::from_utf16(units).ok(),
        };
        let Some(mut text) = text else {
            return PathIdentity(PathIdentityKey::Native(self.clone()));
        };
        if volume.normalization == PathSensitivity::Insensitive {
            use unicode_normalization::UnicodeNormalization;
            text = text.nfc().collect();
        }
        if volume.case == PathSensitivity::Insensitive {
            text = text.to_lowercase();
        }
        PathIdentity(PathIdentityKey::Folded(text))
    }

    /// Compare paths only using recorded filesystem capabilities.
    #[must_use]
    pub fn same_on(&self, other: &Self, volume: &VolumeIdentity) -> bool {
        self.identity_on(volume) == other.identity_on(volume)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FileIdentity {
    pub volume: VolumeIdentity,
    pub file_id: Option<String>,
}

/// Separates a Unix file ID's inode number from the kernel file handle.
const FILE_HANDLE_SEPARATOR: char = ':';

impl FileIdentity {
    /// The file ID of a Unix entry with inode number `inode` and, where its
    /// filesystem encodes one, the kernel file handle `handle` as text
    /// without a `:`.
    ///
    /// A Unix file ID is the entry's decimal inode number, followed on Linux
    /// by `:` and the kernel file handle `name_to_handle_at(2)` encodes for
    /// it. The handle carries the inode's generation, which ext4, xfs and
    /// btrfs change whenever they reuse an inode number, so an entry made
    /// under a just-freed number (ext4 hands it to the next entry created) is
    /// told apart from the one recorded. Where no handle is read (a
    /// filesystem that encodes none, cifs for one, or a read the kernel
    /// refuses) the ID is the inode number alone: it matches only another ID
    /// without a handle ([`file_ids_match`]), and two such IDs can't tell a
    /// reused number apart. A Windows file ID is the 64-bit file index as 16
    /// hex digits.
    #[must_use]
    pub fn unix_file_id(inode: u64, handle: Option<&str>) -> String {
        match handle {
            Some(handle) => format!("{inode}{FILE_HANDLE_SEPARATOR}{handle}"),
            None => inode.to_string(),
        }
    }

    /// The inode number a Unix file ID names; `None` for any other ID.
    #[must_use]
    pub fn unix_inode(file_id: &str) -> Option<u64> {
        file_id.split_once(FILE_HANDLE_SEPARATOR).map_or(file_id, |(inode, _)| inode).parse().ok()
    }

    /// Whether this observed identity is the `recorded` entry: the same
    /// volume and, where the recorded volume's file IDs are stable, file IDs
    /// that match ([`file_ids_match`]).
    #[must_use]
    pub fn is_recorded(&self, recorded: &Self) -> bool {
        self.volume == recorded.volume
            && (!recorded.volume.file_ids_stable
                || file_ids_match(self.file_id.as_deref(), recorded.file_id.as_deref()))
    }
}

/// Whether two file IDs name the same entry: both absent, or both present
/// and equal. For a Unix ID that is the same inode number and the same
/// kernel file handle part, both absent or both present and equal
/// ([`FileIdentity::unix_file_id`]). An ID with a handle never matches one
/// without: on Linux a handle read the kernel refuses (`EPERM`, `EOVERFLOW`)
/// gives the inode number alone, which can't prove the recorded inode's
/// generation, so the pair is an identity conflict.
#[must_use]
pub fn file_ids_match(left: Option<&str>, right: Option<&str>) -> bool {
    left == right
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ObservationFingerprint {
    pub identity: FileIdentity,
    pub size_bytes: u64,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "decimal_i128")]
    pub modified_ns: i128,
    #[serde(default)]
    pub content_sha256: Option<String>,
}

impl ObservationFingerprint {
    /// Mount-unstable file IDs must not invalidate retained decisions.
    #[must_use]
    pub fn equivalent(&self, other: &Self) -> bool {
        self.identity.volume == other.identity.volume
            && self.size_bytes == other.size_bytes
            && self.modified_ns == other.modified_ns
            && self.content_sha256 == other.content_sha256
            && (!self.identity.volume.file_ids_stable
                || file_ids_match(
                    self.identity.file_id.as_deref(),
                    other.identity.file_id.as_deref(),
                ))
    }
}

impl PartialEq for ObservationFingerprint {
    fn eq(&self, other: &Self) -> bool {
        self.equivalent(other)
    }
}
impl Eq for ObservationFingerprint {}

mod decimal_i128 {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &i128, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i128, D::Error> {
        let value = String::deserialize(deserializer)?;
        value.parse().map_err(serde::de::Error::custom)
    }
}
