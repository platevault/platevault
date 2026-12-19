// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Application profiles (spec 069 PREP-FR-01/02): the application a Project's
//! View is opened in, its arguments and its verified capabilities, and the
//! corrected header fields a patched copy carries (PREP-FR-03).

use std::ffi::{OsStr, OsString};
use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{LibraryError, NativePath, Revision};

// ---------------------------------------------------------------------------
// Profiles (PREP-FR-01, PREP-FR-02)
// ---------------------------------------------------------------------------

/// The application a Project's View opens in. `Generic` is Open in... with
/// a configured executable and arguments. Spec rule (PREP-FR-02, D04): no
/// profile is a verified profile without input, layout, configuration and
/// recognised-output evidence, and a `Generic` one never is.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ProfileKind {
    /// `PixInsight` with its Weighted Batch Preprocessing script.
    Wbpp,
    Siril,
    /// SETI Astro Suite Pro.
    Seti,
    Generic,
}

/// How the application treats the files it is given (D04). Only recorded
/// evidence makes it `ReadOnly`; until then it is `Unknown`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum InputBehavior {
    ReadOnly,
    /// The application may write to, rename or rewrite its inputs.
    WriteProne,
    #[default]
    Unknown,
}

impl fmt::Display for InputBehavior {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ReadOnly => "read-only",
            Self::WriteProne => "write-prone",
            Self::Unknown => "unknown",
        })
    }
}

/// The capabilities D04 requires evidence for before a verified-profile claim.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum Capability {
    /// What the application does to its input files.
    Input,
    /// The folder layout it loads.
    Layout,
    /// How it is configured to load the View it is handed.
    Configuration,
    /// Output it writes that `PlateVault` recognizes.
    RecognizedOutput,
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Input => "input behaviour",
            Self::Layout => "folder layout",
            Self::Configuration => "configuration",
            Self::RecognizedOutput => "recognized output",
        })
    }
}

/// One recorded piece of capability evidence: what was observed, and where.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CapabilityProof {
    pub capability: Capability,
    pub evidence: String,
}

/// A profile's recorded capability evidence (D04). Nothing is claimed
/// without a proof: read-only input needs an `Input` proof.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CapabilityEvidence {
    /// What the application does to the files it is handed (D04,
    /// PREP-AC-11).
    #[serde(default)]
    pub input_behavior: InputBehavior,
    #[serde(default)]
    pub proofs: Vec<CapabilityProof>,
    /// How Apply delivers corrected header values to this application
    /// (PREP-FR-03). `Configuration` needs a recorded `Configuration` proof.
    #[serde(default)]
    pub correction_route: CorrectionRoute,
    /// Capabilities known not to work with this application, for the Apply
    /// sheet to name (PREP-AC-07). A capability with a proof is not here.
    #[serde(default)]
    pub unsupported: Vec<Capability>,
}

impl CapabilityEvidence {
    /// The route Apply delivers corrected values by, and the Applications
    /// page reports: the one place that decides it.
    // shortcut: no configuration delivery is built, so every profile gets
    // patched copies whatever it claims; return `Configuration` here once an
    // application's settings can take corrected values.
    #[must_use]
    pub fn delivered_route(&self) -> CorrectionRoute {
        CorrectionRoute::PatchedCopies
    }

    fn proves(&self, capability: Capability) -> bool {
        self.proofs.iter().any(|proof| proof.capability == capability)
    }

    /// Whether the application is evidenced to leave its inputs unchanged:
    /// read-only input with a recorded `Input` proof (D04). Recorded for the
    /// user; it refuses no mode and no launch (PREP-AC-11, owner ruling
    /// 2026-12-18).
    #[must_use]
    pub fn inputs_read_only(&self) -> bool {
        self.input_behavior == InputBehavior::ReadOnly && self.proves(Capability::Input)
    }

    /// # Errors
    /// `InvalidInput` for blank evidence, or a claim without its proof.
    pub fn validate(&self) -> Result<(), LibraryError> {
        if let Some(index) = self.proofs.iter().position(|proof| proof.evidence.trim().is_empty()) {
            return Err(LibraryError::invalid_field(
                &format!("proofs.{index}.evidence"),
                "capability evidence names what was observed",
            ));
        }
        if self.input_behavior == InputBehavior::ReadOnly && !self.inputs_read_only() {
            return Err(LibraryError::invalid_field(
                "inputBehavior",
                "read-only input needs recorded input-behaviour evidence",
            ));
        }
        if self.correction_route == CorrectionRoute::Configuration
            && !self.proves(Capability::Configuration)
        {
            return Err(LibraryError::invalid_field(
                "correctionRoute",
                "the configuration route needs recorded configuration evidence",
            ));
        }
        if let Some(index) = self.unsupported.iter().position(|capability| self.proves(*capability))
        {
            return Err(LibraryError::invalid_field(
                &format!("unsupported.{index}"),
                "a capability with recorded evidence is not unsupported",
            ));
        }
        Ok(())
    }
}

/// The argument placeholders a profile's launch arguments may hold: Open
/// hands the tool the Project's `View/` (PREP-FR-13), never the whole
/// Project folder or `Output/` (PREP-FR-07).
pub const PROFILE_PLACEHOLDERS: [&str; 1] = ["{view}"];

/// What the user enters for a profile.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ProfileInput {
    pub name: String,
    pub kind: ProfileKind,
    /// Configured or located by the user; none is assumed.
    pub executable: Option<NativePath>,
    /// Launch arguments; `{view}` stands for the Project's `View/`.
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub capability_evidence: CapabilityEvidence,
}

impl ProfileInput {
    /// # Errors
    /// `InvalidInput` for a blank name, an unknown `{placeholder}`, or
    /// capability evidence [`CapabilityEvidence::validate`] refuses.
    pub fn validate(&self) -> Result<(), LibraryError> {
        if self.name.trim().is_empty() {
            return Err(LibraryError::invalid_field("name", "a profile needs a name"));
        }
        if let Some(executable) = &self.executable {
            // The check runs in the caller's directory and the launch in the
            // View: only a full path names one program for both.
            match executable.to_path_buf() {
                Ok(path)
                    if path.is_absolute() && !path.as_os_str().as_encoded_bytes().contains(&0) => {}
                Ok(_) => {
                    return Err(LibraryError::invalid_field(
                        "executable",
                        "give the full path of the application",
                    ));
                }
                // A path of another system, or one this system can't hold,
                // would be saved and read as missing later.
                Err(_) => {
                    return Err(LibraryError::invalid_field(
                        "executable",
                        "this isn't a path on this system",
                    ));
                }
            }
        }
        for (index, arg) in self.args.iter().enumerate() {
            let invalid =
                |message: String| LibraryError::invalid_field(&format!("args.{index}"), message);
            let mut rest = arg.as_str();
            while let Some(start) = rest.find('{') {
                let tail = &rest[start..];
                let end =
                    tail.find('}').ok_or_else(|| invalid(format!("unclosed '{{' in {arg}")))?;
                if !PROFILE_PLACEHOLDERS.contains(&&tail[..=end]) {
                    return Err(invalid(format!(
                        "{} is not a placeholder; use {}",
                        &tail[..=end],
                        PROFILE_PLACEHOLDERS.join(", ")
                    )));
                }
                rest = &tail[end + 1..];
            }
        }
        self.capability_evidence
            .validate()
            .map_err(|error| error.within_field("capabilityEvidence"))
    }
}

/// How corrected header values reach an application (PREP-FR-03). Every
/// profile reports `PatchedCopies` until `Configuration` evidence is recorded
/// for it. Apply plans isolated patched copies on either route: no
/// configuration delivery is built, and a Configuration proof only says the
/// application can load the View.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum CorrectionRoute {
    #[default]
    PatchedCopies,
    Configuration,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct Profile {
    pub id: Uuid,
    pub name: String,
    pub kind: ProfileKind,
    pub executable: Option<NativePath>,
    pub args: Vec<String>,
    /// How Apply delivers this profile's corrected values: the route in
    /// `capability_evidence`, read by the Applications page and by Apply.
    pub correction_route: CorrectionRoute,
    pub capability_evidence: CapabilityEvidence,
    pub revision: Revision,
    pub created_at: String,
    pub updated_at: String,
}

impl Profile {
    /// The arguments a launch hands the application: every launch argument
    /// stays one argument (never re-split on spaces) with `{view}` replaced
    /// by the Project's View folder (PREP-FR-02, PREP-FR-13). The folder is
    /// spliced in as the OS holds it: a path that isn't valid text reaches the
    /// application unaltered.
    #[must_use]
    pub fn launch_args(&self, view: &OsStr) -> Vec<OsString> {
        self.args
            .iter()
            .map(|arg| {
                let mut out = OsString::new();
                for (index, part) in arg.split("{view}").enumerate() {
                    if index > 0 {
                        out.push(view);
                    }
                    out.push(part);
                }
                out
            })
            .collect()
    }
}

/// What a profile's configured executable is on this machine.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ExecutableStatus {
    /// The profile names no executable yet.
    NotConfigured,
    /// The path is gone.
    Missing,
    /// The path is a folder, or a link to nothing.
    NotAFile,
    /// A file this user may not run.
    NotExecutable,
    Ready,
}

/// The result of checking a profile's executable (PREP-AC-10): Open is
/// offered only for `Ready`; otherwise Choose application or Reveal View.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ProfileCheck {
    pub profile_id: Uuid,
    pub executable: ExecutableStatus,
}

/// An installed application found in a standard place (PREP-FR-01). Nothing
/// is recorded until the user adds it as a profile.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct DetectedApplication {
    pub name: String,
    pub kind: ProfileKind,
    pub executable: NativePath,
}

/// One corrected field of an input: the catalog value next to the header
/// value the application reads unless a patched copy carries the catalog one.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CorrectedField {
    /// The capture field as the catalog names it, such as `filter`.
    pub field: String,
    /// The FITS keywords a patched copy writes; empty when `PlateVault`
    /// patches no keyword for this field.
    pub keywords: Vec<String>,
    /// The value the source header holds.
    pub header: Option<String>,
    /// The confirmed catalog value.
    pub catalog: Option<String>,
}
