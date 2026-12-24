#![allow(clippy::wildcard_imports)] // pure move: the parent module's imports are shared
use super::*;

/// A library failure. `Display` is an English diagnostic for logs and tests;
/// it never crosses IPC. The client gets [`ErrorResponse`], whose
/// [`LibraryErrorCode`] the desktop catalogues word.
#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// An `InvalidInput` refusal of one value whose field the validator
    /// names: `field` crosses IPC, `message` is the English diagnostic.
    #[error("invalid input: {message}")]
    InvalidField { field: FieldPath, message: String },
    /// A master version or Hide refused for a named reason (CAL-FR-14,
    /// CAL-FR-16); the wire code is `invalid_input` and the response carries
    /// the reason and the master it names.
    #[error("{message}")]
    MasterRefused { refusal: MasterRefusal, message: String },
    #[error("not found: {0}")]
    NotFound(String),
    #[error("revision conflict for {id}; current revision {current}")]
    Conflict { id: Uuid, current: Revision, successors: Vec<Uuid> },
    /// A request whose approved items were refused as a whole: each is gone
    /// or changed since its review, and nothing was done. The wire code is
    /// `conflict`; the response names every refused item.
    #[error("revision conflict for {id}; current revision {current}; {} approved item(s) refused", .refused.len())]
    ApprovalRefused { id: Uuid, current: Revision, refused: Box<[TrashRefusal]> },
    /// A selected window `key` is not among the windows recomputed at `site`;
    /// `current` is its Target's revision. The wire code is `conflict`.
    #[error(
        "window {key} at site {site} is not among the recomputed windows; Target {} is at \
         revision {current}",
        .key.target_id()
    )]
    WindowConflict { key: WindowKey, site: String, current: Revision },
    /// Create Project from a session row was submitted for subjects that no
    /// longer hold the session's Target: a Target edit moved the session's
    /// current association (a user confirmation or the one current Target
    /// holding its lights) since the prefill, to `current` or to none. Nothing
    /// is written. The wire code is `conflict`; the response's identity names
    /// the session.
    #[error("session {session_id} no longer resolves to a submitted Target; current {current:?}")]
    StalePrefill { session_id: Uuid, current: Option<Uuid> },
    #[error("filesystem identity conflict: {0}")]
    IdentityConflict(String),
    /// An `identity_conflict` refusing a location root whose filesystem (exFAT,
    /// `ReFS`) has no remount-stable folder ID, so a replaced folder or swapped
    /// drive could not be told from the original. The response carries
    /// [`IdentityConflictReason::NoStableFolderId`]; `detail` is the English
    /// diagnostic.
    #[error("filesystem identity conflict: {detail}")]
    NoStableFolderId { detail: String },
    /// An `identity_conflict` refusing Open: View entries the application
    /// would read no longer match their Apply snapshot (PREP-FR-10). The
    /// response names the first of them and counts the rest; `detail` is
    /// the English diagnostic.
    #[error("filesystem identity conflict: {detail}")]
    ViewDrift { drift: Box<ViewDrift>, detail: String },
    /// Adoption met `PlateVault`'s own unregistered copy at the destination: a
    /// verified copy an earlier adoption left there (CAL-FR-07, CAL-AC-08). The
    /// response's identity names that adoption operation and its scope the
    /// copy; the client offers a reviewed Move to Trash for it.
    #[error("PlateVault's own copy is at the destination: {detail}")]
    OwnCopy { operation_id: Uuid, detail: String },
    #[error("access denied: {0}")]
    AccessDenied(String),
    #[error("source unavailable: {0}")]
    SourceUnavailable(String),
    #[error("unsupported format: {0}")]
    UnsupportedFormat(String),
    #[error("metadata unreadable: {0}")]
    MetadataUnreadable(String),
    #[error("provider unavailable: {0}")]
    ProviderUnavailable(String),
    #[error("persistence failure: {0}")]
    PersistenceFailure(String),
    #[error("no verified byte proof: {0}")]
    NoByteProof(String),
    /// Symlinks can't be made where the View goes: on Windows, Developer
    /// Mode (the unprivileged symlink right) is off. Apply in Symlinks mode
    /// refuses and offers Copies for this Project; no other link kind is
    /// tried (PREP-FR-15, PREP-AC-08).
    #[error("symlinks unavailable: {0}")]
    SymlinksUnavailable(String),
    /// The processing location's filesystem holds no links (FAT, exFAT,
    /// some network shares): Apply in Symlinks mode refuses and only Copies
    /// is offered there (PREP-AC-03). The response's scope names the folder.
    #[error("links unsupported: {0}")]
    LinksUnsupported(String),
    #[error("operation canceled")]
    Canceled,
    /// A recorded correction can't reach the application: no isolated
    /// patched copy can carry `field` (PREP-FR-03, D-W123). Apply refuses
    /// before it builds, naming the held session as `identity` and the
    /// original as `path`; recording a value no FITS card can hold is
    /// refused too, naming the frame as `identity`. The wire code is
    /// `correction_format_unpatchable` for an input neither FITS nor XISF,
    /// else `correction_unpatchable`; the response names the identity, the
    /// path, the field and the refusal.
    #[error("{identity}: the corrected {field} can't be delivered: {}", .refusal.describe())]
    CorrectionUndeliverable {
        identity: Uuid,
        path: Option<NativePath>,
        field: String,
        refusal: PatchRefusal,
    },
    /// A session an open Project holds isn't Ready: Apply waits until it is
    /// Ready again (FR-034, VSEL-FR-12; D-W100, D-W140). The response's
    /// identity names the session.
    #[error("session not ready: {0}")]
    SessionNotReady(String),
    /// `error` concerning the record `identity`, the native path `scope`, or
    /// both; the innermost context that names one wins.
    #[error("{error}")]
    Context { error: Box<Self>, scope: Option<NativePath>, identity: Option<Uuid> },
}

/// The stable machine code of a [`LibraryError`]: what the client switches on
/// and the key of its user-facing message. The desktop catalogues
/// (`apps/desktop/messages/<locale>.json`) word each code as
/// `err_library_<code>`, as they word a `contracts_core` `ErrorCode` as
/// `err_<code>`. The wire strings are the kinds the catalog also records for
/// run issues, so they don't change.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum LibraryErrorCode {
    InvalidInput,
    NotFound,
    Conflict,
    IdentityConflict,
    AccessDenied,
    SourceUnavailable,
    UnsupportedFormat,
    MetadataUnreadable,
    ProviderUnavailable,
    PersistenceFailure,
    NoByteProof,
    SymlinksUnavailable,
    LinksUnsupported,
    Canceled,
    /// A recorded correction no patched copy can carry: a value FITS can't
    /// hold, or a header that can't take it.
    CorrectionUnpatchable,
    /// A recorded correction on an input neither FITS nor XISF.
    CorrectionFormatUnpatchable,
    /// A session the Project holds isn't Ready, so Apply waits.
    SessionNotReady,
    /// Adoption met `PlateVault`'s own unregistered copy at the destination; a
    /// reviewed Move to Trash for that copy is offered.
    OwnCopy,
}

impl LibraryErrorCode {
    /// The wire string serde writes.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidInput => "invalid_input",
            Self::NotFound => "not_found",
            Self::Conflict => "conflict",
            Self::IdentityConflict => "identity_conflict",
            Self::AccessDenied => "access_denied",
            Self::SourceUnavailable => "source_unavailable",
            Self::UnsupportedFormat => "unsupported_format",
            Self::MetadataUnreadable => "metadata_unreadable",
            Self::ProviderUnavailable => "provider_unavailable",
            Self::PersistenceFailure => "persistence_failure",
            Self::NoByteProof => "no_byte_proof",
            Self::SymlinksUnavailable => "symlinks_unavailable",
            Self::LinksUnsupported => "links_unsupported",
            Self::Canceled => "canceled",
            Self::CorrectionUnpatchable => "correction_unpatchable",
            Self::CorrectionFormatUnpatchable => "correction_format_unpatchable",
            Self::SessionNotReady => "session_not_ready",
            Self::OwnCopy => "own_copy",
        }
    }

    /// What the client offers for a failure with this code.
    #[must_use]
    pub const fn retry(self) -> RetryAction {
        match self {
            Self::NotFound
            | Self::AccessDenied
            | Self::SourceUnavailable
            | Self::ProviderUnavailable
            | Self::PersistenceFailure => RetryAction::Retry,
            Self::InvalidInput
            | Self::Conflict
            | Self::IdentityConflict
            | Self::MetadataUnreadable
            | Self::NoByteProof
            | Self::SymlinksUnavailable
            | Self::LinksUnsupported
            | Self::CorrectionUnpatchable
            | Self::CorrectionFormatUnpatchable
            | Self::SessionNotReady
            | Self::OwnCopy => RetryAction::Review,
            Self::UnsupportedFormat | Self::Canceled => RetryAction::None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum RetryAction {
    Retry,
    Review,
    None,
}

/// The IPC form of a [`LibraryError`]: its stable code plus the structured
/// params the client words it with. No English text crosses IPC; the client
/// shows the catalogue message for `code`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ErrorResponse {
    pub code: LibraryErrorCode,
    /// The record the failure concerns.
    pub identity: Option<Uuid>,
    /// The native path the failure concerns.
    pub scope: Option<NativePath>,
    pub retry: RetryAction,
    /// A `conflict`'s current revision.
    pub current_revision: Option<Revision>,
    /// The records that superseded a `conflict`'s record.
    // A boxed slice, so the response stays below the workspace's
    // `large-error-threshold`.
    pub successors: Box<[Uuid]>,
    /// The selected window a `conflict` found missing from the windows
    /// recomputed at its site; the key names the Target and the site. Boxed,
    /// like `correction`, so the response stays below the workspace's
    /// `large-error-threshold`.
    pub window: Option<Box<WindowKey>>,
    /// The corrected field a `correction_*` refusal names and why no
    /// isolated patched copy can carry it; boxed so the response stays
    /// below the workspace's `large-error-threshold`.
    pub correction: Option<Box<UndeliverableCorrection>>,
    /// The input field an `invalid_input` refusal names, when its validator
    /// knows which one failed; the client shows the refusal on that field.
    pub field: Option<FieldPath>,
    /// The View entries an `identity_conflict` refusing Open found changed
    /// since Apply; boxed so the response stays below the workspace's
    /// `large-error-threshold`.
    pub drift: Option<Box<ViewDrift>>,
    /// Why an `identity_conflict` refusal happened, when the client words it
    /// specially (the Add library folder dialog offers Import instead).
    pub identity_reason: Option<IdentityConflictReason>,
    /// Why an `invalid_input` refusal of a master version or Hide refused,
    /// and the master it names; boxed like `drift`.
    pub master_refusal: Option<Box<MasterRefusal>>,
    // Every approved item a Trash conflict turned back: its id and path,
    // and why (gone or changed since its review).
    pub refused: Box<[TrashRefusal]>,
}

/// The typed reason of an `identity_conflict` the client words specially.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum IdentityConflictReason {
    /// The volume's filesystem (exFAT, `ReFS`) gives folders no stable ID.
    NoStableFolderId,
}

/// Why a master cannot be added as a version or hidden (CAL-FR-14,
/// CAL-FR-16): the stable reason, the id of the master it names and, for
/// `used_by_project`, the names of the Projects using it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MasterRefusal {
    pub reason: MasterRefusalReason,
    pub master: Uuid,
    pub projects: Vec<String>,
}

impl MasterRefusal {
    /// A refusal of `master` for `reason` that names no Project.
    #[must_use]
    pub const fn new(reason: MasterRefusalReason, master: Uuid) -> Self {
        Self { reason, master, projects: Vec::new() }
    }

    /// Hide or Restore of `master`, a master the not-open Project `project`
    /// generated (RES-FR-07, CAL-FR-16): refused, the master and its file
    /// unchanged. A Closing Project reads as Closed.
    #[must_use]
    pub fn project_locked(
        master: Uuid,
        lifecycle: ProjectLifecycle,
        project: &str,
    ) -> LibraryError {
        let reason = if lifecycle == ProjectLifecycle::Archived {
            MasterRefusalReason::ProjectArchived
        } else {
            MasterRefusalReason::ProjectClosed
        };
        LibraryError::MasterRefused {
            refusal: Self { reason, master, projects: vec![project.to_owned()] },
            message: format!(
                "master {master} belongs to the {lifecycle} Project {project}; its Output is read-only"
            ),
        }
    }
}

/// The reason a master version or Hide is refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum MasterRefusalReason {
    /// A master offered as a version of itself.
    SelfVersion,
    /// The record is itself a version of another master.
    AlreadyAVersion,
    /// The offered master already has versions or belongs to a record.
    HasVersions,
    /// A hidden master gets no versions and is no version.
    Hidden,
    /// The offered master holds the bytes of a version already there.
    Duplicate,
    KindDiffers,
    CameraDiffers,
    /// A flat's filter differs.
    ChannelDiffers,
    OpticalTrainDiffers,
    /// Binning, sensor size, gain, offset, readout mode or temperature.
    SettingsDiffer,
    NoCaptureDate,
    /// Several cameras of this model; name the camera first.
    CameraAmbiguous,
    /// The records of its bytes chose different cameras; name the camera first.
    CameraConflict,
    /// Hide of a master that is already hidden.
    AlreadyHidden,
    /// Hide of a master a Project uses; `projects` names them.
    UsedByProject,
    /// Hide or Restore of a master a Closed (or Closing) Project generated
    /// (RES-FR-07, CAL-FR-16); `projects` names it.
    ProjectClosed,
    /// As `ProjectClosed`, for an Archived Project.
    ProjectArchived,
    /// Resolve of a master whose camera records do not conflict.
    NoCameraConflict,
    /// Resolve with a camera the records of the master did not choose.
    CameraOutsideConflict,
}

/// The View entries that differ from their Apply snapshot: the first few by
/// View-relative path, and how many more there are (PREP-FR-10).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ViewDrift {
    pub entries: Vec<NativePath>,
    pub more: u32,
}

/// The stable machine path of the input field a refusal names: the wire
/// (camelCase) names from the validated value down to the field, joined by
/// `.`, such as `minAltitudeDeg` or `moonAvoidance.Ha.distanceDeg`. Never
/// English text; the client maps it onto the form field holding the value.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FieldPath(Box<str>);

impl FieldPath {
    /// The path of the field named `name` on the validated value.
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self(name.into())
    }

    /// This path below `parent`, the field of the enclosing value that holds
    /// the value this path is relative to.
    #[must_use]
    pub fn within(self, parent: &str) -> Self {
        Self(format!("{parent}.{}", self.0).into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for FieldPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A corrected capture field no isolated patched copy can carry, and why.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct UndeliverableCorrection {
    pub field: String,
    pub refusal: PatchRefusal,
}

impl LibraryError {
    /// Convert filesystem failure while retaining its affected path.
    #[must_use]
    pub fn from_io(path: &Path, error: &std::io::Error) -> Self {
        let message = error.to_string();
        let error = match error.kind() {
            std::io::ErrorKind::PermissionDenied => Self::AccessDenied(message),
            std::io::ErrorKind::NotFound => Self::NotFound(message),
            _ => Self::SourceUnavailable(message),
        };
        Self::Context {
            error: Box::new(error),
            scope: Some(NativePath::from_path(path)),
            identity: None,
        }
    }

    /// An `InvalidInput` refusal of the field at `field`, its path on the
    /// validated value (see [`FieldPath`]), `message` the English diagnostic.
    #[must_use]
    pub fn invalid_field(field: &str, message: impl Into<String>) -> Self {
        Self::InvalidField { field: FieldPath::new(field), message: message.into() }
    }

    /// This refusal of a value as the refusal of the field `parent` of the
    /// enclosing value that holds it, so an outer validator names the field
    /// from its own value down: a named field moves below `parent`, and a
    /// refusal of the whole value names `parent`. Any other failure is
    /// unchanged.
    #[must_use]
    pub fn within_field(self, parent: &str) -> Self {
        match self {
            Self::InvalidField { field, message } => {
                Self::InvalidField { field: field.within(parent), message }
            }
            Self::InvalidInput(message) => Self::invalid_field(parent, message),
            Self::Context { error, scope, identity } => {
                Self::Context { error: Box::new(error.within_field(parent)), scope, identity }
            }
            error => error,
        }
    }

    /// The input field this failure names; a [`Self::Context`] has its
    /// inner error's.
    #[must_use]
    pub fn field(&self) -> Option<&FieldPath> {
        match self {
            Self::InvalidField { field, .. } => Some(field),
            Self::Context { error, .. } => error.field(),
            _ => None,
        }
    }

    /// This failure naming `identity` as the record it concerns, unless it
    /// names one already: a conflict names its own record and a context keeps
    /// its identity. A request over many records uses it to say which failed.
    #[must_use]
    pub fn concerning(self, identity: Uuid) -> Self {
        match self {
            Self::Context { error, scope, identity: None } => {
                Self::Context { error, scope, identity: Some(identity) }
            }
            error @ (Self::Context { .. }
            | Self::Conflict { .. }
            | Self::ApprovalRefused { .. }
            | Self::WindowConflict { .. }
            | Self::StalePrefill { .. }
            | Self::OwnCopy { .. }
            | Self::CorrectionUndeliverable { .. }) => error,
            error => {
                Self::Context { error: Box::new(error), scope: None, identity: Some(identity) }
            }
        }
    }

    /// The stable code the client words this failure by; a [`Self::Context`]
    /// has its inner error's.
    #[must_use]
    pub fn code(&self) -> LibraryErrorCode {
        match self {
            Self::InvalidInput(_) | Self::InvalidField { .. } | Self::MasterRefused { .. } => {
                LibraryErrorCode::InvalidInput
            }
            Self::NotFound(_) => LibraryErrorCode::NotFound,
            Self::Conflict { .. }
            | Self::WindowConflict { .. }
            | Self::ApprovalRefused { .. }
            | Self::StalePrefill { .. } => LibraryErrorCode::Conflict,
            Self::IdentityConflict(_) | Self::NoStableFolderId { .. } | Self::ViewDrift { .. } => {
                LibraryErrorCode::IdentityConflict
            }
            Self::AccessDenied(_) => LibraryErrorCode::AccessDenied,
            Self::OwnCopy { .. } => LibraryErrorCode::OwnCopy,
            Self::SourceUnavailable(_) => LibraryErrorCode::SourceUnavailable,
            Self::UnsupportedFormat(_) => LibraryErrorCode::UnsupportedFormat,
            Self::MetadataUnreadable(_) => LibraryErrorCode::MetadataUnreadable,
            Self::ProviderUnavailable(_) => LibraryErrorCode::ProviderUnavailable,
            Self::PersistenceFailure(_) => LibraryErrorCode::PersistenceFailure,
            Self::NoByteProof(_) => LibraryErrorCode::NoByteProof,
            Self::SymlinksUnavailable(_) => LibraryErrorCode::SymlinksUnavailable,
            Self::LinksUnsupported(_) => LibraryErrorCode::LinksUnsupported,
            Self::Canceled => LibraryErrorCode::Canceled,
            Self::SessionNotReady(_) => LibraryErrorCode::SessionNotReady,
            Self::CorrectionUndeliverable { refusal: PatchRefusal::UnsupportedFormat, .. } => {
                LibraryErrorCode::CorrectionFormatUnpatchable
            }
            Self::CorrectionUndeliverable { .. } => LibraryErrorCode::CorrectionUnpatchable,
            Self::Context { error, .. } => error.code(),
        }
    }

    /// Attach affected identity/scope to the stable IPC failure shape.
    #[must_use]
    pub fn response(&self, identity: Option<Uuid>, scope: Option<NativePath>) -> ErrorResponse {
        if let Self::Context { error, scope: stored_scope, identity: stored_identity } = self {
            return error.response(stored_identity.or(identity), stored_scope.clone().or(scope));
        }
        let code = self.code();
        let mut response = ErrorResponse {
            code,
            identity,
            scope,
            retry: code.retry(),
            current_revision: None,
            successors: Box::default(),
            window: None,
            correction: None,
            field: None,
            drift: None,
            identity_reason: None,
            master_refusal: None,
            refused: Box::default(),
        };
        match self {
            Self::Conflict { id, current, successors } => {
                response.identity = Some(*id);
                response.current_revision = Some(*current);
                response.successors = successors.as_slice().into();
            }
            Self::ApprovalRefused { id, current, refused } => {
                response.identity = Some(*id);
                response.current_revision = Some(*current);
                response.refused.clone_from(refused);
            }
            Self::StalePrefill { session_id, .. } => response.identity = Some(*session_id),
            Self::WindowConflict { key, current, .. } => {
                response.identity = Some(key.target_id());
                response.current_revision = Some(*current);
                response.window = Some(Box::new(*key));
            }
            Self::CorrectionUndeliverable { identity, path, field, refusal } => {
                response.identity = Some(*identity);
                if path.is_some() {
                    response.scope.clone_from(path);
                }
                response.correction = Some(Box::new(UndeliverableCorrection {
                    field: field.clone(),
                    refusal: *refusal,
                }));
            }
            Self::InvalidField { field, .. } => response.field = Some(field.clone()),
            Self::MasterRefused { refusal, .. } => {
                response.identity = Some(refusal.master);
                response.master_refusal = Some(Box::new(refusal.clone()));
            }
            Self::ViewDrift { drift, .. } => response.drift = Some(drift.clone()),
            Self::NoStableFolderId { .. } => {
                response.identity_reason = Some(IdentityConflictReason::NoStableFolderId);
            }
            Self::OwnCopy { operation_id, .. } => response.identity = Some(*operation_id),
            _ => {}
        }
        response
    }
}

/// The abort message the catalog's session-hold triggers raise when a write
/// reaches a library session a started import holds and the writing
/// transaction is not that import's (spec 071, astro_plan-c3vln).
pub const SESSION_HELD: &str = "session held by an import";

impl From<sqlx::Error> for LibraryError {
    fn from(error: sqlx::Error) -> Self {
        if matches!(error, sqlx::Error::RowNotFound) {
            Self::NotFound("catalog record".into())
        } else if matches!(&error, sqlx::Error::Database(db) if db.message() == SESSION_HELD) {
            Self::Conflict { id: uuid::Uuid::nil(), current: 0, successors: Vec::new() }
        } else {
            Self::PersistenceFailure(error.to_string())
        }
    }
}
impl From<serde_json::Error> for LibraryError {
    fn from(error: serde_json::Error) -> Self {
        Self::InvalidInput(error.to_string())
    }
}
