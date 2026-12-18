// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Settings > Naming (spec 071 STO-IMP-FR-07): per-frame-type naming templates
//! Import and Archive lay files out with.
//!
//! The token vocabulary, per-type defaults, validator and resolver are the
//! legacy `patterns` crate's, unchanged. A template is validated when it is
//! previewed, again before it is saved and again every time a stored template
//! is resolved, so a row that bypassed the editor can never escape the
//! destination: path traversal and Windows reserved names are refused, names
//! are sanitized and lengths are capped. Only overridden types are stored.

use patterns::{
    default_pattern, resolve_pattern_str, resolve_token_value, validate_pattern_str,
    FrameTypeClass, MetadataBundle,
};

use crate::library::Library;
use persistence_library::{NamingChange, SettingsAttempt};
use serde_json::Value;

use crate::{
    ActivityOperation, LibraryError, NamingFrameType, NamingMetadata, NamingResolution,
    NamingTemplate,
};

/// Longest template accepted, matching the resolver's relative path cap.
const MAX_TEMPLATE_CHARS: usize = 200;

impl Library {
    /// Every frame type's effective template beside its default.
    ///
    /// # Errors
    /// `PersistenceFailure` when the overrides cannot be read.
    pub async fn naming_templates(&self) -> Result<Vec<NamingTemplate>, LibraryError> {
        let overrides = self.catalog().naming_overrides().await?;
        Ok(NamingFrameType::ALL.map(|class| template_of(class, &overrides)).to_vec())
    }

    /// Validate and save a frame type's template. A template equal to the
    /// type's default removes its override instead of storing it.
    ///
    /// # Errors
    /// `InvalidInput` naming the problem for an empty, overlong or unknown-token
    /// template, path traversal, a reserved name or an unrenderable segment;
    /// nothing is stored. `PersistenceFailure` when the write cannot commit.
    pub async fn save_naming_template(
        &self,
        frame_type: NamingFrameType,
        template: &str,
    ) -> Result<NamingTemplate, LibraryError> {
        let (saved, stored) = prepare_save(frame_type, template)?;
        self.catalog().set_naming_override(frame_type, stored).await?;
        Ok(saved)
    }

    /// [`Self::save_naming_template`] that also records the edit for Activity
    /// in the same transaction, with the template read inside it. The row is
    /// returned for the caller to announce after the commit.
    ///
    /// # Errors
    /// As [`Self::save_naming_template`]; `PersistenceFailure` also when the
    /// edit cannot be recorded, and then nothing is saved.
    pub async fn save_naming_template_recorded(
        &self,
        frame_type: NamingFrameType,
        template: &str,
        attempt: &SettingsAttempt,
    ) -> Result<(NamingTemplate, Option<ActivityOperation>), LibraryError> {
        let (saved, stored) = prepare_save(frame_type, template)?;
        let row = self
            .catalog()
            .save_naming_recorded(NamingChange::Set(frame_type, stored), attempt, |overrides| {
                template_value(&template_of(frame_type, overrides))
            })
            .await?;
        Ok((saved, row))
    }

    /// [`Self::save_naming_template_recorded`], only while the frame type's
    /// stored override is still `expected` (`None`: no override), checked
    /// inside the write's transaction.
    ///
    /// # Errors
    /// As [`Self::save_naming_template_recorded`]; `Conflict` when the stored
    /// override is not `expected`, with nothing written.
    pub async fn save_naming_template_if_recorded(
        &self,
        frame_type: NamingFrameType,
        template: &str,
        expected: Option<&str>,
        attempt: &SettingsAttempt,
    ) -> Result<(NamingTemplate, Option<ActivityOperation>), LibraryError> {
        let (saved, stored) = prepare_save(frame_type, template)?;
        let row = self
            .catalog()
            .save_naming_recorded(
                NamingChange::SetIf { frame_type, stored, expected },
                attempt,
                |overrides| template_value(&template_of(frame_type, overrides)),
            )
            .await?;
        Ok((saved, row))
    }

    /// Delete every override and return the per-type defaults.
    ///
    /// # Errors
    /// `PersistenceFailure` when the write cannot commit.
    pub async fn restore_naming_defaults(&self) -> Result<Vec<NamingTemplate>, LibraryError> {
        self.catalog().clear_naming_overrides().await?;
        Ok(NamingFrameType::ALL.map(|class| template_of(class, &[])).to_vec())
    }

    /// [`Self::restore_naming_defaults`] that also records the edit for
    /// Activity in the same transaction, as [`Self::save_naming_template_recorded`].
    ///
    /// # Errors
    /// `PersistenceFailure` when the write or the record cannot commit.
    pub async fn restore_naming_defaults_recorded(
        &self,
        attempt: &SettingsAttempt,
    ) -> Result<(Vec<NamingTemplate>, Option<ActivityOperation>), LibraryError> {
        let row = self
            .catalog()
            .save_naming_recorded(NamingChange::ClearAll, attempt, |overrides| {
                NamingFrameType::ALL
                    .map(|class| template_value(&template_of(class, overrides)))
                    .to_vec()
                    .into()
            })
            .await?;
        Ok((NamingFrameType::ALL.map(|class| template_of(class, &[])).to_vec(), row))
    }

    /// Live preview: validate an unsaved template and resolve it against
    /// `sample`, or the frame type's built-in sample, naming every token left
    /// out for having no value. Stores nothing.
    ///
    /// A valid template that names no folder for this sample (every token in
    /// it is missing) is `Ok` with an empty `relative_path` and the tokens in
    /// `omitted`: the sample has no name, the template is still savable. Only
    /// a destination refuses an empty name.
    ///
    /// # Errors
    /// `InvalidInput` naming the problem, as for [`Self::save_naming_template`].
    pub fn preview_naming(
        frame_type: NamingFrameType,
        template: &str,
        sample: Option<NamingMetadata>,
    ) -> Result<NamingResolution, LibraryError> {
        let template = template.trim();
        check_template(frame_type, template)?;
        let sample = sample.unwrap_or_else(|| sample_metadata(frame_type));
        Ok(match render_template(frame_type, template, &sample)? {
            Rendered::Named(resolution) => resolution,
            Rendered::Empty { omitted } => NamingResolution {
                template: template.to_owned(),
                relative_path: String::new(),
                fallbacks: Vec::new(),
                omitted,
            },
        })
    }

    /// Frame Review's token name for one frame: as [`Self::preview_naming`],
    /// except that a frame whose every token is missing (so the template names
    /// no folder for it) is `Ok(None)` with the tokens left out, not an error.
    /// Frame Review then shows that row under its file name; only a
    /// destination refuses an empty name.
    ///
    /// # Errors
    /// `InvalidInput` for an invalid template or an unsafe metadata value.
    pub(crate) fn display_naming(
        frame_type: NamingFrameType,
        template: &str,
        metadata: &NamingMetadata,
    ) -> Result<(Option<NamingResolution>, Vec<String>), LibraryError> {
        let template = template.trim();
        check_template(frame_type, template)?;
        let rendered = render_template(frame_type, template, metadata)?;
        Ok(match rendered {
            Rendered::Named(resolution) => {
                let omitted = resolution.omitted.clone();
                (Some(resolution), omitted)
            }
            Rendered::Empty { omitted } => (None, omitted),
        })
    }

    /// Resolve a frame's relative destination folder from its type's effective
    /// template, validating the stored template again first.
    ///
    /// # Errors
    /// `InvalidInput` when the stored template or a metadata value is refused
    /// (path traversal, reserved name, length cap, unknown token);
    /// `PersistenceFailure` when the overrides cannot be read.
    pub async fn resolve_naming(
        &self,
        frame_type: NamingFrameType,
        metadata: &NamingMetadata,
    ) -> Result<NamingResolution, LibraryError> {
        match self.destination_naming(frame_type, metadata).await? {
            Rendered::Named(resolution) => Ok(resolution),
            Rendered::Empty { omitted } => Err(LibraryError::invalid_field(
                "template.names_no_folder",
                names_no_folder(frame_type, &omitted),
            )),
        }
    }

    /// As [`Self::resolve_naming`], but a destination that names no folder is
    /// [`Rendered::Empty`] with the tokens left out, so Import can keep their
    /// names on the held row.
    pub(crate) async fn destination_naming(
        &self,
        frame_type: NamingFrameType,
        metadata: &NamingMetadata,
    ) -> Result<Rendered, LibraryError> {
        let overrides = self.catalog().naming_overrides().await?;
        resolve_with(frame_type, &overrides, metadata)
    }
}

/// Why a destination whose every token is missing is refused, naming them.
pub(crate) fn names_no_folder(frame_type: NamingFrameType, omitted: &[String]) -> String {
    format!(
        "naming template for {}: no value for {}, so the template names no folder",
        frame_type.as_str(),
        omitted.join(", ")
    )
}

const fn class_of(frame_type: NamingFrameType) -> FrameTypeClass {
    match frame_type {
        NamingFrameType::Light => FrameTypeClass::Light,
        NamingFrameType::Flat => FrameTypeClass::Flat,
        NamingFrameType::Dark => FrameTypeClass::Dark,
        NamingFrameType::Bias => FrameTypeClass::Bias,
        NamingFrameType::MasterFlat => FrameTypeClass::MasterFlat,
        NamingFrameType::MasterDark => FrameTypeClass::MasterDark,
        NamingFrameType::MasterBias => FrameTypeClass::MasterBias,
    }
}

fn default_template(frame_type: NamingFrameType) -> &'static str {
    default_pattern(class_of(frame_type))
}

/// Render a frame's destination folder from its type's effective template
/// among `overrides` already read, validating the template again first. A
/// template whose every token has no value is [`Rendered::Empty`].
///
/// # Errors
/// `InvalidInput` when the template or a metadata value is refused.
pub(crate) fn resolve_with(
    frame_type: NamingFrameType,
    overrides: &[(NamingFrameType, String)],
    metadata: &NamingMetadata,
) -> Result<Rendered, LibraryError> {
    let template = template_of(frame_type, overrides).template;
    check_template(frame_type, &template)?;
    render_template(frame_type, &template, metadata)
}

fn template_of(
    frame_type: NamingFrameType,
    overrides: &[(NamingFrameType, String)],
) -> NamingTemplate {
    let default_template = default_template(frame_type);
    let stored = overrides.iter().find(|(class, _)| *class == frame_type);
    NamingTemplate {
        frame_type,
        template: stored.map_or(default_template, |(_, template)| template).to_owned(),
        default_template: default_template.to_owned(),
        overridden: stored.is_some(),
    }
}

/// An `InvalidInput` refusal of the template field. `reason` is the stable
/// machine code the editor words from its catalogue (`template.<reason>`);
/// `problem` is the English diagnostic, which never crosses IPC.
fn invalid(
    frame_type: NamingFrameType,
    reason: &str,
    problem: impl std::fmt::Display,
) -> LibraryError {
    LibraryError::invalid_field(
        &format!("template.{reason}"),
        format!("naming template for {}: {problem}", frame_type.as_str()),
    )
}

fn pattern_reason(error: &patterns::PatternStrError) -> &'static str {
    match error {
        patterns::PatternStrError::Empty => "empty",
        patterns::PatternStrError::UnknownToken { .. } => "unknown_token",
    }
}

fn resolve_reason(error: &patterns::ResolveError) -> &'static str {
    use patterns::ResolveError as E;
    match error {
        E::Empty => "empty",
        E::UnknownToken { .. } => "unknown_token",
        E::PathTraversal { .. } => "path_traversal",
        E::ReservedName { .. } => "reserved_name",
        E::PathTooLong { .. } => "path_too_long",
        E::UnicodeConfusable { .. } | E::EmptySegment { .. } => "unsafe_value",
    }
}

/// Structural checks on the template alone: non-empty, within the length cap,
/// registered tokens only, every literal segment renderable with all tokens at
/// their fallbacks (which refuses `.`/`..` and reserved names), and naming at
/// least one folder then: `/`, `//`, `-` or `_` never can, while `{filter}` can for a
/// frame that has a filter.
fn check_template(frame_type: NamingFrameType, template: &str) -> Result<(), LibraryError> {
    if template.trim().is_empty() {
        return Err(invalid(frame_type, "empty", "template is empty"));
    }
    let chars = template.chars().count();
    if chars > MAX_TEMPLATE_CHARS {
        return Err(invalid(
            frame_type,
            "too_long",
            format!("template length {chars} exceeds {MAX_TEMPLATE_CHARS} characters"),
        ));
    }
    validate_pattern_str(template)
        .map_err(|error| invalid(frame_type, pattern_reason(&error), error))?;
    let structural = resolve_pattern_str(template, &MetadataBundle::new())
        .map_err(|error| invalid(frame_type, resolve_reason(&error), error))?;
    // A folder made only of separators (`-`, `_`, spaces) names nothing.
    if structural
        .relative_path
        .split('/')
        .all(|segment| segment.chars().all(|c| is_separator(c) || c.is_whitespace()))
    {
        return Err(invalid(frame_type, "names_no_folder", "template names no folder"));
    }
    Ok(())
}

/// A template rendered for one frame: a name, or nothing because every token
/// in it had no value. Each caller decides what nothing means: the Settings
/// preview shows it, Frame Review shows the file name, and the Import and
/// Archive destinations refuse it with the token names.
pub(crate) enum Rendered {
    Named(NamingResolution),
    Empty { omitted: Vec<String> },
}

/// The one naming renderer: Settings preview, Frame Review token names and the
/// Import and Archive destinations all come through here (STO-IMP-FR-07).
///
/// A token with no value, as the shared resolver decides it (absent, empty or
/// emptied by sanitization), drops together with one adjacent separator inside
/// its own path component: the one before it, or else the one after it (owner
/// ruling 2026-12-10). Literal text stays. A component left empty, or holding
/// only spaces, by a dropped token drops. An unsafe value stays an error. No
/// fallback is written.
fn render_template(
    frame_type: NamingFrameType,
    template: &str,
    metadata: &NamingMetadata,
) -> Result<Rendered, LibraryError> {
    let bundle = bundle(metadata);
    let mut omitted: Vec<String> = Vec::new();
    let mut components: Vec<String> = Vec::new();
    for component in template.split('/') {
        let kept = leave_out_missing(component, &bundle, &mut omitted)
            .map_err(|error| invalid(frame_type, resolve_reason(&error), error))?;
        // Only a dropped token shortens a component. One it left as edge
        // spaces only names nothing; a literal blank component stays, for the
        // resolver to refuse.
        let dropped_token = kept.len() < component.len();
        if kept.is_empty() || (dropped_token && kept.trim().is_empty()) {
            continue;
        }
        components.push(kept);
    }
    if components.is_empty() {
        return Ok(Rendered::Empty { omitted });
    }
    let resolved = resolve_pattern_str(&components.join("/"), &bundle)
        .map_err(|error| invalid(frame_type, resolve_reason(&error), error))?;
    Ok(Rendered::Named(NamingResolution {
        template: template.to_owned(),
        relative_path: resolved.relative_path,
        // Every token left in has a value, so no fallback is ever used.
        fallbacks: Vec::new(),
        omitted,
    }))
}

const fn is_separator(c: char) -> bool {
    matches!(c, '-' | '_' | ' ')
}

/// Rewrite one path component without each token that has no value and one
/// adjacent separator: the one before it, or the one after it when none comes
/// before. Tokens that have a value are kept as `{token}` for the resolver.
/// Dropped token names are appended to `omitted` once each, in template order.
fn leave_out_missing(
    component: &str,
    bundle: &MetadataBundle,
    omitted: &mut Vec<String>,
) -> Result<String, patterns::ResolveError> {
    let mut kept = String::with_capacity(component.len());
    // Set after a token dropped with no separator before it.
    let mut drop_next_separator = false;
    let push_literal = |kept: &mut String, literal: &str, drop_next: &mut bool| {
        let mut literal = literal;
        if *drop_next && !literal.is_empty() {
            if literal.starts_with(is_separator) {
                literal = &literal[1..];
            }
            *drop_next = false;
        }
        kept.push_str(literal);
    };
    let mut rest = component;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}').map(|close| open + close) else {
            break;
        };
        push_literal(&mut kept, &rest[..open], &mut drop_next_separator);
        let token = &rest[open + 1..close];
        if resolve_token_value(token, bundle)?.is_some() {
            kept.push_str(&rest[open..=close]);
            drop_next_separator = false;
        } else {
            if !omitted.iter().any(|name| name == token) {
                omitted.push(token.to_owned());
            }
            if kept.ends_with(is_separator) {
                kept.pop();
            } else {
                drop_next_separator = true;
            }
        }
        rest = &rest[close + 1..];
    }
    push_literal(&mut kept, rest, &mut drop_next_separator);
    Ok(kept)
}

fn bundle(metadata: &NamingMetadata) -> MetadataBundle {
    [
        ("target", &metadata.target),
        ("filter", &metadata.filter),
        ("date", &metadata.date),
        ("frame_type", &metadata.frame_type),
        ("camera", &metadata.camera),
        ("exposure", &metadata.exposure),
        ("gain", &metadata.gain),
        ("binning", &metadata.binning),
        ("set_temp", &metadata.set_temp),
    ]
    .into_iter()
    .filter_map(|(field, value)| Some((field.to_owned(), value.clone()?)))
    .collect()
}

/// Typical metadata of the frame type for a preview without a sample: lights
/// carry a Target and filter, flats a filter only, darks and bias neither.
fn sample_metadata(frame_type: NamingFrameType) -> NamingMetadata {
    let some = |value: &str| Some(value.to_owned());
    let (kind, target, filter, exposure) = match frame_type {
        NamingFrameType::Light => ("light", some("M31"), some("Ha"), "300"),
        NamingFrameType::Flat | NamingFrameType::MasterFlat => ("flat", None, some("Ha"), "2"),
        NamingFrameType::Dark | NamingFrameType::MasterDark => ("dark", None, None, "300"),
        NamingFrameType::Bias | NamingFrameType::MasterBias => ("bias", None, None, "0.001"),
    };
    NamingMetadata {
        target,
        filter,
        date: some("2026-04-12"),
        frame_type: some(kind),
        camera: some("ASI2600MM"),
        exposure: some(exposure),
        gain: some("100"),
        binning: some("1x1"),
        set_temp: some("-10"),
    }
}

/// Validate `template` and give the saved value and the override to store.
fn prepare_save(
    frame_type: NamingFrameType,
    template: &str,
) -> Result<(NamingTemplate, Option<&str>), LibraryError> {
    let template = template.trim();
    check_template(frame_type, template)?;
    let default_template = default_template(frame_type);
    let stored = (template != default_template).then_some(template);
    let saved = NamingTemplate {
        frame_type,
        template: template.to_owned(),
        default_template: default_template.to_owned(),
        overridden: stored.is_some(),
    };
    Ok((saved, stored))
}

/// A frame type's effective template, as a settings edit names it.
fn template_value(saved: &NamingTemplate) -> Value {
    serde_json::json!({ "frameType": saved.frame_type, "template": saved.template })
}
