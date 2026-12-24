//! Sorting of the Targets list: the column keys and the natural order.

use std::cmp::Ordering;

use time::Date;

use super::Listed;
use crate::{Fit, RigFit, TargetRow, TargetsColumn, TargetsSort};

/// One column's value; `None` is unknown and sorts last either way.
enum Key<'a> {
    Text(&'a str),
    Number(f64),
    Day(Date),
}

fn key(row: &TargetRow, column: TargetsColumn) -> Option<Key<'_>> {
    match column {
        TargetsColumn::Designation => Some(Key::Text(&row.target.designation)),
        TargetsColumn::Favourite => Some(Key::Number(f64::from(u8::from(row.favourite)))),
        TargetsColumn::Type => Some(Key::Text(&row.target.object_type)),
        TargetsColumn::Altitude | TargetsColumn::MaxAlt => row.max_altitude_deg.map(Key::Number),
        TargetsColumn::Lunar => row.lunar_separation_deg.map(Key::Number),
        TargetsColumn::ImgTime => {
            row.img_time_minutes.map(|minutes| Key::Number(f64::from(minutes)))
        }
        TargetsColumn::Filters => (!row.bands.is_empty()).then(|| {
            Key::Number(f64::from(
                u8::try_from(row.bands.iter().filter(|state| state.suits()).count())
                    .unwrap_or(u8::MAX),
            ))
        }),
        TargetsColumn::Fit => best_coverage(&row.fit).map(Key::Number),
        TargetsColumn::Projects => row
            .projects
            .iter()
            .map(|badge| badge.name.as_str())
            .min_by(|a, b| natural(a, b))
            .map(Key::Text),
        TargetsColumn::Opposition => row.next_opposition.map(Key::Day),
        TargetsColumn::Sessions => Some(Key::Number(f64::from(row.sessions))),
        TargetsColumn::Captured => {
            Some(Key::Number(row.captured.iter().map(|channel| channel.seconds).sum()))
        }
    }
}

/// The best coverage of any rig whose fit is known: Fit sorts by it.
pub(super) fn best_coverage(fits: &[RigFit]) -> Option<f64> {
    fits.iter()
        .filter_map(|rig| match rig.fit {
            Fit::Fits { coverage } | Fit::Panels { coverage, .. } | Fit::Tiny { coverage } => {
                Some(coverage)
            }
            Fit::Unknown { .. } => None,
        })
        .max_by(f64::total_cmp)
}

fn compare_keys(first: &Key<'_>, second: &Key<'_>) -> Ordering {
    match (first, second) {
        (Key::Text(a), Key::Text(b)) => natural(a, b),
        (Key::Number(a), Key::Number(b)) => a.total_cmp(b),
        (Key::Day(a), Key::Day(b)) => a.cmp(b),
        _ => Ordering::Equal,
    }
}

/// Sort by the column, unknown values last in either direction, then by
/// Designation ascending and id.
pub(super) fn sort_rows(rows: &mut [Listed], sort: TargetsSort) {
    rows.sort_by(|a, b| {
        let (a, b) = (&a.row, &b.row);
        let primary = match (key(a, sort.column), key(b, sort.column)) {
            (Some(x), Some(y)) => {
                let order = compare_keys(&x, &y);
                if sort.descending {
                    order.reverse()
                } else {
                    order
                }
            }
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        primary
            .then_with(|| natural(&a.target.designation, &b.target.designation))
            .then_with(|| a.target.id.cmp(&b.target.id))
    });
}

/// Case-insensitive natural order: digit runs compare by value, so M 2 sorts
/// before M 10.
pub(super) fn natural(first: &str, second: &str) -> Ordering {
    let (mut a, mut b) = (first.chars().peekable(), second.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let left = digits(&mut a);
                let right = digits(&mut b);
                let order = left
                    .trim_start_matches('0')
                    .len()
                    .cmp(&right.trim_start_matches('0').len())
                    .then_with(|| left.trim_start_matches('0').cmp(right.trim_start_matches('0')));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

fn digits(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut run = String::new();
    while let Some(digit) = chars.next_if(char::is_ascii_digit) {
        run.push(digit);
    }
    run
}
