// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Rust-side contract DTO boundary.

pub mod archive;
pub mod audit;
pub mod calibration;
pub mod calibration_match;
pub mod calibration_tolerances;
pub mod captures;
pub mod cleanup;
pub mod cone_search;
pub mod dev;
pub mod enums;
pub mod error_code;
pub mod framing;
pub mod inbox;
pub mod ingestion;
pub mod inventory;
pub mod inventory_frame;
pub mod ipc_request;
pub mod library_requests;
pub mod lifecycle;
pub mod log;
pub mod manifests;
pub mod native;
pub mod onboarding;
pub mod patterns;
pub mod plan_apply;
pub mod plans;
pub mod preferences;
pub mod prepared_views;
pub mod projects;
pub mod projects_v2;
pub mod protection;
pub mod provenance;
pub mod review;
pub mod roots;
pub mod search;
pub mod sessions;
pub mod settings;
pub mod source_view_generate;
pub mod source_view_verify;
pub mod status;
pub mod targets;
pub mod tools;
pub mod updates;

// ── Re-exported domain-owned stored types (spec 042 T254) ─────────────────
//
// `equipment`, `first_run`, and the settings stored types now live in
// `domain_core` so the persistence layer can depend on them without importing
// this transport crate (fixes the `persistence/db → contracts/core` layering
// inversion). They are re-exported here verbatim so the IPC command surface,
// the generated TypeScript bindings, and every existing
// `contracts_core::{equipment,first_run}::*` import are byte-identical.
pub use domain_core::equipment;
pub use domain_core::first_run;

pub use domain_core::JsonAny;

// Re-export shared enums for convenience.
pub use enums::{Density, ViewMode};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const CONTRACT_VERSION: &str = "1.0.0";

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RequestId(pub String);

#[derive(
    Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize, specta::Type,
)]
#[serde(transparent)]
pub struct OperationId(pub String);

#[derive(
    Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize, specta::Type,
)]
#[serde(transparent)]
pub struct OperationName(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestEnvelope<T> {
    pub contract_version: String,
    pub operation: OperationName,
    pub request_id: RequestId,
    pub payload: T,
}

impl<T> RequestEnvelope<T> {
    #[must_use]
    pub fn new(operation: OperationName, request_id: RequestId, payload: T) -> Self {
        Self { contract_version: CONTRACT_VERSION.to_owned(), operation, request_id, payload }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponseEnvelope<T> {
    pub contract_version: String,
    pub request_id: RequestId,
    pub status: ResponseStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ContractError>,
}

impl<T> ResponseEnvelope<T> {
    #[must_use]
    pub fn ok(request_id: RequestId, payload: T) -> Self {
        Self {
            contract_version: CONTRACT_VERSION.to_owned(),
            request_id,
            status: ResponseStatus::Ok,
            payload: Some(payload),
            error: None,
        }
    }

    #[must_use]
    pub fn error(request_id: RequestId, error: ContractError) -> Self {
        Self {
            contract_version: CONTRACT_VERSION.to_owned(),
            request_id,
            status: ResponseStatus::Error,
            payload: None,
            error: Some(error),
        }
    }
}

#[derive(
    Clone,
    Copy,
    Debug,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ResponseStatus {
    Ok,
    Error,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OperationHandle {
    pub operation_id: OperationId,
    pub operation: OperationName,
    pub status: OperationStatus,
}

impl OperationHandle {
    #[must_use]
    pub const fn new(
        operation_id: OperationId,
        operation: OperationName,
        status: OperationStatus,
    ) -> Self {
        Self { operation_id, operation, status }
    }
}

#[derive(
    Clone,
    Copy,
    Debug,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
    Serialize,
    Deserialize,
    specta::Type,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum OperationStatus {
    Queued,
    Running,
    Cancelling,
    Cancelled,
    Completed,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OperationEvent {
    pub contract_version: String,
    pub operation_id: OperationId,
    pub event_type: OperationEventType,
    pub sequence: u64,
    // `JsonAny` is wire-equivalent to `serde_json::Value` (serde-transparent)
    // but exports as the opaque TS `unknown`, avoiding specta's infinite
    // recursive-inline expansion of raw `Value` (spec 042 US16, T240).
    pub payload: JsonAny,
}

impl OperationEvent {
    #[must_use]
    pub fn new(
        operation_id: OperationId,
        event_type: OperationEventType,
        sequence: u64,
        payload: Value,
    ) -> Self {
        Self {
            contract_version: CONTRACT_VERSION.to_owned(),
            operation_id,
            event_type,
            sequence,
            payload: JsonAny::from(payload),
        }
    }
}

#[derive(
    Clone,
    Copy,
    Debug,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
    Serialize,
    Deserialize,
    specta::Type,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum OperationEventType {
    Progress,
    DiscoveredItemBatch,
    ExtractedMetadataBatch,
    FailedFileBatch,
    CandidateBatch,
    ObservedArtifactBatch,
    ItemStarted,
    ItemApplied,
    ItemFailed,
    Warning,
    Completed,
    Failed,
    Custom,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ContractError {
    pub code: error_code::ErrorCode,
    pub message: String,
    pub severity: ErrorSeverity,
    pub retryable: bool,
    #[serde(default)]
    pub details: JsonAny,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_errors: Vec<FieldError>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recovery_actions: Vec<RecoveryAction>,
}

impl ContractError {
    #[must_use]
    pub fn new(
        code: error_code::ErrorCode,
        message: impl Into<String>,
        severity: ErrorSeverity,
        retryable: bool,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            severity,
            retryable,
            details: JsonAny::from(Value::Object(serde_json::Map::new())),
            field_errors: Vec::new(),
            recovery_actions: Vec::new(),
        }
    }

    /// Wrap a legacy plain-string error as an `InternalError` blocking error.
    #[must_use]
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(error_code::ErrorCode::InternalError, message, ErrorSeverity::Blocking, false)
    }

    /// `validation.request_invalid` with one entry per offending field.
    ///
    /// The entries go in `details` as the 062 portable `field_errors` case
    /// (`{ kind, fields: [{ field, reasonCode }] }`) and stay in
    /// `fieldErrors` for the desktop's own readers.
    #[must_use]
    pub fn request_invalid(field_errors: Vec<FieldError>) -> Self {
        let fields: Vec<Value> = field_errors
            .iter()
            .map(|e| serde_json::json!({ "field": e.field, "reasonCode": e.code }))
            .collect();
        let mut error = Self::new(
            error_code::ErrorCode::ValidationRequestInvalid,
            "Request is invalid.",
            ErrorSeverity::Blocking,
            false,
        )
        .with_details(serde_json::json!({ "kind": "field_errors", "fields": fields }));
        error.field_errors = field_errors;
        error
    }

    /// `resource.unavailable`: detail-free (`details` is `null`), so a
    /// missing and an unauthorized resource look the same to the caller.
    #[must_use]
    pub fn resource_unavailable() -> Self {
        Self::new(
            error_code::ErrorCode::ResourceUnavailable,
            "Resource unavailable.",
            ErrorSeverity::Blocking,
            false,
        )
        .with_details(Value::Null)
    }

    #[must_use]
    pub fn with_details(mut self, details: Value) -> Self {
        self.details = JsonAny::from(details);
        self
    }

    #[must_use]
    pub fn with_field_error(mut self, field_error: FieldError) -> Self {
        self.field_errors.push(field_error);
        self
    }

    #[must_use]
    pub fn with_recovery_action(mut self, recovery_action: RecoveryAction) -> Self {
        self.recovery_actions.push(recovery_action);
        self
    }
}

#[derive(
    Clone,
    Copy,
    Debug,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
    Serialize,
    Deserialize,
    specta::Type,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ErrorSeverity {
    Info,
    Warning,
    Blocking,
    Fatal,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FieldError {
    pub field: String,
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryAction {
    pub code: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        ContractError, ErrorSeverity, OperationEvent, OperationEventType, OperationId,
        OperationName, RequestEnvelope, RequestId, ResponseEnvelope, ResponseStatus,
    };

    #[test]
    fn serializes_request_envelope_with_contract_fields() {
        let envelope = RequestEnvelope::new(
            OperationName("library.scan.start".to_owned()),
            RequestId("req-1".to_owned()),
            json!({ "rootIds": ["root-1"] }),
        );

        assert_eq!(
            serde_json::to_value(envelope).unwrap(),
            json!({
                "contractVersion": "1.0.0",
                "operation": "library.scan.start",
                "requestId": "req-1",
                "payload": { "rootIds": ["root-1"] }
            })
        );
    }

    #[test]
    fn serializes_success_response_without_error() {
        let envelope = ResponseEnvelope::ok(RequestId("req-1".to_owned()), json!({ "ok": true }));
        let value = serde_json::to_value(envelope).unwrap();

        assert_eq!(value["status"], "ok");
        assert_eq!(value["payload"], json!({ "ok": true }));
        assert!(value.get("error").is_none());
    }

    #[test]
    fn serializes_error_response_without_payload() {
        let error = ContractError::new(
            crate::error_code::ErrorCode::FilesystemDestinationExists,
            "Destination already exists.",
            ErrorSeverity::Blocking,
            false,
        );
        let envelope: ResponseEnvelope<serde_json::Value> =
            ResponseEnvelope::error(RequestId("req-1".to_owned()), error);
        let value = serde_json::to_value(envelope).unwrap();

        assert_eq!(value["status"], "error");
        assert_eq!(value["error"]["severity"], "blocking");
        assert!(value.get("payload").is_none());
    }

    #[test]
    fn serializes_operation_event() {
        let event = OperationEvent::new(
            OperationId("op-1".to_owned()),
            OperationEventType::Progress,
            42,
            json!({ "status": "running" }),
        );
        let value = serde_json::to_value(event).unwrap();

        assert_eq!(value["contractVersion"], "1.0.0");
        assert_eq!(value["eventType"], "progress");
        assert_eq!(value["sequence"], 42);
    }

    #[test]
    fn response_status_serializes_as_contract_value() {
        assert_eq!(serde_json::to_value(ResponseStatus::Ok).unwrap(), json!("ok"));
    }
}
