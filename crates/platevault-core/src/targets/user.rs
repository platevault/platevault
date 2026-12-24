//! Explicit user-defined targets.

#[allow(clippy::wildcard_imports)]
use super::*;

/// Fields of an explicit user-defined target.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct UserTargetInput {
    pub designation: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub common_name: Option<String>,
    #[cfg_attr(feature = "wire", specta(type = ObjectTypeWire), schemars(with = "ObjectTypeWire"))]
    pub object_type: ObjectType,
    /// ICRS degrees; `None` keeps the position unknown.
    #[serde(default)]
    pub coordinates: Option<SkyCoordinates>,
}

/// The `snake_case` strings `simbad_resolver::ObjectType` (a foreign type the
/// `wire` derives can't reach) serializes as; only those derives read it.
#[cfg(feature = "wire")]
#[derive(specta::Type, schemars::JsonSchema)]
#[serde(rename = "ObjectType", rename_all = "snake_case")]
#[allow(dead_code, reason = "only the IPC type derives read it")]
enum ObjectTypeWire {
    Galaxy,
    PlanetaryNebula,
    EmissionNebula,
    ReflectionNebula,
    DarkNebula,
    OpenCluster,
    GlobularCluster,
    SupernovaRemnant,
    GalaxyCluster,
    DoubleStar,
    Asterism,
    Other,
}

/// Build an explicit user target with [`Provenance::User`].
///
/// Its id derives from the normalized designation in the user namespace, so it
/// never equals a seed or provider id. Nothing is persisted.
///
/// # Errors
/// `InvalidInput` when the designation or an alias has no searchable
/// characters, or coordinates are outside ICRS ranges or another frame.
pub fn user_target(input: &UserTargetInput) -> Result<TargetCandidate, LibraryError> {
    let designation = input.designation.trim();
    let key = normalize_alias(designation);
    if key.is_empty() {
        return Err(LibraryError::InvalidInput(format!(
            "user target designation {designation:?} has no searchable characters"
        )));
    }
    let coordinates = match &input.coordinates {
        Some(c) if c.frame != ICRS_FRAME => {
            return Err(LibraryError::InvalidInput(format!(
                "user target coordinates must use the {ICRS_FRAME} frame, not {:?}",
                c.frame
            )));
        }
        Some(c) => Some(validated_coordinates(c.ra_deg, c.dec_deg).ok_or_else(|| {
            LibraryError::InvalidInput(format!(
                "user target coordinates ({}, {}) are outside ICRS degree ranges",
                c.ra_deg, c.dec_deg
            ))
        })?),
        None => None,
    };
    let common_name = input.common_name.as_deref().map(str::trim).filter(|name| !name.is_empty());
    let mut aliases = Vec::with_capacity(input.aliases.len() + 2);
    push_user_alias(&mut aliases, designation, AliasKind::Designation)?;
    if let Some(name) = common_name {
        push_user_alias(&mut aliases, name, AliasKind::CommonName)?;
    }
    for alias in &input.aliases {
        push_user_alias(&mut aliases, alias.trim(), AliasKind::User)?;
    }
    Ok(TargetCandidate {
        id: target_id_from_designation(&namespace(USER_TARGET_ID_NAMESPACE), &key),
        designation: designation.to_owned(),
        aliases,
        common_name: common_name.map(str::to_owned),
        object_type: input.object_type.as_wire().to_owned(),
        coordinates,
        provenance: Provenance::User,
        provider_id: None,
        angular_size: None,
        catalogues: Vec::new(),
    })
}

fn push_user_alias(
    aliases: &mut Vec<TargetAlias>,
    text: &str,
    kind: AliasKind,
) -> Result<(), LibraryError> {
    let normalized = normalize_alias(text);
    if normalized.is_empty() {
        return Err(LibraryError::InvalidInput(format!(
            "user target alias {text:?} has no searchable characters"
        )));
    }
    if !aliases.iter().any(|a| a.normalized == normalized) {
        aliases.push(TargetAlias {
            text: text.to_owned(),
            normalized,
            kind: kind.as_wire().to_owned(),
            provenance: Provenance::User,
        });
    }
    Ok(())
}
