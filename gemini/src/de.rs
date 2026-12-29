#![allow(
    clippy::redundant_pub_crate,
    reason = "unreachable_pub과 충돌한다: 공개 API 밖 항목은 pub(crate)로 표시한다"
)]

use std::fmt;
use std::marker::PhantomData;

use serde::de::value::MapAccessDeserializer;
use serde::de::{Error as _, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Number;

use crate::DecodeError;

#[derive(Debug)]
pub(crate) struct Object<T>(pub(crate) T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(ObjectVisitor(PhantomData))
    }
}

struct ObjectVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
    type Value = Object<T>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        T::deserialize(MapAccessDeserializer::new(map)).map(Object)
    }
}

pub(crate) fn object<'de, T: Deserialize<'de>>(raw: &'de [u8]) -> Result<Option<T>, DecodeError> {
    serde_json::from_slice::<Option<Object<T>>>(raw)
        .map(|value| value.map(|Object(value)| value))
        .map_err(|error| DecodeError::from_json(&error))
}

pub(crate) fn nullable<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Option::unwrap_or_default)
}

pub(crate) fn int32<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i32, D::Error> {
    optional_int32(deserializer).map(Option::unwrap_or_default)
}

pub(crate) fn optional_int32<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<i32>, D::Error> {
    let Some(number) = Option::<Number>::deserialize(deserializer)? else {
        return Ok(None);
    };
    number
        .as_i64()
        .map_or_else(
            || number.as_f64().and_then(whole_int32),
            |integer| i32::try_from(integer).ok(),
        )
        .map(Some)
        .ok_or_else(|| D::Error::custom(format_args!("{number} is not an int32 token count")))
}

fn whole_int32(value: f64) -> Option<i32> {
    let whole =
        value.fract() == 0.0 && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&value);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "소수부가 없고 i32 범위 안인 값만 변환한다"
    )]
    whole.then_some(value as i32)
}
