// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Request argument that reports its own decode failure.
//!
//! Tauri decodes command arguments before the command body runs, so a bad
//! argument never reaches the body as a typed error. [`IpcRequest`] decodes
//! as `T` but keeps a failure as a `validation.request_invalid`
//! [`ContractError`] for the command to return. Its IPC type is `T`'s, so the
//! generated bindings do not change.

use serde::{Deserialize, Deserializer};

use crate::{ContractError, FieldError};

/// Argument `T`, or the `validation.request_invalid` error for why it failed.
#[derive(Debug)]
pub struct IpcRequest<T>(Result<T, ContractError>);

impl<T> IpcRequest<T> {
    /// # Errors
    ///
    /// Returns `validation.request_invalid` when the argument did not decode.
    pub fn into_inner(self) -> Result<T, ContractError> {
        self.0
    }
}

impl<'de, T: serde::de::DeserializeOwned> Deserialize<'de> for IpcRequest<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(Self(serde_json::from_value::<T>(value).map_err(|e| request_invalid(&e))))
    }
}

impl<T: specta::Type> specta::Type for IpcRequest<T> {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        T::definition(types)
    }
}

/// Builds the error from serde's message. Only the field name and a fixed
/// code leave this function; serde's own text can echo caller input.
fn request_invalid(error: &serde_json::Error) -> ContractError {
    let text = error.to_string();
    let field = text
        .split_once("field `")
        .and_then(|(_, rest)| rest.split_once('`'))
        .map_or("request", |(name, _)| name);
    let (code, message) = if text.starts_with("missing field") {
        ("missing", "Field is required.")
    } else if text.starts_with("unknown field") {
        ("unknown", "Field is not recognised.")
    } else {
        ("invalid", "Field is malformed or out of range.")
    };
    ContractError::request_invalid(vec![FieldError {
        field: field.to_owned(),
        code: code.to_owned(),
        message: message.to_owned(),
    }])
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde_json::json;

    use super::IpcRequest;
    use crate::error_code::ErrorCode;

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Req {
        #[allow(dead_code)]
        group_id: String,
    }

    fn decode(v: serde_json::Value) -> Result<Req, crate::ContractError> {
        serde_json::from_value::<IpcRequest<Req>>(v).expect("never fails").into_inner()
    }

    #[test]
    fn valid_request_passes_through() {
        assert!(decode(json!({ "groupId": "g1" })).is_ok());
    }

    #[test]
    fn missing_field_names_the_field() {
        let e = decode(json!({})).unwrap_err();
        assert_eq!(e.code, ErrorCode::ValidationRequestInvalid);
        assert_eq!(
            (e.field_errors[0].field.as_str(), e.field_errors[0].code.as_str()),
            ("groupId", "missing")
        );
    }

    #[test]
    fn unknown_field_names_the_field() {
        let e = decode(json!({ "groupId": "g1", "extra": 1 })).unwrap_err();
        assert_eq!(
            (e.field_errors[0].field.as_str(), e.field_errors[0].code.as_str()),
            ("extra", "unknown")
        );
    }

    #[test]
    fn wrong_type_is_invalid_and_does_not_echo_input() {
        let e = decode(json!({ "groupId": "SECRET".len() })).unwrap_err();
        assert_eq!(e.code, ErrorCode::ValidationRequestInvalid);
        assert_eq!(e.field_errors[0].code, "invalid");
        assert!(!format!("{e:?}").contains("invalid type"));
    }

    #[test]
    fn non_object_argument_is_request_invalid() {
        let e = decode(json!("nope")).unwrap_err();
        assert_eq!(e.code, ErrorCode::ValidationRequestInvalid);
    }

    #[test]
    fn resource_unavailable_has_no_details() {
        let e = crate::ContractError::resource_unavailable();
        assert_eq!(e.code, ErrorCode::ResourceUnavailable);
        assert_eq!(e.field_errors, vec![]);
        assert_eq!(
            e.details,
            crate::ContractError::new(
                ErrorCode::ResourceUnavailable,
                "",
                crate::ErrorSeverity::Blocking,
                false
            )
            .details
        );
    }

    #[test]
    fn real_group_requests_reject_bad_arguments() {
        use crate::sessions::heterogeneity::relations::{
            MosaicRevisionPageRequest, PanelListRequest,
        };
        let e = serde_json::from_value::<IpcRequest<PanelListRequest>>(json!({ "limit": "x" }))
            .expect("never fails")
            .into_inner()
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::ValidationRequestInvalid);
        assert_eq!(e.field_errors.len(), 1);
        let e = serde_json::from_value::<IpcRequest<MosaicRevisionPageRequest>>(json!(null))
            .expect("never fails")
            .into_inner()
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::ValidationRequestInvalid);
    }
}
