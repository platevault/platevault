// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A Result's Kind as the client sends it (RES-FR-01, J26 S5): every named
//! dropdown Kind decodes, and an unknown tag is a typed `InvalidInput`
//! refusal, never an untyped argument error.

use platevault_model::{LibraryError, OutputKind, OutputKindArg};
use serde_json::json;

fn decode(value: serde_json::Value) -> Result<OutputKind, LibraryError> {
    serde_json::from_value::<OutputKindArg>(value).expect("any JSON is an argument").decode()
}

#[test]
fn every_dropdown_kind_decodes() {
    for (tag, kind) in [
        ("final_image", OutputKind::FinalImage),
        ("linear_integration", OutputKind::LinearIntegration),
        ("channel_product", OutputKind::ChannelProduct),
        ("mosaic_panel", OutputKind::MosaicPanel),
        ("assembled_mosaic", OutputKind::AssembledMosaic),
    ] {
        assert_eq!(decode(json!({ "kind": tag })).unwrap(), kind, "{tag}");
    }
    assert_eq!(
        decode(json!({ "kind": "other", "label": "Starless" })).unwrap(),
        OutputKind::Other { label: "Starless".into() }
    );
}

#[test]
fn an_unknown_kind_is_a_typed_refusal() {
    for value in [json!({ "kind": "bogus" }), json!("final_image"), json!({ "kind": "other" })] {
        match decode(value.clone()) {
            Err(LibraryError::InvalidInput(message)) => {
                assert!(message.contains("kind"), "{value}: {message}");
            }
            other => panic!("{value}: {other:?}"),
        }
    }
}
