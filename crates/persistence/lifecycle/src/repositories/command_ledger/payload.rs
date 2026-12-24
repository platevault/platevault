// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// Compute the actor-bound SHA-256 identity used by `command_execution`.
pub fn canonical_payload_digest(
    actor_id: &str,
    operation: &str,
    payload: &Value,
) -> Result<String> {
    if actor_id.is_empty() || operation.is_empty() {
        return Err(CommandLedgerError::InvalidInput(
            "actor and operation are required".to_owned(),
        ));
    }
    let canonical = canonical_json(payload)?;
    let mut hasher = Sha256::new();
    hasher.update(operation.as_bytes());
    hasher.update([0]);
    hasher.update(actor_id.as_bytes());
    hasher.update([0]);
    hasher.update(canonical.as_bytes());
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

pub(super) fn canonical_json(value: &Value) -> Result<String> {
    Ok(serde_json::to_string(&canonicalize(value))?)
}

pub(super) fn canonicalize(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut sorted = Map::new();
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort_unstable();
            for key in keys {
                sorted.insert(key.clone(), canonicalize(&map[key]));
            }
            Value::Object(sorted)
        }
        Value::Array(values) => Value::Array(values.iter().map(canonicalize).collect()),
        other => other.clone(),
    }
}

pub(super) fn canonical_outbox_digest(
    events: &[OutboxInput],
    payloads: &[String],
) -> Result<String> {
    if events.len() != payloads.len() {
        return Err(CommandLedgerError::InvalidInput(
            "outbox payload/dto cardinality mismatch".to_owned(),
        ));
    }
    let mut manifest = Vec::with_capacity(events.len());
    for (ordinal, (event, payload)) in events.iter().zip(payloads).enumerate() {
        manifest.push(json!({
            "ordinal": ordinal,
            "aggregate": aggregate_json(event.aggregate),
            "eventType": event.event_type,
            "payload": serde_json::from_str::<Value>(payload)?,
        }));
    }
    digest_manifest(&Value::Array(manifest))
}

pub(super) fn digest_manifest(value: &Value) -> Result<String> {
    let canonical = canonical_json(value)?;
    let mut hasher = Sha256::new();
    hasher.update(canonical.as_bytes());
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

pub(super) fn aggregate_json(aggregate: AggregateRef) -> Value {
    Value::Array(
        aggregate
            .values()
            .into_iter()
            .map(|value| value.map_or(Value::Null, Value::from))
            .collect(),
    )
}

pub(super) fn safe_payload_json(value: &Value) -> Result<String> {
    if !value.is_object() {
        return Err(CommandLedgerError::InvalidInput("event payload must be an object".to_owned()));
    }
    let bounded = validate_payload_value(value, None)?;
    let serialized = canonical_json(&bounded)?;
    if serialized.len() > MAX_OUTBOX_PAYLOAD_BYTES {
        return Err(CommandLedgerError::InvalidInput("event payload is too large".to_owned()));
    }
    Ok(serialized)
}

/// Serialize only the fields that are part of the reviewed event DTO union.
/// Unknown fields are rejected rather than copied and redacted heuristically;
/// this makes adding a new event payload an explicit code review boundary.
pub(super) fn validate_payload_value(value: &Value, key: Option<&str>) -> Result<Value> {
    if let Some(key) = key {
        if is_sensitive_key(key) {
            return Err(CommandLedgerError::InvalidInput(
                "event payload contains a sensitive field".to_owned(),
            ));
        }
        if !is_allowed_payload_key(key) {
            return Err(CommandLedgerError::InvalidInput(format!(
                "event payload field is not allowlisted: {key}"
            )));
        }
    }
    match value {
        Value::Object(map) => {
            if map.len() > 64 {
                return Err(CommandLedgerError::InvalidInput(
                    "event payload has too many fields".to_owned(),
                ));
            }
            let mut output = Map::new();
            for (field, value) in map {
                output.insert(field.clone(), validate_payload_value(value, Some(field))?);
            }
            Ok(Value::Object(output))
        }
        Value::Array(values) => {
            if values.len() > 500 {
                return Err(CommandLedgerError::InvalidInput(
                    "event payload array is too large".to_owned(),
                ));
            }
            values
                .iter()
                .map(|value| validate_payload_value(value, None))
                .collect::<Result<Vec<_>>>()
                .map(Value::Array)
        }
        Value::String(value) => {
            if value.len() > MAX_SAFE_STRING_BYTES || value.chars().any(char::is_control) {
                return Err(CommandLedgerError::InvalidInput(
                    "event payload string is not bounded".to_owned(),
                ));
            }
            Ok(Value::String(value.clone()))
        }
        other => Ok(other.clone()),
    }
}

pub(super) fn is_sensitive_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    [
        "api_key",
        "apikey",
        "authorization",
        "cookie",
        "path",
        "secret",
        "token",
        "password",
        "credential",
        "stack",
        "exception",
        "rawpayload",
        "sourcepayload",
        "absolute",
    ]
    .iter()
    .any(|needle| key.contains(needle))
}

pub(super) fn is_allowed_payload_key(key: &str) -> bool {
    [
        "eventId",
        "occurredAt",
        "actorId",
        "commandId",
        "entityRefs",
        "entityType",
        "entityId",
        "operationId",
        "proposalId",
        "sessionId",
        "panelGroupId",
        "mosaicId",
        "projectId",
        "handoffId",
        "planId",
        "resolutionId",
        "revision",
        "selectedSiteId",
        "selectedTimezone",
        "decision",
        "derivedObservingNight",
        "planRevision",
        "approvedPlanDigest",
        "processedSessionCount",
        "totalSessionCount",
        "processedFrameCount",
        "totalFrameCount",
        "sourcePlanId",
        "kind",
        "resultSnapshotId",
        "sessionCount",
        "frameMembershipCount",
        "singletonPanelGroupCount",
        "blockedFrameCount",
        "failureCode",
        "state",
        "status",
        "count",
        "total",
        "ok",
        "reason",
        "errorCode",
        "evidenceRef",
        "beforeRevisionCount",
        "afterRevisionCount",
        "expectedRevision",
        "actualRevision",
        "value",
    ]
    .contains(&key)
}

pub(super) fn bounded_safe_string(value: &str) -> Result<String> {
    if value.is_empty() || value.len() > MAX_SAFE_STRING_BYTES {
        return Err(CommandLedgerError::InvalidInput(
            "delivery error code is not bounded".to_owned(),
        ));
    }
    if value.chars().any(char::is_control)
        || value
            .chars()
            .any(|character| !(character.is_ascii_alphanumeric() || ".-_".contains(character)))
    {
        return Err(CommandLedgerError::InvalidInput(
            "delivery error code contains control text".to_owned(),
        ));
    }
    Ok(value.to_owned())
}

/// Whether a stored lease expiry is still in the future.
///
/// Both sides are parsed rather than compared as strings: [`add_ttl`] preserves
/// the caller's UTC offset and subsecond digit count, so two equally valid
/// RFC-3339 renderings of the same instant sort wrongly against each other. An
/// unparseable stored expiry counts as ACTIVE so a live lease can never be
/// stolen.
pub(super) fn lease_is_active(expiry: Option<&str>, now: &str) -> bool {
    let Some(expiry) = expiry else { return false };
    let (Ok(expiry), Ok(now)) =
        (OffsetDateTime::parse(expiry, &Rfc3339), OffsetDateTime::parse(now, &Rfc3339))
    else {
        return true;
    };
    expiry > now
}

pub(super) fn add_ttl(now: &str, ttl: Duration) -> Result<String> {
    let parsed = OffsetDateTime::parse(now, &Rfc3339)
        .map_err(|_| CommandLedgerError::InvalidInput("timestamp is not RFC3339".to_owned()))?;
    let seconds = i64::try_from(ttl.as_secs())
        .map_err(|_| CommandLedgerError::InvalidInput("lease TTL is too large".to_owned()))?;
    let nanos = i32::try_from(ttl.subsec_nanos())
        .map_err(|_| CommandLedgerError::InvalidInput("lease TTL is too large".to_owned()))?;
    parsed
        .checked_add(TimeDuration::new(seconds, nanos))
        .ok_or_else(|| CommandLedgerError::InvalidInput("lease expiry overflow".to_owned()))?
        .format(&Rfc3339)
        .map_err(|_| CommandLedgerError::InvalidInput("timestamp formatting failed".to_owned()))
}
