// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `IpcRequest` over the real 062 group read requests (astro_plan-2jl4d):
//! each failure names the field it happened at, a request must be an object,
//! and both new errors decode as the spec's `PortableContractError`.

use contracts_core::error_code::ErrorCode;
use contracts_core::ipc_request::IpcRequest;
use contracts_core::sessions::heterogeneity::relations::{
    MosaicRevisionPageRequest, PanelGroupQueryRequest, PanelListRequest,
};
use contracts_core::sessions::heterogeneity::shared::{PortableContractError, SafeErrorDetails};
use contracts_core::ContractError;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

fn refusal<T: DeserializeOwned + std::fmt::Debug>(args: Value) -> ContractError {
    serde_json::from_value::<IpcRequest<T>>(args)
        .expect("IpcRequest never fails to decode")
        .into_inner()
        .expect_err("request should be refused")
}

/// The one `(field, code)` the refusal names, after checking its code.
fn named<T: DeserializeOwned + std::fmt::Debug>(args: Value) -> (String, String) {
    let e = refusal::<T>(args);
    assert_eq!(e.code, ErrorCode::ValidationRequestInvalid, "{e:?}");
    assert_eq!(e.field_errors.len(), 1, "{e:?}");
    (e.field_errors[0].field.clone(), e.field_errors[0].code.clone())
}

/// A valid canonical id.
const ID: &str = "00000000-0000-7000-8000-000000000000";

fn pair(field: &str, code: &str) -> (String, String) {
    (field.to_owned(), code.to_owned())
}

#[test]
fn page_limit_out_of_range_names_page_limit() {
    let args = json!({ "page": { "limit": 501 } });
    assert_eq!(named::<PanelListRequest>(args), pair("page.limit", "page_limit_out_of_range"));
}

#[test]
fn page_limit_of_wrong_type_names_page_limit() {
    let args = json!({ "page": { "limit": false } });
    assert_eq!(named::<PanelListRequest>(args), pair("page.limit", "invalid"));
}

#[test]
fn missing_nested_field_names_its_path() {
    let args = json!({ "mosaicId": ID, "revisionId": ID });
    assert_eq!(named::<MosaicRevisionPageRequest>(args), pair("page", "missing"));
}

#[test]
fn invalid_id_names_the_id_field() {
    let args = json!({ "panelGroupId": "" });
    assert_eq!(named::<PanelGroupQueryRequest>(args).0, "panelGroupId");
}

#[test]
fn positional_array_is_refused() {
    // serde's derive accepts this as `PanelListRequest`'s sequence form.
    let args = json!([null, null, true, {}]);
    assert_eq!(named::<PanelListRequest>(args), pair("request", "invalid"));
}

#[test]
fn positional_array_for_a_nested_struct_is_refused() {
    let args = json!({ "page": [null, 10] });
    assert_eq!(named::<PanelListRequest>(args), pair("page", "invalid"));
}

#[test]
fn null_request_is_missing() {
    assert_eq!(named::<PanelListRequest>(Value::Null), pair("request", "missing"));
}

#[test]
fn valid_request_decodes() {
    let args = json!({ "page": { "limit": 500 } });
    let decoded = serde_json::from_value::<IpcRequest<PanelListRequest>>(args)
        .expect("never fails")
        .into_inner()
        .expect("valid");
    assert_eq!(decoded.page.limit, 500);
    assert!(decoded.active_only);
}

#[test]
fn request_invalid_decodes_as_portable_field_errors() {
    let e = refusal::<PanelListRequest>(json!({ "page": { "limit": 501 } }));
    let wire = serde_json::to_value(&e).expect("serialize");
    let portable: PortableContractError =
        serde_json::from_value(wire.clone()).unwrap_or_else(|err| panic!("{err}: {wire}"));
    assert_eq!(portable.code.to_string_lossy(), "validation.request_invalid");
    let Some(SafeErrorDetails::FieldErrors { fields }) = portable.details else {
        panic!("no field_errors details: {wire}");
    };
    let fields = serde_json::to_value(fields).expect("serialize fields");
    assert_eq!(fields, json!([{ "field": "page.limit", "reasonCode": "page_limit_out_of_range" }]));
    assert_eq!(wire["fieldErrors"][0]["field"], "page.limit", "desktop field kept: {wire}");
}

#[test]
fn resource_unavailable_decodes_as_portable_without_details() {
    let wire = serde_json::to_value(ContractError::resource_unavailable()).expect("serialize");
    let portable: PortableContractError =
        serde_json::from_value(wire.clone()).unwrap_or_else(|err| panic!("{err}: {wire}"));
    assert_eq!(portable, PortableContractError::resource_unavailable());
}

trait Lossy {
    fn to_string_lossy(&self) -> String;
}

impl<T: serde::Serialize> Lossy for T {
    fn to_string_lossy(&self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()
    }
}
