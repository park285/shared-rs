use std::borrow::Cow;
use std::collections::HashSet;

use crate::error::{Invalid, Reason};
use crate::syntax::Syntax;

#[derive(Debug)]
pub struct Parser<'de> {
    pub syntax: Syntax,
    text: &'de str,
    bytes: &'de [u8],
    pos: usize,
    depth: u8,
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

    pub(crate) fn number(&mut self) -> Result<&'de str, Invalid> {
        let start = self.pos;
        self.consume_int()?;
        self.consume_fraction()?;
        self.consume_exponent()?;
        if !is_token_boundary(self.peek()) {
            return Err(self.fail(Reason::Syntax));
        }
        let lexeme = &self.text[start..self.pos];
        if self.syntax.finite_numbers && !lexeme.parse::<f64>().is_ok_and(f64::is_finite) {
            return Err(Invalid::at(start, Reason::NonFiniteNumber));
        }
        Ok(lexeme)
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
        self.pos += 1;
        let start = self.pos;
        loop {
            match self.next()? {
                b'"' => {
                    let text = &self.text[start..self.pos];
                    self.pos += 1;
                    return Ok(Cow::Borrowed(text));
                }
                b'\\' => return self.escaped(start).map(Cow::Owned),
                0x00..=0x1F => return Err(self.fail(Reason::Control)),
                _ => self.pos += 1,
            }
        }
    }

    fn escaped(&mut self, mut start: usize) -> Result<String, Invalid> {
        let mut output = String::new();
        loop {
            match self.next()? {
                b'"' => {
                    output.push_str(&self.text[start..self.pos]);
                    self.pos += 1;
                    return Ok(output);
                }
                b'\\' => {
                    output.push_str(&self.text[start..self.pos]);
                    self.pos += 1;
                    output.push(self.escape()?);
                    start = self.pos;
                }
                0x00..=0x1F => return Err(self.fail(Reason::Control)),
                _ => self.pos += 1,
            }
        }
    }

    fn skip_string(&mut self) -> Result<(), Invalid> {
        self.pos += 1;
        loop {
            match self.next()? {
                b'"' => {
                    self.pos += 1;
                    return Ok(());
                }
                b'\\' => {
                    self.pos += 1;
                    self.escape()?;
                }
                0x00..=0x1F => return Err(self.fail(Reason::Control)),
                _ => self.pos += 1,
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
            b'-' | b'0'..=b'9' => self.number().map(|_| ()),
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
        let mut seen = HashSet::new();
        loop {
            self.skip_member(&mut seen)?;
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

    fn skip_member(&mut self, seen: &mut HashSet<Cow<'de, str>>) -> Result<(), Invalid> {
        self.whitespace();
        if self.peek() != Some(b'"') {
            return Err(self.fail(Reason::Syntax));
        }
        let start = self.pos;
        let key = self.parse_string()?;
        if seen.contains(key.as_ref()) {
            return Err(Invalid::at(start, Reason::DuplicateKey(key.into_owned())));
        }
        seen.insert(key);
        self.expect_colon()?;
        self.skip_value()
    }
}
