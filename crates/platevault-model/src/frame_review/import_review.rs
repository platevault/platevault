#![allow(clippy::wildcard_imports)] // pure move: the parent module's imports are shared
use super::*;

/// A `SubframeSelector` table layout.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ExportLayout {
    /// `PixInsight` 1.9.x, 30 columns.
    Columns30,
    /// Module 1.8.9, 28 columns.
    Columns28,
    /// Module 1.8.8-12, 23 columns.
    Columns23,
}

/// One preamble row as recorded.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PreambleEntry {
    pub key: String,
    pub value: String,
}

/// How an import column is treated.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ColumnClass {
    Mapped,
    Unavailable,
    Identity,
    Excluded,
}

/// One CSV column with its class, units and the preamble rows the units
/// came from.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportColumn {
    pub header: String,
    pub position: u32,
    pub class: ColumnClass,
    pub units: Option<Units>,
    pub units_basis: Vec<PreambleEntry>,
    pub reason: Option<String>,
    pub warnings: Vec<String>,
}

/// A row's match state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum RowMatch {
    MatchedPath,
    MatchedName,
    Ambiguous,
    Unmatched,
    Unparsed,
    Resolved,
}

/// One cell of a mapped column: the raw text and the parsed number, or a
/// parse reason.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportCell {
    pub position: u32,
    pub raw: String,
    pub value: Option<f64>,
    pub reason: Option<String>,
}

/// The asset evidence an attached row was reviewed against.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportBasis {
    pub fingerprint: ObservationFingerprint,
    /// `null` when the asset was offline and no digest was recorded.
    pub sha256: Option<String>,
}

/// One CSV data row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportRow {
    /// 1-based line in the CSV file.
    pub line: u64,
    /// The CSV Index column, `null` for an unparsed row.
    pub index: Option<u64>,
    pub file: String,
    #[serde(rename = "match")]
    pub match_state: RowMatch,
    pub reason: Option<String>,
    pub candidates: Vec<Uuid>,
    pub asset_id: Option<Uuid>,
    pub basis: Option<ImportBasis>,
    pub values: Vec<ImportCell>,
}

/// A review's lifecycle.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImportReviewState {
    Reviewed,
    Confirmed,
}

/// The CSV file as read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportSource {
    pub path: NativePath,
    pub size_bytes: u64,
    pub sha256: String,
}

/// A durable import proposal, or the confirmed import.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportReview {
    pub review_id: Uuid,
    pub revision: Revision,
    pub state: ImportReviewState,
    pub format: ImportFormat,
    pub source: ImportSource,
    pub module_version: Option<String>,
    pub psf_type: Option<String>,
    pub preamble: Vec<PreambleEntry>,
    pub layout: ExportLayout,
    pub scope: Vec<Uuid>,
    pub columns: Vec<ImportColumn>,
    pub rows: Vec<ImportRow>,
    pub reviewed_at: String,
    pub confirmed_at: Option<String>,
}

/// Resolves an ambiguous row to one of its listed candidates.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RowResolution {
    pub index: u64,
    pub asset_id: Uuid,
}

/// The result of one confirmation commit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ConfirmedImport {
    pub review: ImportReview,
    pub attached: Vec<ImportRow>,
    pub unattached: Vec<ImportRow>,
    pub values: Vec<ImportedValue>,
}

/// Imported values are never verified.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImportVerification {
    Unverified,
}

/// Whether an imported value's asset still matches its import basis.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum Drift {
    Matches,
    Differs,
    Unknown,
}

/// One confirmed imported value, kept apart from built-in values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportedValue {
    pub import_id: Uuid,
    pub asset_id: Uuid,
    pub column: String,
    pub position: u32,
    pub label: String,
    pub value: Option<f64>,
    pub raw: String,
    pub reason: Option<String>,
    pub units: Option<Units>,
    pub units_basis: Vec<PreambleEntry>,
    pub warnings: Vec<String>,
    pub source: ValueSource,
    #[serde(rename = "match")]
    pub match_state: RowMatch,
    pub verification: ImportVerification,
    pub drift: Drift,
    pub imported_at: String,
}

/// A non-Retired scope asset offered to row matching.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCandidate {
    pub asset_id: Uuid,
    /// The absolute native path.
    pub path: NativePath,
    /// The absolute path as Unicode text, `None` when not representable.
    pub path_text: Option<String>,
    /// The final path component as Unicode text.
    pub basename: Option<String>,
    pub fingerprint: ObservationFingerprint,
    /// A SHA-256 already recorded for this fingerprint.
    pub sha256: Option<String>,
}
