use std::fmt;

use serde::Deserialize;
use serde::de::{DeserializeOwned, Error as DeError, Visitor};

use crate::error::Invalid;
use crate::syntax::Syntax;

pub const RAW_JSON_TOKEN: &str = "$jsonv::RawJson";
pub const RAW_JSON_VERIFIED_TOKEN: &str = "$jsonv::RawJsonVerified";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RawJson(Box<str>);

impl RawJson {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_boxed_str(self) -> Box<str> {
        self.0
    }

    pub fn decode<T: DeserializeOwned>(&self, syntax: Syntax) -> Result<T, Invalid> {
        syntax.from_str(&self.0)
    }
}

impl AsRef<str> for RawJson {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for RawJson {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for RawJson {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_newtype_struct(RAW_JSON_TOKEN, RawJsonOuterVisitor)
    }
}

struct RawJsonOuterVisitor;

impl<'de> Visitor<'de> for RawJsonOuterVisitor {
    type Value = RawJson;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a raw JSON value")
    }

    fn visit_newtype_struct<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_newtype_struct(RAW_JSON_VERIFIED_TOKEN, RawJsonVerifiedVisitor)
    }

    fn visit_str<E: DeError>(self, value: &str) -> Result<Self::Value, E> {
        Syntax::STRICT.validate(value).map_err(E::custom)?;
        Ok(RawJson(value.into()))
    }

    fn visit_string<E: DeError>(self, value: String) -> Result<Self::Value, E> {
        Syntax::STRICT.validate(&value).map_err(E::custom)?;
        Ok(RawJson(value.into_boxed_str()))
    }
}

struct RawJsonVerifiedVisitor;

impl<'de> Visitor<'de> for RawJsonVerifiedVisitor {
    type Value = RawJson;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a verified raw JSON slice")
    }

    fn visit_newtype_struct<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_str(RawJsonCheckedStrVisitor)
    }

    fn visit_str<E: DeError>(self, value: &str) -> Result<Self::Value, E> {
        Ok(RawJson(value.into()))
    }
}

struct RawJsonCheckedStrVisitor;

impl Visitor<'_> for RawJsonCheckedStrVisitor {
    type Value = RawJson;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a valid JSON string")
    }

    fn visit_str<E: DeError>(self, value: &str) -> Result<Self::Value, E> {
        Syntax::STRICT.validate(value).map_err(E::custom)?;
        Ok(RawJson(value.into()))
    }

    fn visit_string<E: DeError>(self, value: String) -> Result<Self::Value, E> {
        Syntax::STRICT.validate(&value).map_err(E::custom)?;
        Ok(RawJson(value.into_boxed_str()))
    }
}
