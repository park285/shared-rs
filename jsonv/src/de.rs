mod access;

use std::borrow::Cow;
use std::str::FromStr;

use serde::de::{Error as DeError, Unexpected, Visitor};

use self::access::{
    MapEnumAccess, ObjectAccess, SeqAccess, UnitEnumAccess, VerifiedRawDeserializer,
};
use crate::error::{Invalid, Reason};
use crate::parser::Parser;
use crate::raw::RAW_JSON_TOKEN;

const fn at_leaf(start: usize, mut err: Invalid) -> Invalid {
    if err.offset == 0 && matches!(err.reason, Reason::Custom(_)) {
        err.offset = start;
    }
    err
}

const fn unexpected_for_byte(byte: u8) -> Option<Unexpected<'static>> {
    match byte {
        b'"' => Some(Unexpected::Other("JSON string")),
        b't' | b'f' => Some(Unexpected::Other("JSON boolean")),
        b'n' => Some(Unexpected::Unit),
        b'[' => Some(Unexpected::Seq),
        b'{' => Some(Unexpected::Map),
        b'-' | b'0'..=b'9' => Some(Unexpected::Other("JSON number")),
        _ => None,
    }
}

impl<'de> Parser<'de> {
    fn invalid_kind(&self, start: usize, byte: u8, expected: &str) -> Invalid {
        unexpected_for_byte(byte).map_or_else(
            || self.fail(Reason::Syntax),
            |unexpected| at_leaf(start, Invalid::invalid_type(unexpected, &expected)),
        )
    }

    fn parse_int<T: FromStr>(&mut self) -> Result<(usize, T), Invalid> {
        self.whitespace();
        let start = self.position();
        let byte = self.next()?;
        if matches!(byte, b'-' | b'0'..=b'9') {
            let lexeme = self.number()?;
            let value = lexeme
                .parse::<T>()
                .map_err(|_| Invalid::at(start, Reason::ExpectedInteger))?;
            return Ok((start, value));
        }
        if unexpected_for_byte(byte).is_some() {
            return Err(Invalid::at(start, Reason::ExpectedInteger));
        }
        Err(self.fail(Reason::Syntax))
    }

    fn parse_f64(&mut self) -> Result<(usize, f64), Invalid> {
        self.whitespace();
        let start = self.position();
        let byte = self.next()?;
        if !matches!(byte, b'-' | b'0'..=b'9') {
            return Err(self.invalid_kind(start, byte, "a float"));
        }
        let lexeme = self.number()?;
        let value = lexeme
            .parse::<f64>()
            .map_err(|_| Invalid::at(start, Reason::NonFiniteNumber))?;
        if self.syntax.finite_numbers && !value.is_finite() {
            return Err(Invalid::at(start, Reason::NonFiniteNumber));
        }
        Ok((start, value))
    }

    fn parse_f32(&mut self) -> Result<(usize, f32), Invalid> {
        self.whitespace();
        let start = self.position();
        let byte = self.next()?;
        if !matches!(byte, b'-' | b'0'..=b'9') {
            return Err(self.invalid_kind(start, byte, "a float"));
        }
        let lexeme = self.number()?;
        let value = lexeme
            .parse::<f32>()
            .map_err(|_| Invalid::at(start, Reason::NonFiniteNumber))?;
        if self.syntax.finite_numbers && !value.is_finite() {
            return Err(Invalid::at(start, Reason::NonFiniteNumber));
        }
        Ok((start, value))
    }

    fn visit_parsed_string<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value, Invalid> {
        let start = self.position();
        match self.parse_string()? {
            Cow::Borrowed(text) => visitor
                .visit_borrowed_str(text)
                .map_err(|err| at_leaf(start, err)),
            Cow::Owned(text) => visitor
                .visit_string(text)
                .map_err(|err| at_leaf(start, err)),
        }
    }

    fn visit_any_number<V: Visitor<'de>>(
        &mut self,
        start: usize,
        visitor: V,
    ) -> Result<V::Value, Invalid> {
        let lexeme = self.number()?;
        if lexeme.contains(['.', 'e', 'E']) {
            let value = lexeme
                .parse::<f64>()
                .map_err(|_| Invalid::at(start, Reason::NonFiniteNumber))?;
            return visitor.visit_f64(value).map_err(|err| at_leaf(start, err));
        }
        if lexeme.starts_with('-') {
            return visit_signed_int(start, lexeme, visitor);
        }
        visit_unsigned_int(start, lexeme, visitor)
    }

    fn visit_map_with_fields<V: Visitor<'de>>(
        &mut self,
        fields: Option<&'static [&'static str]>,
        visitor: V,
    ) -> Result<V::Value, Invalid> {
        self.enter()?;
        let mut access = ObjectAccess::new(self, fields);
        let value = visitor.visit_map(&mut access)?;
        if !access.ended {
            access.drain()?;
        }
        Ok(value)
    }
}

fn visit_signed_int<'de, V: Visitor<'de>>(
    start: usize,
    lexeme: &str,
    visitor: V,
) -> Result<V::Value, Invalid> {
    if let Ok(value) = lexeme.parse::<i64>() {
        return visitor.visit_i64(value).map_err(|err| at_leaf(start, err));
    }
    let value = lexeme
        .parse::<f64>()
        .map_err(|_| Invalid::at(start, Reason::NonFiniteNumber))?;
    visitor.visit_f64(value).map_err(|err| at_leaf(start, err))
}

fn visit_unsigned_int<'de, V: Visitor<'de>>(
    start: usize,
    lexeme: &str,
    visitor: V,
) -> Result<V::Value, Invalid> {
    if let Ok(value) = lexeme.parse::<u64>() {
        return visitor.visit_u64(value).map_err(|err| at_leaf(start, err));
    }
    let value = lexeme
        .parse::<f64>()
        .map_err(|_| Invalid::at(start, Reason::NonFiniteNumber))?;
    visitor.visit_f64(value).map_err(|err| at_leaf(start, err))
}

impl<'de> serde::Deserializer<'de> for &mut Parser<'de> {
    type Error = Invalid;

    fn is_human_readable(&self) -> bool {
        true
    }

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        self.whitespace();
        let start = self.position();
        match self.next()? {
            b'n' => {
                self.consume_literal(b"null")?;
                visitor.visit_unit().map_err(|err| at_leaf(start, err))
            }
            b't' => {
                self.consume_literal(b"true")?;
                visitor.visit_bool(true).map_err(|err| at_leaf(start, err))
            }
            b'f' => {
                self.consume_literal(b"false")?;
                visitor.visit_bool(false).map_err(|err| at_leaf(start, err))
            }
            b'"' => self.visit_parsed_string(visitor),
            b'-' | b'0'..=b'9' => self.visit_any_number(start, visitor),
            b'[' => self.deserialize_seq(visitor),
            b'{' => self.deserialize_map(visitor),
            _ => Err(self.fail(Reason::Syntax)),
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        self.whitespace();
        let start = self.position();
        match self.next()? {
            b't' => {
                self.consume_literal(b"true")?;
                visitor.visit_bool(true).map_err(|err| at_leaf(start, err))
            }
            b'f' => {
                self.consume_literal(b"false")?;
                visitor.visit_bool(false).map_err(|err| at_leaf(start, err))
            }
            byte => Err(self.invalid_kind(start, byte, "a boolean")),
        }
    }

    fn deserialize_i8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        let (start, value) = self.parse_int::<i8>()?;
        visitor.visit_i8(value).map_err(|err| at_leaf(start, err))
    }

    fn deserialize_i16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        let (start, value) = self.parse_int::<i16>()?;
        visitor.visit_i16(value).map_err(|err| at_leaf(start, err))
    }

    fn deserialize_i32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        let (start, value) = self.parse_int::<i32>()?;
        visitor.visit_i32(value).map_err(|err| at_leaf(start, err))
    }

    fn deserialize_i64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        let (start, value) = self.parse_int::<i64>()?;
        visitor.visit_i64(value).map_err(|err| at_leaf(start, err))
    }

    fn deserialize_i128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        let (start, value) = self.parse_int::<i128>()?;
        visitor.visit_i128(value).map_err(|err| at_leaf(start, err))
    }

    fn deserialize_u8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        let (start, value) = self.parse_int::<u8>()?;
        visitor.visit_u8(value).map_err(|err| at_leaf(start, err))
    }

    fn deserialize_u16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        let (start, value) = self.parse_int::<u16>()?;
        visitor.visit_u16(value).map_err(|err| at_leaf(start, err))
    }

    fn deserialize_u32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        let (start, value) = self.parse_int::<u32>()?;
        visitor.visit_u32(value).map_err(|err| at_leaf(start, err))
    }

    fn deserialize_u64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        let (start, value) = self.parse_int::<u64>()?;
        visitor.visit_u64(value).map_err(|err| at_leaf(start, err))
    }

    fn deserialize_u128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        let (start, value) = self.parse_int::<u128>()?;
        visitor.visit_u128(value).map_err(|err| at_leaf(start, err))
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        let (start, value) = self.parse_f32()?;
        visitor.visit_f32(value).map_err(|err| at_leaf(start, err))
    }

    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        let (start, value) = self.parse_f64()?;
        visitor.visit_f64(value).map_err(|err| at_leaf(start, err))
    }

    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        self.whitespace();
        let start = self.position();
        let byte = self.next()?;
        if byte != b'"' {
            return Err(self.invalid_kind(start, byte, "a character"));
        }
        let text = self.parse_string()?;
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(ch), None) => visitor.visit_char(ch).map_err(|err| at_leaf(start, err)),
            _ => Err(at_leaf(
                start,
                Invalid::invalid_value(Unexpected::Str(&text), &"a single character"),
            )),
        }
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        self.whitespace();
        let start = self.position();
        let byte = self.next()?;
        if byte != b'"' {
            return Err(self.invalid_kind(start, byte, "a string"));
        }
        self.visit_parsed_string(visitor)
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        self.deserialize_str(visitor)
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        self.whitespace();
        let start = self.position();
        match self.next()? {
            b'[' => self.deserialize_seq(visitor),
            b'"' => match self.parse_string()? {
                Cow::Borrowed(text) => visitor
                    .visit_borrowed_bytes(text.as_bytes())
                    .map_err(|err| at_leaf(start, err)),
                Cow::Owned(text) => visitor
                    .visit_byte_buf(text.into_bytes())
                    .map_err(|err| at_leaf(start, err)),
            },
            byte => Err(self.invalid_kind(start, byte, "bytes")),
        }
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        self.deserialize_bytes(visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        if self.try_consume_null()? {
            return visitor.visit_none();
        }
        visitor.visit_some(self)
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        self.whitespace();
        let start = self.position();
        let byte = self.next()?;
        if byte != b'n' {
            return Err(self.invalid_kind(start, byte, "null"));
        }
        self.consume_literal(b"null")?;
        visitor.visit_unit().map_err(|err| at_leaf(start, err))
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Invalid> {
        self.deserialize_unit(visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Invalid> {
        if name == RAW_JSON_TOKEN {
            let raw = self.capture_raw()?;
            return visitor.visit_newtype_struct(VerifiedRawDeserializer(raw));
        }
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        self.whitespace();
        let start = self.position();
        let byte = self.next()?;
        if byte != b'[' {
            return Err(self.invalid_kind(start, byte, "a sequence"));
        }
        self.enter()?;
        let mut access = SeqAccess::new(self);
        let value = visitor.visit_seq(&mut access)?;
        if !access.ended {
            self.expect_seq_end()?;
        }
        Ok(value)
    }

    fn deserialize_tuple<V: Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Invalid> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Invalid> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        self.whitespace();
        let start = self.position();
        let byte = self.next()?;
        if byte != b'{' {
            return Err(self.invalid_kind(start, byte, "a map"));
        }
        self.visit_map_with_fields(None, visitor)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Invalid> {
        self.whitespace();
        let start = self.position();
        let byte = self.next()?;
        if byte == b'{' {
            return self.visit_map_with_fields(Some(fields), visitor);
        }
        if unexpected_for_byte(byte).is_some() {
            return Err(Invalid::at(start, Reason::ExpectedObjectForStruct));
        }
        Err(self.fail(Reason::Syntax))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Invalid> {
        self.whitespace();
        let start = self.position();
        match self.next()? {
            b'"' => {
                let variant = self.parse_string()?;
                visitor.visit_enum(UnitEnumAccess { variant })
            }
            b'{' => {
                self.enter()?;
                self.whitespace();
                if self.peek() != Some(b'"') {
                    return Err(self.fail(Reason::Syntax));
                }
                visitor.visit_enum(MapEnumAccess { de: self })
            }
            byte => Err(self.invalid_kind(start, byte, "an enum")),
        }
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        self.deserialize_str(visitor)
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Invalid> {
        self.skip_value()?;
        visitor.visit_unit()
    }
}
