// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Targets list (spec 072 PLAN-TGT-FR-01..13) on the [`Library`]
//! facade: My targets (★ favourites, qualifying current session Targets, and
//! the subjects of open Projects, with their badges, D-W60/D-W125), Browse
//! catalogues, unified search over My targets, the bundled catalogues and
//! SIMBAD, the night's planning columns under the effective criteria (the
//! Project's override over the library default, or the caller's), Sessions and Captured per channel
//! over frames outside the Trash, built-in and saved presets, and
//! rig-dependent Fit, Filters and presets. Planning values and the altitude
//! samples come from [`planning::target_night`]; each Filters band is graded
//! by [`band_grade`], the rule Home's Tonight grades goals with.

use std::collections::{BTreeSet, HashMap};
use std::num::NonZeroUsize;

use persistence_library::ReadSnapshot;
use time::{Date, OffsetDateTime};
use uuid::Uuid;

use platevault_model::passband::band_passband;
use platevault_model::registry::moon_penalty::MoonPenaltySeries;
use platevault_model::MoonPenaltySettings;

use crate::goal_grades::{band_grade, usable_for, MoonKey};
use crate::library::{blocking, Library};
use crate::planning::{self, NightContext, TargetNight};
use crate::rig::rig_in;
use crate::targets::TargetQuery;
use crate::{
    Band, BandSeparation, BandState, BestWindow, BuiltinPreset, BuiltinPresetInfo, Catalogue,
    DarknessWindow, ImgTimeZeroReason, LibraryError, MoonAvoidance, MoonAvoidanceCurve,
    MoonCriterion, MyTargetMarks, NightMoon, ObservingSite, ObservingWindow, PlanCriteria,
    PlanningUnknownReason, PresetFilters, PresetRef, Recommendation, Revision, RigFit,
    RigSelection, SavedPreset, SimbadSearch, TargetActivity, TargetDetail, TargetRecord, TargetRow,
    TargetsBasis, TargetsPage, TargetsPresets, TargetsQuery, TargetsRig, TargetsSearchAction,
    TargetsSearchResult, TargetsSearchResults, TargetsSearchSource, TargetsShow,
    WindowUnavailableReason,
};

mod field_fit;
pub use field_fit::fit;
mod sort;
use sort::sort_rows;
#[cfg(test)]
use sort::{best_coverage, natural};

/// The search source naming the provider that answered an online lookup.
fn online_source(candidate: &crate::TargetCandidate) -> TargetsSearchSource {
    match &candidate.provenance {
        crate::Provenance::Provider { name, .. } if name == crate::targets::SESAME_PROVIDER => {
            TargetsSearchSource::Sesame
        }
        _ => TargetsSearchSource::Simbad,
    }
}

/// Local search results listed before the SIMBAD result.
const SEARCH_LIMIT: usize = 50;
/// Saved Targets read per catalog page.
const TARGET_PAGE: u32 = 1000;

impl Library {
    /// One saved Target's row under a list's planning context: its site,
    /// night and rig selection (PLAN-TGT-FR-14), so a Target page shows what
    /// its list row shows. The context's other fields, its filters and page
    /// do not apply; `TargetsQuery::default()` is the list's default context.
    ///
    /// # Errors
    /// `NotFound` for an unsaved Target or an unknown site, rig or Project;
    /// `PersistenceFailure` when a required catalog read fails.
    pub async fn targets_get(
        &self,
        target_id: Uuid,
        context: &TargetsQuery,
    ) -> Result<TargetDetail, LibraryError> {
        let record = self.with_facts(
            self.catalog().target(target_id).await.map_err(|e| e.concerning(target_id))?,
        );
        let rigs = self.targets_rigs(context.rigs).await.map_err(|error| match context.rigs {
            RigSelection::Rig { equipment_id } => error.concerning(equipment_id),
            RigSelection::Project { project_id } => error.concerning(project_id),
            RigSelection::None => error,
        })?;
        let (rigs, strip, filter_curved) = rigs;
        let moon = self.targets_moon(context.project_id, &filter_curved).await?;
        let criteria = self
            .catalog()
            .effective_plan_criteria(context.project_id, context.criteria.as_ref())
            .await?;
        let planning = self
            .targets_planning(context.site_id, criteria.values.with_moon(MoonCriterion::None))
            .await
            .map_err(|error| match context.site_id {
                Some(site_id) => error.concerning(site_id),
                None => error,
            })?;
        let planning_unavailable = planning.as_ref().err().copied();
        let marks = self.catalog().my_target_marks().await?;
        let activity = self.catalog().target_activity().await?;
        let curves = curves_of(&criteria.values.moon, &strip);
        let night = context.night;
        let (sky, (record, planned), moon_limits) = blocking(move || {
            let (site, flat) = match planning {
                Ok(planning) => planning,
                Err(reason) => return Ok((None, (record, Err(reason)), Vec::new())),
            };
            let (context, sky) = night_plan(&site, night, flat)?;
            let planned = graded_night(&context, &record, &site, &curves, &moon)?;
            let limits = planning::night_moon_limits(&context, &curves);
            Ok((Some(sky), (record, planned), limits))
        })
        .await?;
        let row = listed(record, planned, &marks, &activity, &rigs, true).row;
        let (basis, moon, darkness) = split_sky(sky);
        Ok(TargetDetail { row, criteria, basis, moon, darkness, planning_unavailable, moon_limits })
    }

    /// One Targets list page: the rows of the Show mode, catalogues and preset
    /// with the night's planning values at the planning site (the query's,
    /// else the default site) under Home's stored criteria, sorted with
    /// unknown values last, and the Moon and darkness window once for the
    /// toolbar. Without a site the rows still list, their
    /// planning values unknown with the reason. With rigs
    /// selected each row carries one Fit per rig and the Filters strip is the
    /// union of their bands. Read-only.
    ///
    /// # Errors
    /// `InvalidInput` for an invalid query or a preset the selected rigs do
    /// not offer; `NotFound` for an unknown site, rig or Project;
    /// `PersistenceFailure` when Home's recorded criteria cannot be read.
    pub async fn target_rows(&self, query: &TargetsQuery) -> Result<TargetsPage, LibraryError> {
        query.validate()?;
        let (rigs, strip, filter_curved) = self.targets_rigs(query.rigs).await?;
        let moon = self.targets_moon(query.project_id, &filter_curved).await?;
        query.preset.map_or(Ok(()), |preset| offer(preset, &rigs, &strip))?;
        let criteria = self
            .catalog()
            .effective_plan_criteria(query.project_id, query.criteria.as_ref())
            .await?;
        let planning = self
            .targets_planning(query.site_id, criteria.values.with_moon(MoonCriterion::None))
            .await?;
        let planning_unavailable = planning.as_ref().err().copied();
        if query.show == TargetsShow::Browse
            && query.catalogues.is_empty()
            && query.preset.is_none()
        {
            return Ok(TargetsPage {
                basis: None,
                moon: None,
                darkness: None,
                planning_unavailable,
                needs_catalogue_or_preset: true,
                total: 0,
                rows: Vec::new(),
                criteria,
                rigs,
                bands: strip,
                band_separations: Vec::new(),
                moon_limits: Vec::new(),
            });
        }
        let marks = self.catalog().my_target_marks().await?;
        let saved = self.saved_records().await?;
        let mut records = self.shown_records(query, &marks, &saved);
        // The filter bar narrows the records before they are planned and paged.
        records.retain(|record| bar_keeps(query, &record.candidate));
        let activity = self.catalog().target_activity().await?;
        let curves = curves_of(&criteria.values.moon, &strip);
        let night = query.night;
        let planned_curves = curves.clone();
        let planned_moon = moon.clone();
        let (sky, computed, moon_limits) = blocking(move || {
            let (site, flat) = match planning {
                Ok(planning) => planning,
                Err(reason) => {
                    let rows: Vec<Computed> =
                        records.into_iter().map(|r| (r, Err(reason))).collect();
                    return Ok((None, rows, Vec::new()));
                }
            };
            let (context, sky) = night_plan(&site, night, flat)?;
            let nights = nights_of(&context, &records, &site, &planned_curves, &planned_moon)?;
            let rows: Vec<Computed> = records.into_iter().zip(nights).collect();
            let limits = planning::night_moon_limits(&context, &planned_curves);
            Ok((Some(sky), rows, limits))
        })
        .await?;
        let mut rows: Vec<Listed> = computed
            .into_iter()
            .map(|(record, night)| {
                let saved = saved.contains_key(&record.candidate.id);
                listed(record, night, &marks, &activity, &rigs, saved)
            })
            .collect();
        rows.retain(|row| keeps_row(query, row));
        sort_rows(&mut rows, query.effective_sort());
        if query.sort.is_none() && !query.suitable_bands.is_empty() {
            // PLAN-TGT-FR-15: the longest clear time among the chosen bands,
            // descending; the stable sort keeps the order above for ties.
            let clear_minutes = |listed: &Listed| {
                listed
                    .row
                    .bands
                    .iter()
                    .filter(|state| query.suitable_bands.contains(&state.band))
                    .map(|state| state.clear_minutes)
                    .max()
                    .unwrap_or_default()
            };
            rows.sort_by_key(|listed| std::cmp::Reverse(clear_minutes(listed)));
        }
        let total = u32::try_from(rows.len()).unwrap_or(u32::MAX);
        let offset = usize::try_from(query.offset).unwrap_or(usize::MAX);
        let limit =
            query.limit.map_or(usize::MAX, |limit| usize::try_from(limit).unwrap_or(usize::MAX));
        let (basis, moon_of_night, darkness) = split_sky(sky);
        let band_separations = band_separations(moon_of_night.as_ref(), &curves, &moon);
        Ok(TargetsPage {
            basis,
            moon: moon_of_night,
            darkness,
            planning_unavailable,
            needs_catalogue_or_preset: false,
            total,
            rows: rows.into_iter().skip(offset).take(limit).map(|listed| listed.row).collect(),
            criteria,
            rigs,
            bands: strip,
            band_separations,
            moon_limits,
        })
    }

    /// The rigs a selection names, each with its bands and field of view,
    /// and the Filters strip, from one snapshot ([`targets_rigs_in`]).
    async fn targets_rigs(
        &self,
        selection: RigSelection,
    ) -> Result<(Vec<TargetsRig>, Vec<Band>, BTreeSet<Band>), LibraryError> {
        let mut snapshot = self.catalog().read_snapshot().await?;
        let rigs = targets_rigs_in(&mut snapshot, selection).await?;
        snapshot.release().await?;
        Ok(rigs)
    }

    /// The Moon settings a window computation plans under for `selection`'s
    /// rigs: [`Self::targets_moon`] with the filter-level curve overrides of
    /// those rigs added.
    pub(crate) async fn plan_moon(
        &self,
        project: Option<Uuid>,
        selection: RigSelection,
    ) -> Result<MoonPenaltySettings, LibraryError> {
        let (_, _, filter_curved) = self.targets_rigs(selection).await?;
        self.targets_moon(project, &filter_curved).await
    }

    /// The Moon settings a read plans under: the Project's when the context
    /// names one, else the library's, with the bands whose every selected
    /// filter has its own curve override on added to the band overrides
    /// (spec 047 FR-030).
    async fn targets_moon(
        &self,
        project: Option<Uuid>,
        filter_curved: &BTreeSet<Band>,
    ) -> Result<MoonPenaltySettings, LibraryError> {
        let mut moon = match project {
            Some(id) => self.catalog().project_moon_settings(id).await?.effective.values,
            None => self.catalog().library_moon_settings().await?.settings,
        };
        moon.curve_override.extend(filter_curved.iter().copied());
        Ok(moon)
    }

    /// Search My targets, the bundled catalogues and SIMBAD. Case and
    /// whitespace are ignored, every result names its source and searching
    /// writes nothing. When SIMBAD cannot be reached, or no provider is
    /// configured, the results say SIMBAD was not searched.
    ///
    /// # Errors
    /// `InvalidInput` for text without searchable characters.
    pub async fn targets_search(&self, text: &str) -> Result<TargetsSearchResults, LibraryError> {
        let local =
            TargetQuery { text: Some(text.trim().to_owned()), cone: None, limit: SEARCH_LIMIT };
        let hits = self.search_targets(&local).await?;
        let marks = self.catalog().my_target_marks().await?;
        let saved = self.saved_targets().await?;
        let mut results: Vec<TargetsSearchResult> = hits
            .into_iter()
            .map(|hit| {
                let id = hit.candidate.id;
                let source = if marks.contains(id) {
                    TargetsSearchSource::MyTargets
                } else if !hit.candidate.catalogues.is_empty()
                    || matches!(hit.candidate.provenance, crate::Provenance::Seed { .. })
                {
                    TargetsSearchSource::Catalogue
                } else if saved.iter().any(|candidate| candidate.id == id) {
                    TargetsSearchSource::Library
                } else {
                    TargetsSearchSource::Catalogue
                };
                TargetsSearchResult {
                    target: hit.candidate,
                    source,
                    favourite: marks.favourites.contains(&id),
                    in_my_targets: marks.contains(id),
                    matched_alias: hit.matched_alias,
                }
            })
            .collect();
        // One settings read decides both "off" and the provider asked, so
        // the reply's `Off` is authoritative for this name.
        let (settings, _) = self.effective_lookup_settings().await?;
        let simbad = if settings.online {
            match self.resolve_target_with(&settings, text).await {
                Ok(candidate) => {
                    if !results.iter().any(|result| result.target.id == candidate.id) {
                        results.push(TargetsSearchResult {
                            favourite: marks.favourites.contains(&candidate.id),
                            in_my_targets: marks.contains(candidate.id),
                            source: online_source(&candidate),
                            matched_alias: None,
                            target: candidate,
                        });
                    }
                    SimbadSearch::Searched
                }
                Err(LibraryError::NotFound(_) | LibraryError::InvalidInput(_)) => {
                    SimbadSearch::Searched
                }
                Err(error) => SimbadSearch::NotSearched { reason: error.to_string() },
            }
        } else {
            SimbadSearch::Off
        };
        Ok(TargetsSearchResults { results, simbad })
    }

    /// Act on a result against current library state, not the search snapshot.
    /// A result that has entered My targets opens the live record unchanged;
    /// otherwise its stable id is re-resolved from the trusted saved library,
    /// bundled seed or provider before the atomic add-and-favourite write.
    ///
    /// # Errors
    /// `NotFound` when neither the current library nor a canonical seed/provider
    /// source can resolve the candidate; provider and persistence errors pass
    /// through unchanged.
    pub async fn targets_search_result_action(
        &self,
        result: &TargetsSearchResult,
    ) -> Result<TargetsSearchAction, LibraryError> {
        let saved = match self.catalog().target(result.target.id).await {
            Ok(record) => Some(record),
            Err(LibraryError::NotFound(_)) => None,
            Err(error) => return Err(error),
        };
        let (candidate, may_restore) = match saved {
            Some(record) => (record.candidate, false),
            None => match self.seed_target(result.target.id) {
                Some(seed) => (seed, true),
                None if matches!(
                    result.source,
                    TargetsSearchSource::Simbad | TargetsSearchSource::Sesame
                ) || matches!(
                    result.target.provenance,
                    crate::Provenance::Provider { .. }
                ) =>
                {
                    let candidate = self.resolve_target(&result.target.designation).await?;
                    if candidate.id != result.target.id {
                        return Err(LibraryError::NotFound(format!(
                            "target {} no longer resolves",
                            result.target.id
                        )));
                    }
                    (candidate, true)
                }
                None => return Err(LibraryError::NotFound(format!("target {}", result.target.id))),
            },
        };
        Ok(match self.catalog().act_on_target_search_result(&candidate, may_restore).await? {
            TargetsSearchAction::Open { target } => {
                TargetsSearchAction::Open { target: self.with_facts(target) }
            }
            TargetsSearchAction::Added { target } => {
                TargetsSearchAction::Added { target: self.with_facts(target) }
            }
        })
    }

    /// Add or remove a saved Target's ★; a subject of an open Project stays in
    /// My targets either way. Returns whether this write changed the ★.
    ///
    /// # Errors
    /// `NotFound` for an unsaved Target.
    pub async fn set_favourite(
        &self,
        target_id: Uuid,
        favourite: bool,
    ) -> Result<bool, LibraryError> {
        self.catalog().set_favourite(target_id, favourite).await
    }

    /// The built-in presets offered for the selected rigs, by id, then the
    /// saved presets. Mosaic candidates and Fits nicely
    /// need a rig; the narrowband presets are hidden when the selected rigs
    /// pass no Ha, SII or OIII (PLAN-TGT-FR-12/13).
    ///
    /// # Errors
    /// `NotFound` for an unknown rig or Project; `PersistenceFailure` when the
    /// catalog cannot be read.
    pub async fn targets_presets(
        &self,
        rigs: RigSelection,
    ) -> Result<TargetsPresets, LibraryError> {
        let (rigs, strip, _) = self.targets_rigs(rigs).await?;
        let builtin = BuiltinPreset::ALL
            .into_iter()
            .filter(|preset| preset.offered(!rigs.is_empty(), &strip))
            .map(|preset| BuiltinPresetInfo { preset })
            .collect();
        Ok(TargetsPresets { builtin, saved: self.catalog().saved_presets().await? })
    }

    /// Save the current filters as a named preset.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::create_preset`].
    pub async fn save_targets_preset(
        &self,
        name: &str,
        filters: &PresetFilters,
    ) -> Result<SavedPreset, LibraryError> {
        self.catalog().create_preset(name, filters).await
    }

    /// Rename a saved preset; a built-in preset cannot be renamed.
    ///
    /// # Errors
    /// `InvalidInput` for a built-in preset or an invalid name; otherwise see
    /// [`persistence_library::Catalog::rename_preset`].
    pub async fn rename_targets_preset(
        &self,
        preset: PresetRef,
        name: &str,
        expected: Revision,
    ) -> Result<SavedPreset, LibraryError> {
        let id = saved_preset(preset, "renamed")?;
        self.catalog().rename_preset(id, name, expected).await
    }

    /// Delete a saved preset; a built-in preset cannot be deleted.
    ///
    /// # Errors
    /// `InvalidInput` for a built-in preset; otherwise see
    /// [`persistence_library::Catalog::delete_preset`].
    pub async fn delete_targets_preset(
        &self,
        preset: PresetRef,
        expected: Revision,
    ) -> Result<(), LibraryError> {
        let id = saved_preset(preset, "deleted")?;
        self.catalog().delete_preset(id, expected).await
    }

    /// The named site, else the default site, else none.
    async fn planning_site(&self, id: Option<Uuid>) -> Result<Option<ObservingSite>, LibraryError> {
        if let Some(id) = id {
            return self.catalog().site(id).await.map(Some);
        }
        self.catalog().default_site().await
    }

    /// Every saved Target record by id.
    async fn saved_records(&self) -> Result<HashMap<Uuid, TargetRecord>, LibraryError> {
        let mut records = HashMap::new();
        let mut offset = 0_u32;
        loop {
            let page = self.catalog().list_targets(offset, TARGET_PAGE).await?;
            let count = u32::try_from(page.len()).unwrap_or(u32::MAX);
            records.extend(page.into_iter().map(|record| (record.candidate.id, record)));
            if count < TARGET_PAGE {
                return Ok(records);
            }
            offset = offset.saturating_add(count);
        }
    }

    /// The record with its bundled catalogue facts restored.
    fn with_facts(&self, mut record: TargetRecord) -> TargetRecord {
        self.target_index().attach_catalogue_facts(&mut record.candidate);
        record
    }

    /// The planning site (the query's, else the default site) with the
    /// criteria to plan under, or `NoSite` when there is none.
    async fn targets_planning(
        &self,
        site_id: Option<Uuid>,
        criteria: PlanCriteria,
    ) -> Result<Result<(ObservingSite, PlanCriteria), PlanningUnknownReason>, LibraryError> {
        Ok(self
            .planning_site(site_id)
            .await?
            .map(|site| (site, criteria))
            .ok_or(PlanningUnknownReason::NoSite))
    }

    /// The Show mode's records: My targets' saved records, else the chosen
    /// catalogues' candidates (every catalogue when none is chosen), a saved
    /// record in place of its candidate.
    fn shown_records(
        &self,
        query: &TargetsQuery,
        marks: &MyTargetMarks,
        saved: &HashMap<Uuid, TargetRecord>,
    ) -> Vec<TargetRecord> {
        match query.show {
            TargetsShow::MyTargets => marks
                .ids()
                .into_iter()
                .filter_map(|id| saved.get(&id).cloned())
                .map(|record| self.with_facts(record))
                .collect(),
            TargetsShow::Browse => {
                let catalogues = if query.catalogues.is_empty() {
                    &Catalogue::ALL[..]
                } else {
                    &query.catalogues
                };
                self.target_index()
                    .browse(catalogues)
                    .into_iter()
                    .map(|candidate| match saved.get(&candidate.id) {
                        Some(record) => self.with_facts(record.clone()),
                        None => TargetRecord { candidate, decision_revision: 0 },
                    })
                    .collect()
            }
        }
    }
}

/// Whether the filter bar's search and, in My targets, its catalogues keep a
/// record.
fn bar_keeps(query: &TargetsQuery, candidate: &crate::TargetCandidate) -> bool {
    let needle = query.text.as_deref().map_or_default(fold);
    let named = needle.is_empty() || names_match(candidate, &needle);
    let catalogued = query.show != TargetsShow::MyTargets
        || query.catalogues.is_empty()
        || candidate.catalogues.iter().any(|c| query.catalogues.contains(&c.catalogue));
    named && catalogued
}

/// Whether the row filters keep a planned row: Favourite, the Project, the
/// Suitable filters, the preset and the filter bar's minimum time.
fn keeps_row(query: &TargetsQuery, row: &Listed) -> bool {
    query.favourite.is_none_or(|favourite| row.row.favourite == favourite)
        && query.project_id.is_none_or(|project_id| {
            row.row.projects.iter().any(|badge| badge.project_id == project_id)
        })
        && (query.suitable_bands.is_empty()
            || suits(&row.row, |band| query.suitable_bands.contains(&band)))
        && query.preset.is_none_or(|preset| admits(preset, row))
        // The edited minimum time; a row whose planning values are unknown stays.
        && query.criteria.as_ref().is_none_or(|criteria| {
            row.row.img_time_minutes.is_none_or(|minutes| minutes >= criteria.min_duration_minutes)
        })
}

/// Text folded for the filter bar's search: lower case, letters and digits
/// only, so "m31" finds "M 31".
fn fold(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Whether a folded needle is in the candidate's designation, common name,
/// an alias or a catalogue designation.
fn names_match(candidate: &crate::TargetCandidate, needle: &str) -> bool {
    std::iter::once(candidate.designation.as_str())
        .chain(candidate.common_name.as_deref())
        .chain(candidate.aliases.iter().map(|alias| alias.text.as_str()))
        .chain(candidate.catalogues.iter().map(|c| c.designation.as_str()))
        .any(|name| fold(name).contains(needle))
}

fn saved_preset(preset: PresetRef, verb: &str) -> Result<Uuid, LibraryError> {
    match preset {
        PresetRef::Saved { id } => Ok(id),
        PresetRef::Builtin { preset } => Err(LibraryError::InvalidInput(format!(
            "the built-in preset {:?} cannot be {verb}",
            preset.name()
        ))),
    }
}

/// Every record's night over the shared context, spread over the available
/// cores in record order.
fn nights_of(
    context: &NightContext,
    records: &[TargetRecord],
    site: &ObservingSite,
    curves: &[(Band, MoonAvoidanceCurve)],
    moon: &MoonPenaltySettings,
) -> Result<Vec<Planned>, LibraryError> {
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let workers = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
    let chunk = records.len().div_ceil(workers);
    std::thread::scope(|scope| {
        let parts: Vec<_> = records
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .map(|record| graded_night(context, record, site, curves, moon))
                        .collect::<Result<Vec<_>, _>>()
                })
            })
            .collect();
        let mut nights = Vec::with_capacity(records.len());
        for part in parts {
            let part = part.join().map_err(|_| {
                LibraryError::SourceUnavailable("targets list worker panicked".into())
            })?;
            nights.extend(part?);
        }
        Ok(nights)
    })
}

/// The basis, the Moon and the darkness window a page carries once.
/// The separation each strip band's curve asks at the night's Moon age; empty
/// while the night is unplanned.
fn band_separations(
    night_moon: Option<&NightMoon>,
    curves: &[(Band, MoonAvoidanceCurve)],
    moon: &MoonPenaltySettings,
) -> Vec<BandSeparation> {
    night_moon.map_or_else(Vec::new, |night_moon| {
        curves
            .iter()
            .map(|(band, curve)| {
                if moon.curve_override.contains(band) {
                    BandSeparation {
                        band: *band,
                        required_separation_deg: Some(
                            curve.min_separation_deg(night_moon.age_days),
                        ),
                        usable_limit: None,
                    }
                } else {
                    // Physics: the Moon's cost depends on the Target, so the
                    // page carries the multiplier a sample may reach, not a
                    // separation.
                    BandSeparation {
                        band: *band,
                        required_separation_deg: None,
                        usable_limit: Some(moon.usable_limit),
                    }
                }
            })
            .collect()
    })
}

type Sky = (TargetsBasis, NightMoon, Option<DarknessWindow>);

/// A page's basis, Moon and darkness window, each absent without a planned night.
fn split_sky(
    sky: Option<Sky>,
) -> (Option<TargetsBasis>, Option<NightMoon>, Option<DarknessWindow>) {
    match sky {
        Some((basis, moon, darkness)) => (Some(basis), Some(moon), darkness),
        None => (None, None, None),
    }
}

/// The planning night (the request's, else tonight at the site), its
/// context under the criteria, and its sky.
fn night_plan(
    site: &ObservingSite,
    night: Option<Date>,
    criteria: PlanCriteria,
) -> Result<(NightContext, Sky), LibraryError> {
    let night = match night {
        Some(night) => night,
        None => planning::night_of(OffsetDateTime::now_utc(), site)?,
    };
    let context = NightContext::new(site, night, &criteria)?;
    let sky = planning::night_sky(site, night, criteria.darkness)?;
    let bounds = context.bounds();
    let basis = TargetsBasis {
        site: site.basis(),
        time_zone: site.time_zone.clone(),
        night,
        night_start_utc: bounds.start,
        night_end_utc: bounds.end,
        method: planning::METHOD.into(),
    };
    Ok((context, (basis, sky.moon, sky.darkness)))
}

/// A Target's night with each strip band graded, or why it has none.
type Planned = Result<GradedNight, PlanningUnknownReason>;

/// A Target's night and its strip bands, graded under their curves.
struct GradedNight {
    night: TargetNight,
    bands: Vec<BandState>,
    /// Each band's window minutes under its curve while the Moon is up, then
    /// down, in `bands` order.
    moon: Vec<(u32, u32)>,
    /// The stored-rule windows' minutes while the Moon is below the horizon:
    /// with no strip band they supply Img time, so Galaxies dark sky reads them.
    rule_moon_down: u32,
    /// The clear span of the band that gives Img time (the first
    /// such band on a tie); none when no band has clear minutes.
    best_window: Option<BestWindow>,
    /// The night's Moon penalty for the band that gives Img time.
    moon_penalty: Option<MoonPenaltySeries>,
}

fn graded_night(
    context: &NightContext,
    record: &TargetRecord,
    site: &ObservingSite,
    curves: &[(Band, MoonAvoidanceCurve)],
    moon: &MoonPenaltySettings,
) -> Result<Planned, LibraryError> {
    let night = match planning::target_night(context, record, site)? {
        Ok(night) => night,
        Err(WindowUnavailableReason::TargetCoordinatesUnknown) => {
            return Ok(Err(PlanningUnknownReason::TargetCoordinatesUnknown));
        }
        Err(WindowUnavailableReason::UnsupportedCoordinateFrame) => {
            return Ok(Err(PlanningUnknownReason::UnsupportedCoordinateFrame));
        }
    };
    let graded = graded_bands(context, record, site, curves, moon)?;
    let bands: Vec<BandState> = graded.iter().map(|(state, ..)| *state).collect();
    let splits: Vec<(u32, u32)> = graded.iter().map(|(_, split, _)| *split).collect();
    let best_window = best_window_of(&graded);
    let (_, rule_moon_down) = planning::moon_split_minutes(context, &night.plan.windows);
    let mut night = night;
    // PLAN-FR-02: Img time takes the strip's curves, not the stored Moon
    // criterion, so it is the best band's clear time and agrees with the strip.
    if let Some(best) = bands.iter().map(|state| state.clear_minutes).max() {
        night.img_time_minutes = best;
        night.img_time_zero_reason =
            (best == 0).then_some(night.img_time_zero_reason.unwrap_or(ImgTimeZeroReason::Moon));
    }
    let moon_penalty = planning::moon_penalty_wire_series(
        context,
        record,
        site,
        &[band_passband(penalty_band(&bands))],
        &moon.thresholds(),
    )?
    .ok();
    Ok(Ok(GradedNight { night, bands, moon: splits, rule_moon_down, best_window, moon_penalty }))
}

/// The band whose passband the row's Moon penalty strip is drawn for: the one
/// that gives Img time (the most clear minutes, the first on a tie), else the
/// strip's first band, else L, which every rig-less Target reads.
fn penalty_band(bands: &[BandState]) -> Band {
    let mut top: Option<&BandState> = None;
    for state in bands {
        if top.is_none_or(|t| state.clear_minutes > t.clear_minutes) {
            top = Some(state);
        }
    }
    top.map_or(Band::L, |state| state.band)
}

/// A record and its graded night, or why it has none.
type Computed = (TargetRecord, Planned);

/// A row with the values its preset filters read that no column shows.
struct Listed {
    row: TargetRow,
    /// Each of `row.bands`' window minutes under its curve while the Moon is
    /// up, then down.
    moon: Vec<(u32, u32)>,
    /// As [`GradedNight::rule_moon_down`]; zero without a night.
    rule_moon_down: u32,
}

fn listed(
    record: TargetRecord,
    night: Planned,
    marks: &MyTargetMarks,
    activity: &std::collections::BTreeMap<Uuid, TargetActivity>,
    rigs: &[TargetsRig],
    saved: bool,
) -> Listed {
    let id = record.candidate.id;
    let TargetActivity { sessions, captured } = activity.get(&id).cloned().unwrap_or_default();
    let mut row = TargetRow {
        saved,
        favourite: marks.favourites.contains(&id),
        in_my_targets: marks.contains(id),
        projects: marks.badges.get(&id).cloned().unwrap_or_default(),
        max_altitude_deg: None,
        lunar_separation_deg: None,
        img_time_minutes: None,
        img_time_zero_reason: None,
        best_window: None,
        visible: None,
        bands: Vec::new(),
        altitude_samples_deg: Vec::new(),
        moon_penalty: None,
        recommendation: None,
        next_opposition: None,
        unknown_reason: None,
        sessions,
        captured,
        fit: rigs
            .iter()
            .map(|rig| RigFit {
                equipment_id: rig.equipment_id,
                rig_name: rig.name.clone(),
                fit: fit(record.candidate.angular_size, rig.field_of_view),
            })
            .collect(),
        target: record.candidate,
    };
    let mut band_moon = Vec::new();
    let mut rule_down = 0;
    match night {
        Err(reason) => row.unknown_reason = Some(reason),
        Ok(GradedNight { night, bands, moon, rule_moon_down, best_window, moon_penalty }) => {
            row.recommendation = Some(recommendation(&bands));
            row.bands = bands;
            row.altitude_samples_deg = night.altitude_samples_deg;
            row.moon_penalty = moon_penalty;
            row.max_altitude_deg = night.peak_dark_altitude_deg;
            row.lunar_separation_deg = Some(night.lunar_separation_deg);
            row.img_time_minutes = Some(night.img_time_minutes);
            row.img_time_zero_reason = night.img_time_zero_reason;
            row.best_window = best_window;
            row.visible = Some(night.plan.visible);
            row.next_opposition = Some(night.next_opposition);
            band_moon = moon;
            rule_down = rule_moon_down;
        }
    }
    Listed { row, moon: band_moon, rule_moon_down: rule_down }
}

// ---------------------------------------------------------------------------
// Fit and bands
// ---------------------------------------------------------------------------

/// Every band of the Filters strip in display order.
const BANDS: [Band; 7] = [Band::L, Band::R, Band::G, Band::B, Band::Ha, Band::Sii, Band::Oiii];

/// Refuse a preset the selected rigs do not offer (PLAN-TGT-FR-12/13).
fn offer(preset: BuiltinPreset, rigs: &[TargetsRig], strip: &[Band]) -> Result<(), LibraryError> {
    if preset.offered(!rigs.is_empty(), strip) {
        return Ok(());
    }
    let needs = if preset.needs_rig() {
        "a selected rig"
    } else {
        "a selected rig with an Ha, SII or OIII filter"
    };
    Err(LibraryError::InvalidInput(format!("the preset {:?} needs {needs}", preset.name())))
}

/// Each strip band graded for the context's night under its Moon-avoidance
/// curve (PLAN-FR-02, PLAN-TGT-FR-06), by the rule Home's Tonight grades
/// goals with ([`band_grade`]): the Plan area windows under the curve's Moon
/// criterion at the night's Moon age against the Moon-free windows, the
/// band's clear minutes their total. Bands whose curves set the same Moon
/// criterion share one computation, and a Target without a Moon-free window
/// has none under any curve. Each band comes with its windows' minutes while
/// the Moon is up, then down. `record` has a usable position. Blocking.
fn graded_bands(
    context: &NightContext,
    record: &TargetRecord,
    site: &ObservingSite,
    curves: &[(Band, MoonAvoidanceCurve)],
    moon: &MoonPenaltySettings,
) -> Result<Vec<GradedBand>, LibraryError> {
    // A position target_night accepted always yields windows.
    let windows = |moon| -> Result<Vec<ObservingWindow>, LibraryError> {
        Ok(planning::night_windows(&context.with_moon(moon), record, site)?.unwrap_or_default())
    };
    let longest = |windows: &[ObservingWindow]| windows.iter().map(|w| w.duration_minutes).max();
    let free_windows = windows(MoonCriterion::None)?;
    let free = longest(&free_windows);
    let age = context.moon_age_days();
    let mut computed: Vec<(MoonKey, Option<u32>, u32, (u32, u32), Option<BestWindow>)> = Vec::new();
    let mut bands = Vec::with_capacity(curves.len());
    for (band, curve) in curves {
        if !moon.curve_override.contains(band) {
            // Physics, as Home's Tonight grades the same goal: the longest
            // stretch of usable samples of the Moon-free windows.
            let usable = usable_for(record, *band, site, context, moon, &free_windows)?;
            let found: Vec<ObservingWindow> =
                usable.iter().map(|held| held.window.clone()).collect();
            let minutes = usable.as_ref().map(|held| held.window.duration_minutes);
            let state = BandState {
                band: *band,
                grade: band_grade(minutes, free),
                clear_minutes: minutes.unwrap_or(0),
            };
            bands.push((state, planning::moon_split_minutes(context, &found), clear_span(&found)));
            continue;
        }
        let moon = planning::curve_criterion(*curve, age);
        let key = MoonKey::of(moon);
        let (under_moon, clear_minutes, split, window) =
            match computed.iter().find(|(known, ..)| *known == key) {
                Some((_, longest_under_moon, clear, split, window)) => {
                    (*longest_under_moon, *clear, *split, window.clone())
                }
                None if free.is_none() => (None, 0, (0, 0), None),
                None => {
                    let found = windows(moon)?;
                    let clear = found.iter().map(|w| w.duration_minutes).sum();
                    let split = planning::moon_split_minutes(context, &found);
                    let window = clear_span(&found);
                    computed.push((key, longest(&found), clear, split, window.clone()));
                    (longest(&found), clear, split, window)
                }
            };
        let state = BandState { band: *band, grade: band_grade(under_moon, free), clear_minutes };
        bands.push((state, split, window));
    }
    Ok(bands)
}

/// A strip band's state, its Moon-up and Moon-down minutes and its clear span.
type GradedBand = (BandState, (u32, u32), Option<BestWindow>);

/// From the earliest start to the latest end of the windows: the span that
/// holds every clear minute of the band. Equals Img time's window when there
/// is one window; with several it also covers the gaps between them.
fn clear_span(windows: &[ObservingWindow]) -> Option<BestWindow> {
    let spans: Vec<_> = windows.iter().map(|w| (w.start_utc, w.end_utc)).collect();
    span_of(&spans)
}

fn span_of(spans: &[(OffsetDateTime, OffsetDateTime)]) -> Option<BestWindow> {
    let start_utc = spans.iter().map(|(start, _)| *start).min()?;
    let end_utc = spans.iter().map(|(_, end)| *end).max()?;
    Some(BestWindow { start_utc, end_utc })
}

/// The window of the band with the most clear minutes: the one Img time takes.
fn best_window_of(bands: &[GradedBand]) -> Option<BestWindow> {
    let mut top: Option<&GradedBand> = None;
    for band in bands {
        if band.0.clear_minutes > 0 && top.is_none_or(|t| band.0.clear_minutes > t.0.clear_minutes)
        {
            top = Some(band);
        }
    }
    top.and_then(|(_, _, window)| window.clone())
}

const fn broadband(band: Band) -> bool {
    matches!(band, Band::L | Band::R | Band::G | Band::B)
}

fn recommendation(bands: &[BandState]) -> Recommendation {
    if bands.iter().any(|state| state.suits() && broadband(state.band)) {
        Recommendation::BroadbandOk
    } else if bands.iter().any(BandState::suits) {
        Recommendation::NarrowbandOnly
    } else {
        Recommendation::AvoidTonight
    }
}

fn suits(row: &TargetRow, admit: impl Fn(Band) -> bool) -> bool {
    row.bands.iter().any(|state| state.suits() && admit(state.band))
}

// ---------------------------------------------------------------------------
// Presets and sort
// ---------------------------------------------------------------------------

/// Whether a row meets a built-in preset's definition; unknown values meet
/// none. With several rigs a Fit preset matches on any of them.
fn admits(preset: BuiltinPreset, listed: &Listed) -> bool {
    let row = &listed.row;
    let img = row.img_time_minutes.unwrap_or(0);
    let kind = row.target.object_type.as_str();
    match preset {
        BuiltinPreset::BestTonightBroadband => img > 0 && suits(row, broadband),
        // Each band's Moon-up or Moon-down minutes are under its own curve,
        // the windows its clear minutes and the row's Img time come from.
        BuiltinPreset::NarrowbandMoonUp => {
            img > 0 && moon_suits(listed, |band| !broadband(band), true)
        }
        BuiltinPreset::EmissionNebulaeHa => {
            kind == "emission_nebula" && suits(row, |band| band == Band::Ha)
        }
        // A rig without bands has no strip: its Img time is the stored rule's
        // windows, so their Moon-down minutes decide.
        BuiltinPreset::GalaxiesDarkSky => {
            kind == "galaxy"
                && if row.bands.is_empty() {
                    listed.rule_moon_down > 0
                } else {
                    moon_suits(listed, |_| true, false)
                }
        }
        BuiltinPreset::PlanetaryNebulaeOiii => {
            kind == "planetary_nebula" && suits(row, |band| band == Band::Oiii)
        }
        BuiltinPreset::MosaicCandidates => row.fit.iter().any(|rig| rig.fit.is_mosaic_candidate()),
        BuiltinPreset::FitsNicely => row.fit.iter().any(|rig| rig.fit.fits_nicely()),
    }
}

/// Whether a band `admit` accepts has window minutes under its curve while
/// the Moon is up (`moon_up`) or below the horizon; Moon up also asks the
/// band to suit the night.
fn moon_suits(listed: &Listed, admit: impl Fn(Band) -> bool, moon_up: bool) -> bool {
    listed.row.bands.iter().zip(&listed.moon).any(|(state, (up, down))| {
        admit(state.band) && if moon_up { *up > 0 && state.suits() } else { *down > 0 }
    })
}

/// The library's Moon curves for all seven bands, the strip with no rig:
/// what Tonight's windows are computed under.
pub(crate) fn library_band_curves(avoidance: &MoonAvoidance) -> Vec<(Band, MoonAvoidanceCurve)> {
    BANDS.iter().map(|band| (*band, avoidance.curve(*band))).collect()
}

/// The Filters strip bands of a rig selection, read in `snapshot`: all seven
/// with no rig, else the union of the rigs' bands.
pub(crate) async fn strip_bands_in(
    snapshot: &mut ReadSnapshot,
    selection: RigSelection,
) -> Result<Vec<Band>, LibraryError> {
    Ok(targets_rigs_in(snapshot, selection).await?.1)
}

/// `avoidance`'s curve of each of `bands`, with its band, in `bands` order.
pub(crate) fn curves_of(
    avoidance: &MoonAvoidance,
    bands: &[Band],
) -> Vec<(Band, MoonAvoidanceCurve)> {
    bands.iter().map(|band| (*band, avoidance.curve(*band))).collect()
}

/// The rigs a selection names, each with its bands and field of view, and
/// the Filters strip: all seven bands with no rig, else the union of the
/// rigs' bands in display order (PLAN-TGT-FR-06), read in `snapshot`.
async fn targets_rigs_in(
    snapshot: &mut ReadSnapshot,
    selection: RigSelection,
) -> Result<(Vec<TargetsRig>, Vec<Band>, BTreeSet<Band>), LibraryError> {
    let ids = match selection {
        RigSelection::None => return Ok((Vec::new(), BANDS.to_vec(), BTreeSet::new())),
        RigSelection::Rig { equipment_id } => vec![equipment_id],
        RigSelection::Project { project_id } => snapshot.project(project_id).await?.rig_ids,
    };
    let mut rigs = Vec::with_capacity(ids.len());
    let mut passing: Vec<(Band, bool)> = Vec::new();
    for id in ids {
        let rig = rig_in(snapshot, id).await.map_err(|error| error.concerning(id))?;
        for filter in &rig.filters.filters {
            passing.extend(filter.bands.iter().map(|band| (*band, filter.curve_override)));
        }
        rigs.push(TargetsRig {
            equipment_id: rig.equipment.id,
            name: rig.equipment.name,
            bands: rig.bands,
            field_of_view: rig.field_of_view,
        });
    }
    let strip =
        BANDS.into_iter().filter(|band| rigs.iter().any(|rig| rig.bands.contains(band))).collect();
    // A band is graded by its curve when every selected filter that passes it
    // has its own override on (spec 047 FR-030).
    let curved = BANDS
        .into_iter()
        .filter(|band| {
            let mut own = passing.iter().filter(|(passed, _)| passed == band).peekable();
            own.peek().is_some() && own.all(|(_, on)| *on)
        })
        .collect();
    Ok((rigs, strip, curved))
}

#[cfg(test)]
mod tests;
