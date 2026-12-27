// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The user's own aliases of the built-in filters (F-33 part 2, spec 072
//! PLAN-EQ-FR-04a). The built-in filters and their seeded aliases are code
//! (`platevault_model::built_in_filter`); only what the user adds is stored.
//! An alias belongs to one filter: it is refused when any built-in, seeded or
//! user alias, or any filter record's name or FILTER value already says it.

use platevault_model::{
    built_in_filter_names, checked_alias, seeded_aliases, BuiltInFilter, FilterAliases,
    LibraryError,
};
use sqlx::sqlite::SqliteConnection;
use sqlx::Row;

use crate::{now, Catalog, Result};

impl Catalog {
    /// Every built-in filter with its seeded aliases and the user's own.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn built_in_filters(&self) -> Result<Vec<BuiltInFilter>> {
        let mut conn = self.reader().await?;
        let rows = alias_rows(&mut conn).await?;
        Ok(built_in_filter_names()
            .map(|name| BuiltInFilter {
                name: name.to_owned(),
                seeded_aliases: seeded_aliases(name).iter().map(|a| (*a).to_owned()).collect(),
                user_aliases: rows
                    .iter()
                    .filter(|(_, filter)| filter == name)
                    .map(|(alias, _)| alias.clone())
                    .collect(),
            })
            .collect())
    }

    /// The user's aliases as the matching functions read them.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn filter_aliases(&self) -> Result<FilterAliases> {
        let mut conn = self.reader().await?;
        read_aliases(&mut conn).await
    }

    /// Add the user's own alias to a built-in filter; stored trimmed.
    ///
    /// # Errors
    /// `InvalidInput` naming `filter` for an unknown built-in, or `alias` for a
    /// blank or too long alias, or one that already names a filter.
    pub async fn add_built_in_alias(&self, filter: &str, alias: &str) -> Result<()> {
        let filter = known_built_in(filter)?;
        let alias = checked_alias(alias)?;
        let stamp = now()?;
        audited_write!(
            self,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                let rows = alias_rows(conn).await?;
                let aliases =
                    FilterAliases::new(rows.iter().map(|(a, f)| (a.as_str(), f.as_str())));
                if let Some(owner) = aliases.built_in(&alias) {
                    return Err(LibraryError::invalid_field(
                        "alias",
                        format!("{alias} already names the filter {owner}"),
                    ));
                }
                let records = sqlx::query("SELECT name, match_values FROM filters")
                    .fetch_all(&mut *conn)
                    .await?;
                for record in &records {
                    let name: String = record.try_get("name")?;
                    let values: Vec<String> =
                        crate::from_json(&record.try_get::<String, _>("match_values")?)?;
                    if std::iter::once(&name).chain(&values).any(|v| aliases.same(&alias, v)) {
                        return Err(LibraryError::invalid_field(
                            "alias",
                            format!("{alias} already belongs to the filter {name}"),
                        ));
                    }
                }
                sqlx::query(
                    "INSERT INTO builtin_filter_aliases (alias_key, alias, filter, updated_at) \
                     VALUES (lower(trim(?1)), ?1, ?2, ?3)",
                )
                .bind(&alias)
                .bind(filter)
                .bind(&stamp)
                .execute(&mut *conn)
                .await?;
                Ok(())
            }
        )
    }

    /// Remove one of the user's own aliases; a seeded alias cannot be removed
    /// and a repeat is a no-op.
    ///
    /// # Errors
    /// `InvalidInput` naming `filter` for an unknown built-in.
    pub async fn remove_built_in_alias(&self, filter: &str, alias: &str) -> Result<()> {
        let filter = known_built_in(filter)?;
        audited_write!(
            self,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                sqlx::query(
                    "DELETE FROM builtin_filter_aliases \
                     WHERE filter = ?1 AND alias_key = lower(trim(?2))",
                )
                .bind(filter)
                .bind(alias)
                .execute(&mut *conn)
                .await?;
                Ok(())
            }
        )
    }

    /// Clear the user's own aliases of one built-in, leaving the seeded ones.
    ///
    /// # Errors
    /// `InvalidInput` naming `filter` for an unknown built-in.
    pub async fn reset_built_in_aliases(&self, filter: &str) -> Result<()> {
        let filter = known_built_in(filter)?;
        audited_write!(
            self,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                sqlx::query("DELETE FROM builtin_filter_aliases WHERE filter = ?1")
                    .bind(filter)
                    .execute(&mut *conn)
                    .await?;
                Ok(())
            }
        )
    }
}

/// The user's aliases, read on the caller's connection.
pub async fn read_aliases(conn: &mut SqliteConnection) -> Result<FilterAliases> {
    let rows = alias_rows(conn).await?;
    Ok(FilterAliases::new(rows.iter().map(|(a, f)| (a.as_str(), f.as_str()))))
}

/// The stored built-in name for a caller's `filter`, exactly as built in.
fn known_built_in(filter: &str) -> Result<&'static str> {
    built_in_filter_names()
        .find(|name| *name == filter)
        .ok_or_else(|| LibraryError::invalid_field("filter", format!("{filter} is not built in")))
}

/// `(alias, built-in name)` rows in the order they were added.
async fn alias_rows(conn: &mut SqliteConnection) -> Result<Vec<(String, String)>> {
    let rows = sqlx::query("SELECT alias, filter FROM builtin_filter_aliases ORDER BY rowid")
        .fetch_all(&mut *conn)
        .await?;
    rows.iter().map(|row| Ok((row.try_get("alias")?, row.try_get("filter")?))).collect()
}

/// Refuse a filter record that clashes in the one name space shared by filter
/// names and user aliases, ignoring case and surrounding space: a name another
/// record has (checked for a new record or a changed name, so a record already
/// saved under a clashing name stays editable), and a name or FILTER value that
/// is one of the user's aliases. A built-in's own name is not taken: a record
/// named Ha is the user's own Ha, and it matches the built-in's aliases
/// (`same_filter`).
pub(super) async fn refuse_clashes(
    conn: &mut SqliteConnection,
    filter: &platevault_model::FilterRecord,
) -> Result<()> {
    let aliases = read_aliases(conn).await?;
    if aliases.user_alias(&filter.name).is_some() {
        return Err(LibraryError::invalid_field(
            "name",
            format!("{} is an alias of a built-in filter", filter.name),
        ));
    }
    if let Some(value) = filter.match_values.iter().find(|v| aliases.user_alias(v).is_some()) {
        return Err(LibraryError::invalid_field(
            "matchValues",
            format!("{value} is an alias of a built-in filter"),
        ));
    }
    let id = filter.id.to_string();
    let stored: Option<String> = sqlx::query_scalar("SELECT name FROM filters WHERE id = ?1")
        .bind(&id)
        .fetch_optional(&mut *conn)
        .await?;
    let key = filter.name.trim().to_lowercase();
    if stored.is_some_and(|name| name.trim().to_lowercase() == key) {
        return Ok(());
    }
    let names = sqlx::query("SELECT name FROM filters WHERE id <> ?1")
        .bind(&id)
        .fetch_all(&mut *conn)
        .await?;
    for row in &names {
        if row.try_get::<String, _>("name")?.trim().to_lowercase() == key {
            return Err(LibraryError::invalid_field(
                "name",
                format!("a filter {} exists", filter.name),
            ));
        }
    }
    Ok(())
}
