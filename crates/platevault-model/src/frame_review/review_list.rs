#![allow(clippy::wildcard_imports)] // pure move: the parent module's imports are shared
use super::*;

// ---------------------------------------------------------------------------
// Review lists (PIX-FR-14, PIX-FR-16, PIX-FR-18)
// ---------------------------------------------------------------------------

/// Where Review frames opened (PIX-FR-17, PIX-FR-18). A session's own intake
/// review lists through `session_review_list`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ReviewContext {
    /// A Project's candidate sessions. Home's "Review N new frames" opens it
    /// filtered to Unreviewed (PRJ-FR-18 rule 1).
    ProjectCandidates { project_id: Uuid },
}

/// The review label of a frame's library quality (PIX-FR-14), in sort
/// order. Quality is global (D-W42): a Project leaves frames out through
/// its own frame choices, never through a review label.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum QualityLabel {
    Unreviewed,
    Picked,
    Rejected,
}

impl QualityLabel {
    /// A decision still pending its rehash keeps its label beside its
    /// visible pending quality; one whose bytes changed, or copies that
    /// disagree, read Unreviewed.
    #[must_use]
    pub const fn of(quality: &ApplicableQuality) -> Self {
        match quality {
            ApplicableQuality::Unusable
            | ApplicableQuality::VerificationPending { previous: Quality::Unusable } => {
                Self::Rejected
            }
            ApplicableQuality::Usable
            | ApplicableQuality::VerificationPending { previous: Quality::Usable } => Self::Picked,
            _ => Self::Unreviewed,
        }
    }
}

/// One Review frames mark (PIX-FR-14): P, X or U, the frame copy's library
/// quality decision.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ReviewMark {
    pub asset: ExpectedAsset,
    pub quality: Quality,
}

/// ⌥1–⌥4: All, Picked, Rejected or Unreviewed (D-W14), and `ChangedContent`:
/// only the frames whose bytes drifted from their review (LIB-FR-09).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ReviewFilter {
    #[default]
    All,
    Picked,
    Rejected,
    Unreviewed,
    /// Frames whose applicable quality is `ChangedContent`; each keeps its
    /// historical decision in `quality.previous` and its Unreviewed label,
    /// and the `Unreviewed` filter leaves it out.
    ChangedContent,
}

impl ReviewFilter {
    #[must_use]
    pub const fn admits(self, quality: &ApplicableQuality) -> bool {
        let changed = matches!(quality, ApplicableQuality::ChangedContent { .. });
        match self {
            Self::All => true,
            Self::ChangedContent => changed,
            // A drifted frame sits outside the applicable Unreviewed bucket
            // until reconfirmed or its reviewed bytes return (LIB-FR-09).
            Self::Unreviewed => {
                !changed && matches!(QualityLabel::of(quality), QualityLabel::Unreviewed)
            }
            Self::Picked => matches!(QualityLabel::of(quality), QualityLabel::Picked),
            Self::Rejected => matches!(QualityLabel::of(quality), QualityLabel::Rejected),
        }
    }
}

/// The column a review list orders by (PIX-FR-16). Ties, and frames without
/// a value, follow in capture order; frames without a value sort last.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ReviewSortKey {
    /// Capture start (DATE-OBS).
    #[default]
    Captured,
    /// The displayed name.
    Name,
    Label,
    Filter,
    Exposure,
    /// A built-in metric's measured value; a frame without one is Not measured.
    Metric {
        metric: MetricId,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SortDirection {
    #[default]
    Asc,
    Desc,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ReviewSort {
    pub key: ReviewSortKey,
    pub direction: SortDirection,
}

/// How frame names read (PIX-FR-16): display only, never a rename.
#[derive(Clone, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum NameTemplate {
    /// The file name: the default preset.
    #[default]
    FileName,
    /// A naming-token template resolved with its fallbacks (STO-IMP-FR-07).
    Tokens { template: String },
}

/// A frame's displayed name with the full path shown on hover and in the
/// inspector.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct DisplayName {
    pub asset_id: Uuid,
    pub name: String,
    /// The copy's absolute path.
    pub path: NativePath,
    /// Every naming token that took its fallback, in template order.
    pub fallbacks: Vec<NamingFallback>,
    /// Naming tokens left out of `name` for having no value, in template
    /// order (STO-IMP-FR-07).
    #[serde(default)]
    pub omitted: Vec<String>,
    /// The template named nothing for this frame (every token in it had no
    /// value), so `name` is the file name instead. Display only: a
    /// destination refuses such a frame.
    #[serde(default)]
    pub unnamed: bool,
}

/// One listed frame: a logical capture (D16) shown, previewed and marked
/// through one copy outside the Trash.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ReviewFrame {
    /// The copy the frame is reviewed through.
    pub asset: Asset,
    pub session_id: Uuid,
    pub display: DisplayName,
    pub label: QualityLabel,
    /// The capture's applicable quality the label reads.
    pub quality: ApplicableQuality,
    /// The capture's other copies outside the Trash.
    pub other_copies: Vec<Uuid>,
    pub state: FrameState,
    /// Arcseconds per pixel from the copy's focal length, pixel size and frame
    /// size; `None` when any is unknown. Rust owns the conversion, so a client
    /// converts a pixel measurement to arcseconds through this and no port.
    pub pixel_scale_arcsec: Option<f64>,
}

/// Frames per label over the whole context, whatever the label filter. A
/// Trashed frame counts nowhere.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ReviewCounts {
    pub all: u64,
    pub picked: u64,
    pub rejected: u64,
    pub unreviewed: u64,
    /// Frames the `ChangedContent` filter admits. They count in no other
    /// bucket but `all`, though their label reads Unreviewed (LIB-FR-09).
    pub changed_content: u64,
}

impl ReviewCounts {
    pub const fn count(&mut self, quality: &ApplicableQuality) {
        self.all += 1;
        if matches!(quality, ApplicableQuality::ChangedContent { .. }) {
            self.changed_content += 1;
            return;
        }
        match QualityLabel::of(quality) {
            QualityLabel::Unreviewed => self.unreviewed += 1,
            QualityLabel::Picked => self.picked += 1,
            QualityLabel::Rejected => self.rejected += 1,
        }
    }
}

/// `pix_review_list`: the context's frames the filter admits, sorted.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ReviewList {
    pub context: ReviewContext,
    /// The Project whose candidates the list reads.
    pub project_id: Uuid,
    pub filter: ReviewFilter,
    pub counts: ReviewCounts,
    pub frames: Vec<ReviewFrame>,
}

/// What one Review frames mark wrote: the decided frame copy.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ReviewMarked {
    pub asset: Asset,
}
