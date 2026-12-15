use std::borrow::Cow;
use std::str::FromStr;

use crate::error::{Invalid, Reason};
use crate::keys::{ObjectKey, ObjectKeys};
use crate::syntax::Syntax;

#[derive(Debug)]
pub struct Parser<'de> {
    pub syntax: Syntax,
    text: &'de str,
    bytes: &'de [u8],
    pos: usize,
    depth: u8,
}

pub struct Number<'de> {
    text: &'de str,
    start: usize,
    integer: bool,
    finite_only: bool,
}

impl Number<'_> {
    pub(crate) fn integer<T: FromStr>(&self) -> Option<T> {
        if self.integer {
            self.text.parse().ok()
        } else {
            None
        }
    }

    pub(crate) fn is_negative(&self) -> bool {
        self.text.starts_with('-')
    }

    pub(crate) fn float<T: FromStr + Copy + Into<f64>>(&self) -> Result<T, Invalid> {
        let invalid = || Invalid::at(self.start, Reason::NonFiniteNumber);
        let value = self.text.parse::<T>().map_err(|_| invalid())?;
        if self.finite_only && !value.into().is_finite() {
            return Err(invalid());
        }
        Ok(value)
    }

    pub(crate) fn validate(&self) -> Result<(), Invalid> {
        if self.finite_only && (!self.integer || self.text.len() > f64::MAX_10_EXP as usize) {
            self.float::<f64>()?;
        }
        Ok(())
    }
}

const fn is_string_marker(byte: u8) -> bool {
    byte < b' ' || byte == b'"' || byte == b'\\'
}

fn string_fragment_len(bytes: &[u8]) -> usize {
    let (blocks, tail) = bytes.as_chunks::<{ u16::BITS as usize }>();
    for (index, block) in blocks.iter().enumerate() {
        let mut markers = 0_u16;
        for (offset, &byte) in block.iter().enumerate() {
            markers |= u16::from(is_string_marker(byte)) << offset;
        }
        if markers != 0 {
            return index * block.len() + markers.trailing_zeros() as usize;
        }
    }
    let tail_start = bytes.len() - tail.len();
    tail_start
        + tail
            .iter()
            .position(|&byte| is_string_marker(byte))
            .unwrap_or(tail.len())
}

const fn is_token_boundary(byte: Option<u8>) -> bool {
    matches!(
        byte,
        None | Some(b' ' | b'\t' | b'\n' | b'\r' | b',' | b']' | b'}')
    )
}

impl<'de> Parser<'de> {
    pub(crate) const fn new(syntax: Syntax, text: &'de str) -> Self {
        Self {
            syntax,
            text,
            bytes: text.as_bytes(),
            pos: 0,
            depth: 0,
        }
    }

    pub(crate) const fn position(&self) -> usize {
        self.pos
    }

    pub(crate) const fn advance(&mut self, count: usize) {
        self.pos += count;
    }

    pub(crate) fn whitespace(&mut self) {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.bytes.get(self.pos) {
            self.pos += 1;
        }
    }

    pub(crate) fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    pub(crate) const fn fail(&self, reason: Reason) -> Invalid {
        Invalid::at(self.pos, reason)
    }

    pub(crate) fn next(&self) -> Result<u8, Invalid> {
        self.peek().ok_or_else(|| self.fail(Reason::Syntax))
    }

    pub(crate) const fn enter(&mut self) -> Result<(), Invalid> {
        if self.depth >= self.syntax.max_depth {
            return Err(self.fail(Reason::Depth));
        }
        self.pos += 1;
        self.depth += 1;
        Ok(())
    }

    pub(crate) const fn leave(&mut self) {
        self.pos += 1;
        self.depth -= 1;
    }

    pub(crate) fn finish(&mut self) -> Result<(), Invalid> {
        self.whitespace();
        if self.pos != self.bytes.len() {
            return Err(self.fail(Reason::Trailing));
        }
        Ok(())
    }

    pub(crate) fn consume_literal(&mut self, word: &[u8]) -> Result<(), Invalid> {
        if !self.bytes[self.pos..].starts_with(word) {
            return Err(self.fail(Reason::Syntax));
        }
        self.pos += word.len();
        if !is_token_boundary(self.peek()) {
            return Err(self.fail(Reason::Syntax));
        }
        Ok(())
    }

    pub(crate) fn try_consume_null(&mut self) -> Result<bool, Invalid> {
        self.whitespace();
        if !self.bytes[self.pos..].starts_with(b"null") {
            return Ok(false);
        }
        self.pos += 4;
        if !is_token_boundary(self.peek()) {
            return Err(self.fail(Reason::Syntax));
        }
        Ok(true)
    }

    pub(crate) fn expect_colon(&mut self) -> Result<(), Invalid> {
        self.whitespace();
        if self.peek() != Some(b':') {
            return Err(self.fail(Reason::Syntax));
        }
        self.pos += 1;
        Ok(())
    }

    pub(crate) fn expect_object_end(&mut self) -> Result<(), Invalid> {
        self.whitespace();
        if self.peek() != Some(b'}') {
            return Err(self.fail(Reason::Syntax));
        }
        self.leave();
        Ok(())
    }

    pub(crate) fn expect_seq_end(&mut self) -> Result<(), Invalid> {
        self.whitespace();
        if self.peek() != Some(b']') {
            return Err(self.fail(Reason::Syntax));
        }
        self.leave();
        Ok(())
    }

    fn digits(&mut self) -> usize {
        let start = self.pos;
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.pos += 1;
        }
        self.pos - start
    }

    fn consume_int(&mut self) -> Result<(), Invalid> {
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(self.fail(Reason::Syntax));
                }
            }
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return Err(self.fail(Reason::Syntax)),
        }
        Ok(())
    }

    fn consume_fraction(&mut self) -> Result<(), Invalid> {
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if self.digits() == 0 {
                return Err(self.fail(Reason::Syntax));
            }
        }
        Ok(())
    }

    fn consume_exponent(&mut self) -> Result<(), Invalid> {
        if let Some(b'e' | b'E') = self.peek() {
            self.pos += 1;
            if let Some(b'+' | b'-') = self.peek() {
                self.pos += 1;
            }
            if self.digits() == 0 {
                return Err(self.fail(Reason::Syntax));
            }
        }
        Ok(())
    }

    pub(crate) fn number(&mut self) -> Result<Number<'de>, Invalid> {
        let start = self.pos;
        self.consume_int()?;
        let integer_end = self.pos;
        self.consume_fraction()?;
        self.consume_exponent()?;
        if !is_token_boundary(self.peek()) {
            return Err(self.fail(Reason::Syntax));
        }
        Ok(Number {
            text: &self.text[start..self.pos],
            start,
            integer: integer_end == self.pos,
            finite_only: self.syntax.finite_numbers,
        })
    }

    fn hex4(&mut self, escape_offset: usize) -> Result<u32, Invalid> {
        let invalid = Invalid::at(escape_offset, Reason::Escape);
        let digits = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| invalid.clone())?;
        let mut value = 0u32;
        for byte in digits {
            value = value * 16
                + char::from(*byte)
                    .to_digit(16)
                    .ok_or_else(|| invalid.clone())?;
        }
        self.pos += 4;
        Ok(value)
    }

    fn escape(&mut self) -> Result<char, Invalid> {
        let escape_offset = self.pos - 1;
        let byte = self.next()?;
        self.pos += 1;
        match byte {
            b'"' => Ok('"'),
            b'\\' => Ok('\\'),
            b'/' => Ok('/'),
            b'b' => Ok('\u{08}'),
            b'f' => Ok('\u{0C}'),
            b'n' => Ok('\n'),
            b'r' => Ok('\r'),
            b't' => Ok('\t'),
            b'u' => self.unicode_escape(escape_offset),
            _ => Err(Invalid::at(escape_offset, Reason::Escape)),
        }
    }

    fn unicode_escape(&mut self, escape_offset: usize) -> Result<char, Invalid> {
        let invalid = || Invalid::at(escape_offset, Reason::Escape);
        let first = self.hex4(escape_offset)?;
        if (0xDC00..=0xDFFF).contains(&first) {
            return Err(invalid());
        }
        if !(0xD800..=0xDBFF).contains(&first) {
            return char::from_u32(first).ok_or_else(invalid);
        }
        if !self.bytes[self.pos..].starts_with(b"\\u") {
            return Err(invalid());
        }
        self.pos += 2;
        let second = self.hex4(escape_offset)?;
        if !(0xDC00..=0xDFFF).contains(&second) {
            return Err(invalid());
        }
        let code = 0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00);
        char::from_u32(code).ok_or_else(invalid)
    }

    pub(crate) fn parse_string(&mut self) -> Result<Cow<'de, str>, Invalid> {
        let mut escaped = None;
        let tail = self.scan_string(|text, character| {
            let output = escaped.get_or_insert_with(String::new);
            output.push_str(text);
            output.push(character);
        })?;
        if let Some(mut output) = escaped {
            output.push_str(tail);
            Ok(Cow::Owned(output))
        } else {
            Ok(Cow::Borrowed(tail))
        }
    }

    fn skip_string(&mut self) -> Result<(), Invalid> {
        self.scan_string(|_, _| {}).map(|_| ())
    }

    fn scan_string(&mut self, mut emit: impl FnMut(&'de str, char)) -> Result<&'de str, Invalid> {
        self.pos += 1;
        loop {
            let start = self.pos;
            self.pos += string_fragment_len(&self.bytes[start..]);
            match self.next()? {
                b'"' => {
                    let tail = &self.text[start..self.pos];
                    self.pos += 1;
                    return Ok(tail);
                }
                b'\\' => {
                    let part = &self.text[start..self.pos];
                    self.pos += 1;
                    emit(part, self.escape()?);
                }
                _ => return Err(self.fail(Reason::Control)),
            }
        }
    }

    pub(crate) fn capture_raw(&mut self) -> Result<&'de str, Invalid> {
        self.whitespace();
        let start = self.pos;
        self.skip_value()?;
        Ok(&self.text[start..self.pos])
    }

    pub(crate) fn skip_value(&mut self) -> Result<(), Invalid> {
        self.whitespace();
        match self.next()? {
            b'n' => self.consume_literal(b"null"),
            b't' => self.consume_literal(b"true"),
            b'f' => self.consume_literal(b"false"),
            b'"' => self.skip_string(),
            b'-' | b'0'..=b'9' => self.number()?.validate(),
            b'[' => self.skip_array(),
            b'{' => self.skip_object(),
            _ => Err(self.fail(Reason::Syntax)),
        }
    }

    fn skip_array(&mut self) -> Result<(), Invalid> {
        self.enter()?;
        self.whitespace();
        if self.peek() == Some(b']') {
            self.leave();
            return Ok(());
        }
        loop {
            self.skip_value()?;
            self.whitespace();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.leave();
                    return Ok(());
                }
                _ => return Err(self.fail(Reason::Syntax)),
            }
        }
    }

    fn skip_object(&mut self) -> Result<(), Invalid> {
        self.enter()?;
        self.whitespace();
        if self.peek() == Some(b'}') {
            self.leave();
            return Ok(());
        }
        let mut seen = ObjectKeys::new();
        loop {
            seen.record(self.object_key()?)?;
            self.expect_colon()?;
            self.skip_value()?;
            self.whitespace();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.leave();
                    return Ok(());
                }
                _ => return Err(self.fail(Reason::Syntax)),
            }
        }
    }

    pub(crate) fn object_key(&mut self) -> Result<ObjectKey<'de>, Invalid> {
        self.whitespace();
        if self.peek() != Some(b'"') {
            return Err(self.fail(Reason::Syntax));
        }
        Ok(ObjectKey {
            start: self.pos,
            name: self.parse_string()?,
        })
    }
}
