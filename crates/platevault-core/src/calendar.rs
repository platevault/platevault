// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Calendar export (spec 072): RFC 5545 rendering of a confirmed window
//! snapshot with UTC instants, and the atomic write of the one user-chosen
//! `.ics` file. The application keeps no copy and never rewrites the file.
//!
//! Each window is one `VEVENT` with UTC `DTSTART` and `DTEND`, so no
//! `VTIMEZONE` is needed and every client shows the exact instants (research
//! R21). Lines end in CRLF and fold at 75 octets without splitting a character.

use fs_pathsafe::sync;
use std::io::Write as _;
use std::path::Path;

use serde::Serialize;
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, UtcOffset};
use uuid::Uuid;

use crate::{
    Band, CalendarSnapshot, Darkness, EffectivePlanCriteria, LibraryError, MoonCriterion,
    NightMoonLimit, ObservingWindow,
};

const LINE_OCTETS: usize = 75;

/// The bytes a snapshot write left on disk.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SavedCalendar {
    pub sha256: String,
    pub byte_count: u64,
}

/// SHA-256 over the canonical JSON of the snapshot: the Target and its
/// revision, the site and its revision, the zone, the night range, the criteria
/// and the selected windows. Export compares it with the reviewed digest.
///
/// # Errors
/// `InvalidInput` when an instant cannot be written as RFC 3339.
pub fn snapshot_digest(snapshot: &CalendarSnapshot) -> Result<String, LibraryError> {
    Ok(hex::encode(Sha256::digest(canonical_json(snapshot)?)))
}

/// The canonical JSON both export digests hash: `value`'s serde JSON with the
/// keys of every object, at every depth, in byte order, and no whitespace.
/// The bytes then depend on the values alone, never on field declaration or
/// map insertion order. Field types are the wire types: integers (revisions,
/// minutes) and floats (degrees, days) as JSON numbers in `serde_json`'s
/// shortest round-trip form, ids as hyphenated lowercase UUID strings, nights
/// as `YYYY-MM-DD` and instants as RFC 3339 UTC strings, enums as their tag
/// strings, an absent optional as `null`. Arrays keep their order.
///
/// # Errors
/// `InvalidInput` when a value cannot be written as JSON.
pub fn canonical_json(value: &impl Serialize) -> Result<Vec<u8>, LibraryError> {
    fn sorted(value: serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(map) => {
                let mut entries: Vec<_> = map.into_iter().collect();
                entries.sort_by(|(a, _), (b, _)| a.cmp(b));
                serde_json::Value::Object(
                    entries.into_iter().map(|(k, v)| (k, sorted(v))).collect(),
                )
            }
            serde_json::Value::Array(items) => {
                serde_json::Value::Array(items.into_iter().map(sorted).collect())
            }
            leaf => leaf,
        }
    }
    Ok(serde_json::to_vec(&sorted(serde_json::to_value(value)?))?)
}

/// The batch export's digest input: the object `{criteria, snapshots}`,
/// never a tuple or an array. `criteria` is the batch's
/// [`EffectivePlanCriteria`] (values, sources, `libraryRevision`,
/// `projectId`, `overrideRevision`); `snapshots` the Targets'
/// [`CalendarSnapshot`]s in Target id order.
#[derive(Serialize)]
struct PlanDigestInput<'a> {
    criteria: &'a EffectivePlanCriteria,
    snapshots: &'a [CalendarSnapshot],
}

/// SHA-256, lowercase hex, over the canonical JSON ([`canonical_json`]) of
/// `{criteria, snapshots}`: an empty batch still binds its criteria.
///
/// # Errors
/// As [`canonical_json`].
pub fn plan_digest(
    criteria: &EffectivePlanCriteria,
    snapshots: &[CalendarSnapshot],
) -> Result<String, LibraryError> {
    let input = PlanDigestInput { criteria, snapshots };
    Ok(hex::encode(Sha256::digest(canonical_json(&input)?)))
}

/// Render the snapshot as an RFC 5545 calendar, deterministically for `stamp`.
#[must_use]
pub fn render_ics(snapshot: &CalendarSnapshot, stamp: OffsetDateTime) -> String {
    let name = format!("{} from {}", snapshot.designation, snapshot.site.name);
    render_calendar(&name, &snapshot.time_zone, std::slice::from_ref(snapshot), stamp)
}

/// Render several Targets' snapshots as one RFC 5545 calendar named `name`,
/// every window of every snapshot in time order, deterministically for `stamp`.
#[must_use]
pub fn render_calendar(
    name: &str,
    time_zone: &str,
    snapshots: &[CalendarSnapshot],
    stamp: OffsetDateTime,
) -> String {
    let mut events: Vec<(&CalendarSnapshot, &ObservingWindow)> = snapshots
        .iter()
        .flat_map(|snapshot| snapshot.windows.iter().map(move |window| (snapshot, window)))
        .collect();
    events.sort_by_key(|(_, window)| (window.start_utc, window.key));
    let mut out = String::new();
    let mut line = |text: String| fold_into(&mut out, &text);
    line("BEGIN:VCALENDAR".into());
    line("VERSION:2.0".into());
    line("PRODID:-//PlateVault//Observing plans 1//EN".into());
    line("CALSCALE:GREGORIAN".into());
    line("METHOD:PUBLISH".into());
    line(format!("X-WR-CALNAME:{}", escape(name)));
    line(format!("X-WR-TIMEZONE:{}", escape(time_zone)));
    for (snapshot, window) in events {
        line("BEGIN:VEVENT".into());
        line(format!("UID:{}", uid(window)));
        line(format!("DTSTAMP:{}", utc_stamp(stamp)));
        line(format!("DTSTART:{}", utc_stamp(window.start_utc)));
        line(format!("DTEND:{}", utc_stamp(window.end_utc)));
        line(format!("SUMMARY:{}", escape(&format!("{} observing window", snapshot.designation))));
        line(format!("LOCATION:{}", escape(&snapshot.site.name)));
        line(format!("GEO:{:.6};{:.6}", snapshot.site.latitude_deg, snapshot.site.longitude_deg));
        line(format!("DESCRIPTION:{}", escape(&description(snapshot, window))));
        line("TRANSP:TRANSPARENT".into());
        line("END:VEVENT".into());
    }
    line("END:VCALENDAR".into());
    out
}

/// Write the snapshot bytes to the user-chosen `.ics` path: a new temporary
/// file in the same folder, synced, renamed onto the path, then the folder
/// synced. The temporary name has a fixed length, so any name the save panel
/// accepts can be written. The folder is opened before anything is written,
/// so every failure happens before the rename: it removes the temporary file
/// and leaves any existing file unchanged. Once the rename has replaced the
/// file, the write reports it saved: the new bytes are in place and synced,
/// and a failed folder sync leaves only the rename's durability unconfirmed.
///
/// # Errors
/// `InvalidInput` for a path without the `.ics` extension or without a parent
/// folder; `AccessDenied`, `NotFound` or `SourceUnavailable` naming the path
/// when a filesystem step before the rename fails.
pub fn write_snapshot(path: &Path, bytes: &[u8]) -> Result<SavedCalendar, LibraryError> {
    let is_ics = path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("ics"));
    let (Some(folder), Some(_), true) = (path.parent(), path.file_name(), is_ics) else {
        return Err(LibraryError::InvalidInput(format!(
            "calendar path {} must name a file with the .ics extension",
            path.display()
        )));
    };
    let folder = if folder.as_os_str().is_empty() { Path::new(".") } else { folder };
    // Windows commits a rename with the file's metadata; a folder handle
    // cannot be synced there.
    #[cfg(unix)]
    let folder_handle =
        std::fs::File::open(folder).map_err(|error| LibraryError::from_io(path, &error))?;
    let temporary = folder.join(format!(".platevault-{}.ics.partial", Uuid::new_v4().simple()));
    let written = (|| {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?;
        file.write_all(bytes)?;
        sync::sync(&file)?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if let Err(error) = written {
        // Removing a temporary file that was never created fails harmlessly.
        let _ = std::fs::remove_file(&temporary);
        return Err(LibraryError::from_io(path, &error));
    }
    // Commit the rename. The new bytes are in place and synced, so a failed
    // folder sync cannot make the write a failure.
    #[cfg(unix)]
    let _ = sync::sync(&folder_handle);
    Ok(SavedCalendar {
        sha256: hex::encode(Sha256::digest(bytes)),
        byte_count: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
    })
}

fn uid(window: &ObservingWindow) -> String {
    let key = window.key;
    let start = key.start_utc();
    format!(
        "{}-{}-{:04}{:02}{:02}T{:02}{:02}Z@platevault",
        key.target_id(),
        key.site_id(),
        start.year(),
        u8::from(start.month()),
        start.day(),
        start.hour(),
        start.minute()
    )
}

fn utc_stamp(at: OffsetDateTime) -> String {
    let at = at.to_offset(UtcOffset::UTC);
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    )
}

fn local_text(at: OffsetDateTime) -> String {
    let offset = at.offset();
    let (hours, minutes, _) = offset.as_hms();
    let sign = if offset.is_negative() { '-' } else { '+' };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{sign}{:02}:{:02}",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second(),
        hours.unsigned_abs(),
        minutes.unsigned_abs()
    )
}

fn description(snapshot: &CalendarSnapshot, window: &ObservingWindow) -> String {
    let criteria = &snapshot.criteria.values;
    let darkness = match criteria.darkness {
        Darkness::Civil => "civil darkness (Sun below -6 degrees)",
        Darkness::Nautical => "nautical darkness (Sun below -12 degrees)",
        Darkness::Astronomical => "astronomical darkness (Sun below -18 degrees)",
    };
    let limit = snapshot.moon_limits.iter().find(|limit| limit.night == window.night);
    let moon = match limit {
        Some(NightMoonLimit { usable_limit: Some(usable), band, .. }) => format!(
            "Moon penalty at most {usable}x (usable window of the {} band)",
            band_name(*band)
        ),
        Some(limit) => {
            format!(
                "{} (saved {} band Moon-avoidance curve)",
                moon_text(limit.moon),
                band_name(limit.band)
            )
        }
        None => moon_text(MoonCriterion::None),
    };
    format!(
        "{} from {} ({:.6}, {:.6}), time zone {}. Local {} to {} ({} minutes). \
         Criteria: altitude at least {} degrees, {darkness}, {moon}, at least {} minutes. \
         Astronomical suitability only, computed with skymath 0.9.0, geometric, no refraction.",
        snapshot.designation,
        snapshot.site.name,
        snapshot.site.latitude_deg,
        snapshot.site.longitude_deg,
        snapshot.time_zone,
        local_text(window.start_local),
        local_text(window.end_local),
        window.duration_minutes,
        criteria.min_altitude_deg,
        criteria.min_duration_minutes,
    )
}

fn moon_text(moon: MoonCriterion) -> String {
    match moon {
        MoonCriterion::None => "no Moon limit".to_owned(),
        MoonCriterion::BelowHorizon => "Moon below the horizon".to_owned(),
        MoonCriterion::MinSeparation { min_separation_deg } => {
            // One decimal, rounded up so "at least" never understates the limit. The
            // epsilon absorbs float noise from the multiply ((0.1 + 0.2) * 10.0 is
            // 3.0000000000000004); `+ 0.0` turns the -0.0 that a 0.0 limit yields into 0.0.
            let degrees = (min_separation_deg * 10.0 - 1e-9).ceil() / 10.0 + 0.0;
            format!("Moon at least {degrees:.1} degrees away while up")
        }
    }
}

fn band_name(band: Band) -> &'static str {
    match band {
        Band::L => "L",
        Band::R => "R",
        Band::G => "G",
        Band::B => "B",
        Band::Ha => "Ha",
        Band::Sii => "SII",
        Band::Oiii => "OIII",
    }
}

/// RFC 5545 TEXT escaping: backslash, semicolon, comma and newline.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            other => out.push(other),
        }
    }
    out
}

/// Append one content line, folded so no physical line exceeds 75 octets;
/// each continuation starts with one space.
fn fold_into(out: &mut String, line: &str) {
    let mut used = 0;
    for character in line.chars() {
        let width = character.len_utf8();
        if used + width > LINE_OCTETS {
            out.push_str("\r\n ");
            used = 1;
        }
        out.push(character);
        used += width;
    }
    out.push_str("\r\n");
}
