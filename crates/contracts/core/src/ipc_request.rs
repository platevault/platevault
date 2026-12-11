// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Request argument that reports its own decode failure.
//!
//! Tauri decodes command arguments before the command body runs, so a bad
//! argument never reaches the body as a typed error. [`IpcRequest`] decodes
//! as `T` but keeps a failure as a `validation.request_invalid`
//! [`ContractError`] for the command to return.
//!
//! The request must be a JSON object. It is decoded by a deserializer over
//! the JSON value that records where a failure happened and what kind it was,
//! so the reported field comes from the decode path and the domain
//! validation, never from error text.

use std::cell::RefCell;
use std::fmt;
use std::marker::PhantomData;

use serde::de::{
    self, DeserializeOwned, DeserializeSeed, EnumAccess, IntoDeserializer, MapAccess, SeqAccess,
    VariantAccess, Visitor,
};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

use crate::sessions::heterogeneity::shared::ValidationError;
use crate::{ContractError, FieldError};

/// The field a request-level failure names.
const REQUEST: &str = "request";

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

    /// The argument was absent or `null`.
    #[must_use]
    pub fn missing() -> Self {
        Self(Err(field_error(REQUEST.to_owned(), "missing")))
    }

    /// The argument was present but not a JSON object, such as an array or
    /// a raw byte body.
    #[must_use]
    pub fn not_an_object() -> Self {
        Self(Err(field_error(REQUEST.to_owned(), "invalid")))
    }
}

impl<T: DeserializeOwned> IpcRequest<T> {
    /// Decodes `value` as `T`, keeping the failure.
    #[must_use]
    pub fn decode(value: Value) -> Self {
        if !value.is_object() {
            return Self::not_an_object();
        }
        NOTED.with(|noted| noted.borrow_mut().take());
        Self(
            T::deserialize(Node { value, path: String::new() }).map_err(DecodeError::into_contract),
        )
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for IpcRequest<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Arg<T>(PhantomData<T>);

        impl<'de, T: DeserializeOwned> Visitor<'de> for Arg<T> {
            type Value = IpcRequest<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a request object")
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(IpcRequest::missing())
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(IpcRequest::missing())
            }

            fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
                Ok(IpcRequest::decode(Value::deserialize(d)?))
            }
        }

        // `deserialize_option` lets Tauri hand over a missing argument key as
        // `None` instead of refusing the call before the command runs.
        deserializer.deserialize_option(Arg(PhantomData))
    }
}

thread_local! {
    /// The domain validation failure raised just before `custom` is called.
    static NOTED: RefCell<Option<ValidationError>> = const { RefCell::new(None) };
}

/// `E::custom(error)`, keeping `error`'s field and reason for [`IpcRequest`],
/// which reports them instead of the text. Domain `Deserialize` impls call it
/// for every [`ValidationError`].
pub(crate) fn validation_failed<E: de::Error>(error: ValidationError) -> E {
    NOTED.with(|noted| *noted.borrow_mut() = Some(error.clone()));
    E::custom(error)
}

fn field_error(field: String, code: &str) -> ContractError {
    let message = match code {
        "missing" => "Field is required.",
        "unknown" => "Field is not recognised.",
        _ => "Field is malformed or out of range.",
    };
    ContractError::request_invalid(vec![FieldError {
        field,
        code: code.to_owned(),
        message: message.to_owned(),
    }])
}

fn join(path: &str, segment: &str) -> String {
    if path.is_empty() {
        segment.to_owned()
    } else {
        format!("{path}.{segment}")
    }
}

/// A caller-sent key echoed as a field name only when it is a plain
/// identifier; anything else is reported as its parent.
fn plain_key(key: &str) -> bool {
    (1..=64).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[derive(Debug)]
enum Kind {
    Missing(&'static str),
    Unknown(String),
    Invalid,
    Domain(ValidationError),
}

/// A decode failure: what went wrong and the path of the value it surfaced
/// at. Its text is fixed, so no caller input leaves through it.
#[derive(Debug)]
pub struct DecodeError {
    kind: Kind,
    path: Option<String>,
}

impl DecodeError {
    const fn new(kind: Kind) -> Self {
        Self { kind, path: None }
    }

    /// Records `path` unless a deeper value already did.
    fn at(mut self, path: &str) -> Self {
        if self.path.is_none() {
            self.path = Some(path.to_owned());
        }
        self
    }

    fn into_contract(self) -> ContractError {
        let path = self.path.unwrap_or_default();
        let (field, code) = match self.kind {
            Kind::Missing(name) => (join(&path, name), "missing"),
            Kind::Unknown(name) if plain_key(&name) => (join(&path, &name), "unknown"),
            Kind::Unknown(_) => (path, "unknown"),
            Kind::Invalid => (path, "invalid"),
            Kind::Domain(error) => return domain_error(&path, &error),
        };
        let field = if field.is_empty() { REQUEST.to_owned() } else { field };
        field_error(field, code)
    }
}

/// The field a domain failure names. A validator names its field relative to
/// the value it checks the parent of (`PageRequest` names `page.limit`), or
/// names the scalar kind it checks (`id`); the first is placed under the
/// parent of the path it surfaced at, the second is replaced by that path.
fn domain_error(path: &str, error: &ValidationError) -> ContractError {
    let (parent, last) = path.rsplit_once('.').unwrap_or(("", path));
    let named = error.field;
    let field = if path.is_empty() {
        named.to_owned()
    } else if named == last || named.starts_with(&format!("{last}.")) {
        join(parent, named)
    } else {
        path.to_owned()
    };
    field_error(field, error.reason_code)
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("request is invalid")
    }
}

impl std::error::Error for DecodeError {}

impl de::Error for DecodeError {
    fn custom<T: fmt::Display>(_msg: T) -> Self {
        let noted = NOTED.with(|noted| noted.borrow_mut().take());
        Self::new(noted.map_or(Kind::Invalid, Kind::Domain))
    }

    fn invalid_type(_: de::Unexpected<'_>, _: &dyn de::Expected) -> Self {
        Self::new(Kind::Invalid)
    }

    fn invalid_value(_: de::Unexpected<'_>, _: &dyn de::Expected) -> Self {
        Self::new(Kind::Invalid)
    }

    fn invalid_length(_: usize, _: &dyn de::Expected) -> Self {
        Self::new(Kind::Invalid)
    }

    fn unknown_variant(_: &str, _: &'static [&'static str]) -> Self {
        Self::new(Kind::Invalid)
    }

    fn unknown_field(field: &str, _: &'static [&'static str]) -> Self {
        Self::new(Kind::Unknown(field.to_owned()))
    }

    fn missing_field(field: &'static str) -> Self {
        Self::new(Kind::Missing(field))
    }

    fn duplicate_field(_: &'static str) -> Self {
        Self::new(Kind::Invalid)
    }
}

/// A JSON value and its path from the request root.
struct Node {
    value: Value,
    path: String,
}

impl Node {
    fn visit<'de, V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DecodeError> {
        let Self { value, path } = self;
        let result = match value {
            Value::Null => visitor.visit_unit(),
            Value::Bool(b) => visitor.visit_bool(b),
            Value::Number(n) => {
                if let Some(u) = n.as_u64() {
                    visitor.visit_u64(u)
                } else if let Some(i) = n.as_i64() {
                    visitor.visit_i64(i)
                } else {
                    visitor.visit_f64(n.as_f64().unwrap_or(f64::NAN))
                }
            }
            Value::String(s) => visitor.visit_string(s),
            Value::Array(items) => {
                visitor.visit_seq(Seq { items: items.into_iter().enumerate(), path: path.clone() })
            }
            Value::Object(map) => visitor.visit_map(Entries::new(map, path.clone())),
        };
        result.map_err(|e| e.at(&path))
    }
}

impl<'de> Deserializer<'de> for Node {
    type Error = DecodeError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DecodeError> {
        self.visit(visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DecodeError> {
        if self.value.is_null() {
            visitor.visit_none::<DecodeError>().map_err(|e| e.at(&self.path))
        } else {
            let path = self.path.clone();
            visitor.visit_some(self).map_err(|e| e.at(&path))
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, DecodeError> {
        let path = self.path.clone();
        visitor.visit_newtype_struct(self).map_err(|e| e.at(&path))
    }

    /// Structs are objects on the wire; the sequence form serde would also
    /// accept is refused.
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, DecodeError> {
        if self.value.is_object() {
            self.visit(visitor)
        } else {
            Err(DecodeError::new(Kind::Invalid).at(&self.path))
        }
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, DecodeError> {
        let Self { value, path } = self;
        let result = match value {
            Value::String(s) => visitor.visit_enum(s.into_deserializer()),
            Value::Object(map) if map.len() == 1 => {
                let (variant, value) = map.into_iter().next().expect("one entry");
                let path = join(&path, &variant);
                visitor.visit_enum(Variant { variant, node: Self { value, path } })
            }
            _ => Err(DecodeError::new(Kind::Invalid)),
        };
        result.map_err(|e| e.at(&path))
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map identifier ignored_any
    }
}

struct Seq {
    items: std::iter::Enumerate<std::vec::IntoIter<Value>>,
    path: String,
}

impl<'de> SeqAccess<'de> for Seq {
    type Error = DecodeError;

    fn next_element_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, DecodeError> {
        self.items
            .next()
            .map(|(i, value)| {
                let path = format!("{}[{i}]", self.path);
                seed.deserialize(Node { value, path: path.clone() }).map_err(|e| e.at(&path))
            })
            .transpose()
    }
}

struct Entries {
    iter: serde_json::map::IntoIter,
    pending: Option<Node>,
    path: String,
}

impl Entries {
    fn new(map: Map<String, Value>, path: String) -> Self {
        Self { iter: map.into_iter(), pending: None, path }
    }
}

impl<'de> MapAccess<'de> for Entries {
    type Error = DecodeError;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, DecodeError> {
        let Some((key, value)) = self.iter.next() else {
            return Ok(None);
        };
        self.pending = Some(Node { value, path: join(&self.path, &key) });
        seed.deserialize(key.into_deserializer()).map(Some)
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<S::Value, DecodeError> {
        let node = self.pending.take().ok_or_else(|| DecodeError::new(Kind::Invalid))?;
        let path = node.path.clone();
        // A value's own `Deserialize` (a validated id, `PageRequest`) can
        // fail after the node returned; it still failed at this path.
        seed.deserialize(node).map_err(|e| e.at(&path))
    }
}

struct Variant {
    variant: String,
    node: Node,
}

impl<'de> EnumAccess<'de> for Variant {
    type Error = DecodeError;
    type Variant = Node;

    fn variant_seed<S: DeserializeSeed<'de>>(
        self,
        seed: S,
    ) -> Result<(S::Value, Node), DecodeError> {
        let variant = seed.deserialize(self.variant.into_deserializer())?;
        Ok((variant, self.node))
    }
}

impl<'de> VariantAccess<'de> for Node {
    type Error = DecodeError;

    fn unit_variant(self) -> Result<(), DecodeError> {
        <()>::deserialize(self)
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(
        self,
        seed: S,
    ) -> Result<S::Value, DecodeError> {
        let path = self.path.clone();
        seed.deserialize(self).map_err(|e| e.at(&path))
    }

    fn tuple_variant<V: Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, DecodeError> {
        self.visit(visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, DecodeError> {
        self.deserialize_struct("", fields, visitor)
    }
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

    fn field(e: &crate::ContractError) -> (&str, &str) {
        (e.field_errors[0].field.as_str(), e.field_errors[0].code.as_str())
    }

    #[test]
    fn valid_request_passes_through() {
        assert!(decode(json!({ "groupId": "g1" })).is_ok());
    }

    #[test]
    fn missing_field_names_the_field() {
        let e = decode(json!({})).unwrap_err();
        assert_eq!(e.code, ErrorCode::ValidationRequestInvalid);
        assert_eq!(field(&e), ("groupId", "missing"));
    }

    #[test]
    fn unknown_field_names_the_field() {
        let e = decode(json!({ "groupId": "g1", "extra": 1 })).unwrap_err();
        assert_eq!(field(&e), ("extra", "unknown"));
    }

    #[test]
    fn unknown_key_that_is_not_an_identifier_is_not_echoed() {
        let e = decode(json!({ "groupId": "g1", "<script>": 1 })).unwrap_err();
        assert_eq!(field(&e), ("request", "unknown"));
    }

    #[test]
    fn wrong_type_names_the_field() {
        let e = decode(json!({ "groupId": 7 })).unwrap_err();
        assert_eq!(field(&e), ("groupId", "invalid"));
    }
}
