use std::borrow::Cow;

use serde::de::value::{BorrowedStrDeserializer, StringDeserializer};
use serde::de::{
    DeserializeSeed, EnumAccess, Error as DeError, MapAccess, SeqAccess as SerdeSeqAccess,
    Unexpected, VariantAccess, Visitor,
};
use serde::{Deserializer as _, forward_to_deserialize_any};

use crate::error::{Invalid, Reason};
use crate::keys::ObjectKeys;
use crate::parser::Parser;
use crate::raw::RAW_JSON_VERIFIED_TOKEN;

enum SeqState {
    Next,
    Pending,
    Done,
}

pub struct SeqAccess<'a, 'de> {
    de: &'a mut Parser<'de>,
    first: bool,
    state: SeqState,
}

impl<'a, 'de> SeqAccess<'a, 'de> {
    pub const fn new(de: &'a mut Parser<'de>) -> Self {
        Self {
            de,
            first: true,
            state: SeqState::Next,
        }
    }

    fn skip_pending(&mut self) -> Result<(), Invalid> {
        if matches!(self.state, SeqState::Pending) {
            self.de.try_value(Parser::skip_value)?;
            self.state = SeqState::Next;
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<(), Invalid> {
        if matches!(self.state, SeqState::Done) {
            return Ok(());
        }
        self.skip_pending()?;
        self.de.expect_end(b']')
    }
}

impl<'de> SerdeSeqAccess<'de> for SeqAccess<'_, 'de> {
    type Error = Invalid;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Invalid> {
        if matches!(self.state, SeqState::Done) {
            return Ok(None);
        }
        self.skip_pending()?;
        if !self.de.has_next(b']', &mut self.first)? {
            self.de.leave();
            self.state = SeqState::Done;
            return Ok(None);
        }
        self.de
            .try_value(|de| seed.deserialize(de))
            .inspect_err(|_| self.state = SeqState::Pending)
            .map(Some)
    }
}

enum MapState {
    Key,
    Value,
    Done,
    Failed(Invalid),
}

pub struct ObjectAccess<'a, 'de> {
    de: &'a mut Parser<'de>,
    seen: ObjectKeys<'de>,
    fields: Option<&'static [&'static str]>,
    first: bool,
    state: MapState,
}

impl<'a, 'de> ObjectAccess<'a, 'de> {
    pub fn new(de: &'a mut Parser<'de>, fields: Option<&'static [&'static str]>) -> Self {
        Self {
            seen: de.take_keys(),
            de,
            fields,
            first: true,
            state: MapState::Key,
        }
    }

    pub fn drain(mut self) -> Result<(), Invalid> {
        while self.prepare_key()?.is_some() {
            self.de.skip_value()?;
        }
        self.de.recycle_keys(self.seen);
        Ok(())
    }

    fn finish_end(&mut self) -> Result<(), Invalid> {
        let end_offset = self.de.position();
        self.de.leave();
        self.state = MapState::Done;
        if !self.de.syntax.require_all_struct_fields {
            return Ok(());
        }
        let Some(fields) = self.fields else {
            return Ok(());
        };
        if let Some(&missing) = fields.iter().find(|&&field| !self.seen.contains(field)) {
            return Err(Invalid::at(end_offset, Reason::MissingField(missing)));
        }
        Ok(())
    }

    fn read_key(&mut self) -> Result<Cow<'de, str>, Invalid> {
        let key = self.de.object_key()?;
        if self.de.syntax.require_all_struct_fields
            && let Some(fields) = self.fields
            && !fields.contains(&key.name.as_ref())
        {
            return Err(Invalid::at(
                key.start,
                Reason::UnknownField(key.name.into_owned()),
            ));
        }
        self.seen.record(key.clone())?;
        self.de.expect_colon()?;
        Ok(key.name)
    }

    fn prepare_key(&mut self) -> Result<Option<Cow<'de, str>>, Invalid> {
        match &self.state {
            MapState::Failed(error) => return Err(error.clone()),
            MapState::Done => return Ok(None),
            MapState::Value => {
                self.de.skip_value()?;
                self.state = MapState::Key;
            }
            MapState::Key => {}
        }
        if !self.de.has_next(b'}', &mut self.first)? {
            return self.finish_end().map(|()| None);
        }
        self.read_key().map(Some)
    }
}

impl<'de> MapAccess<'de> for ObjectAccess<'_, 'de> {
    type Error = Invalid;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Invalid> {
        let Some(key) = self
            .prepare_key()
            .inspect_err(|error| self.state = MapState::Failed(error.clone()))?
        else {
            return Ok(None);
        };
        self.state = MapState::Value;
        deserialize_cow_key(seed, key).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Invalid> {
        let value = self.de.try_value(|de| seed.deserialize(de))?;
        self.state = MapState::Key;
        Ok(value)
    }
}

pub struct UnitEnumAccess<'de> {
    pub variant: Cow<'de, str>,
}

impl<'de> EnumAccess<'de> for UnitEnumAccess<'de> {
    type Error = Invalid;
    type Variant = UnitVariantAccess;

    fn variant_seed<V: DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> Result<(V::Value, Self::Variant), Invalid> {
        let value = deserialize_cow_key(seed, self.variant)?;
        Ok((value, UnitVariantAccess))
    }
}

pub struct UnitVariantAccess;

impl<'de> VariantAccess<'de> for UnitVariantAccess {
    type Error = Invalid;

    fn unit_variant(self) -> Result<(), Invalid> {
        Ok(())
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, _seed: T) -> Result<T::Value, Invalid> {
        Err(Invalid::invalid_type(
            Unexpected::UnitVariant,
            &"newtype variant",
        ))
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, _visitor: V) -> Result<V::Value, Invalid> {
        Err(Invalid::invalid_type(
            Unexpected::UnitVariant,
            &"tuple variant",
        ))
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        _visitor: V,
    ) -> Result<V::Value, Invalid> {
        Err(Invalid::invalid_type(
            Unexpected::UnitVariant,
            &"struct variant",
        ))
    }
}

pub struct MapEnumAccess<'a, 'de> {
    pub de: &'a mut Parser<'de>,
}

impl<'a, 'de> EnumAccess<'de> for MapEnumAccess<'a, 'de> {
    type Error = Invalid;
    type Variant = MapVariantAccess<'a, 'de>;

    fn variant_seed<V: DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> Result<(V::Value, Self::Variant), Invalid> {
        let key = self.de.parse_string()?;
        self.de.expect_colon()?;
        let value = deserialize_cow_key(seed, key)?;
        Ok((value, MapVariantAccess { de: self.de }))
    }
}

pub struct MapVariantAccess<'a, 'de> {
    de: &'a mut Parser<'de>,
}

impl<'de> VariantAccess<'de> for MapVariantAccess<'_, 'de> {
    type Error = Invalid;

    fn unit_variant(self) -> Result<(), Invalid> {
        Err(Invalid::invalid_type(
            Unexpected::NewtypeVariant,
            &"unit variant",
        ))
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Invalid> {
        let value = seed.deserialize(&mut *self.de)?;
        self.de.expect_end(b'}')?;
        Ok(value)
    }

    fn tuple_variant<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, Invalid> {
        let value = self.de.deserialize_tuple(len, visitor)?;
        self.de.expect_end(b'}')?;
        Ok(value)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Invalid> {
        let value = self.de.deserialize_struct("", fields, visitor)?;
        self.de.expect_end(b'}')?;
        Ok(value)
    }
}

pub struct VerifiedRawDeserializer<'de>(pub &'de str);

impl<'de> serde::Deserializer<'de> for VerifiedRawDeserializer<'de> {
    type Error = Invalid;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        visitor.visit_borrowed_str(self.0)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Invalid> {
        if name == RAW_JSON_VERIFIED_TOKEN {
            return visitor.visit_borrowed_str(self.0);
        }
        visitor.visit_newtype_struct(self)
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct seq tuple tuple_struct map struct
        enum identifier ignored_any
    }
}

fn deserialize_cow_key<'de, S: DeserializeSeed<'de>>(
    seed: S,
    key: Cow<'de, str>,
) -> Result<S::Value, Invalid> {
    match key {
        Cow::Borrowed(text) => seed.deserialize(BorrowedStrDeserializer::new(text)),
        Cow::Owned(text) => seed.deserialize(StringDeserializer::new(text)),
    }
}
