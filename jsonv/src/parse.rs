#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Invalid;

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid JSON")
    }
}

impl std::error::Error for Invalid {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Numbers {
    Finite,
    Unbounded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Syntax {
    pub max_depth: u8,
    pub numbers: Numbers,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scalar<'a> {
    Null,
    Bool(bool),
    String(Cow<'a, str>),
    Number(&'a str),
}

pub type Member<'a, V> = (Cow<'a, str>, V);

pub trait Visit<'a> {
    type Value;

    fn scalar(&mut self, scalar: Scalar<'a>) -> Result<Self::Value, Invalid>;

    fn array(&mut self, items: Vec<Self::Value>) -> Self::Value;

    fn object(&mut self, members: Vec<Member<'a, Self::Value>>) -> Self::Value;
}

impl Syntax {
    pub const SERDE: Self = Self {
        max_depth: 127,
        numbers: Numbers::Finite,
    };

    pub fn validate(self, text: &str) -> Result<(), Invalid> {
        self.read(text, Check)
    }

    pub fn parse<'a, V: Visit<'a>>(
        self,
        text: &'a str,
        visit: &mut V,
    ) -> Result<V::Value, Invalid> {
        self.read(text, Keep(visit))
    }

    fn read<'a, S: Sink<'a>>(self, text: &'a str, sink: S) -> Result<S::Value, Invalid> {
        let mut parser = Parser {
            syntax: self,
            text,
            bytes: text.as_bytes(),
            position: 0,
            depth: 0,
            sink,
        };
        let value = parser.value()?;
        parser.whitespace();
        if parser.position != parser.bytes.len() {
            return Err(Invalid);
        }
        Ok(value)
    }
}

pub fn validate(text: &str) -> Result<(), Invalid> {
    Syntax::SERDE.validate(text)
}

pub fn validate_bytes(bytes: &[u8]) -> Result<&str, Invalid> {
    let text = std::str::from_utf8(bytes).map_err(|_| Invalid)?;
    validate(text)?;
    Ok(text)
}

trait Sink<'a> {
    const KEEP: bool;
    type Value;

    fn scalar(&mut self, scalar: Scalar<'a>) -> Result<Self::Value, Invalid>;

    fn array(&mut self, items: Vec<Self::Value>) -> Self::Value;

    fn object(&mut self, members: Vec<Member<'a, Self::Value>>) -> Self::Value;
}

struct Check;

impl<'a> Sink<'a> for Check {
    const KEEP: bool = false;
    type Value = ();

    fn scalar(&mut self, _: Scalar<'a>) -> Result<(), Invalid> {
        Ok(())
    }

    fn array(&mut self, _: Vec<()>) {}

    fn object(&mut self, _: Vec<Member<'a, ()>>) {}
}

struct Keep<'v, V>(&'v mut V);

impl<'a, V: Visit<'a>> Sink<'a> for Keep<'_, V> {
    const KEEP: bool = true;
    type Value = V::Value;

    fn scalar(&mut self, scalar: Scalar<'a>) -> Result<V::Value, Invalid> {
        self.0.scalar(scalar)
    }

    fn array(&mut self, items: Vec<V::Value>) -> V::Value {
        self.0.array(items)
    }

    fn object(&mut self, members: Vec<Member<'a, V::Value>>) -> V::Value {
        self.0.object(members)
    }
}

struct Parser<'a, S> {
    syntax: Syntax,
    text: &'a str,
    bytes: &'a [u8],
    position: usize,
    depth: u8,
    sink: S,
}

impl<'a, S: Sink<'a>> Parser<'a, S> {
    fn whitespace(&mut self) {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.bytes.get(self.position) {
            self.position += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn literal(&mut self, word: &str, scalar: Scalar<'a>) -> Result<S::Value, Invalid> {
        if !self.bytes[self.position..].starts_with(word.as_bytes()) {
            return Err(Invalid);
        }
        self.position += word.len();
        self.sink.scalar(scalar)
    }

    fn value(&mut self) -> Result<S::Value, Invalid> {
        self.whitespace();
        match self.peek().ok_or(Invalid)? {
            b'n' => self.literal("null", Scalar::Null),
            b't' => self.literal("true", Scalar::Bool(true)),
            b'f' => self.literal("false", Scalar::Bool(false)),
            b'"' => self.text_value(),
            b'-' | b'0'..=b'9' => {
                let lexeme = self.number()?;
                self.sink.scalar(Scalar::Number(lexeme))
            }
            b'[' => self.array(),
            b'{' => self.object(),
            _ => Err(Invalid),
        }
    }

    fn text_value(&mut self) -> Result<S::Value, Invalid> {
        let text = if S::KEEP {
            self.string()?
        } else {
            self.skip_string()?;
            Cow::Borrowed("")
        };
        self.sink.scalar(Scalar::String(text))
    }

    const fn enter(&mut self) -> Result<(), Invalid> {
        self.position += 1;
        if self.depth >= self.syntax.max_depth {
            return Err(Invalid);
        }
        self.depth += 1;
        Ok(())
    }

    fn array(&mut self) -> Result<S::Value, Invalid> {
        self.enter()?;
        let mut items = Vec::new();
        self.whitespace();
        if self.peek() == Some(b']') {
            self.position += 1;
            self.depth -= 1;
            return Ok(self.sink.array(items));
        }
        loop {
            let item = self.value()?;
            if S::KEEP {
                items.push(item);
            }
            self.whitespace();
            match self.peek() {
                Some(b',') => self.position += 1,
                Some(b']') => {
                    self.position += 1;
                    self.depth -= 1;
                    return Ok(self.sink.array(items));
                }
                _ => return Err(Invalid),
            }
        }
    }

    fn object(&mut self) -> Result<S::Value, Invalid> {
        self.enter()?;
        let mut names = HashSet::new();
        let mut members = Vec::new();
        self.whitespace();
        if self.peek() == Some(b'}') {
            self.position += 1;
            self.depth -= 1;
            return Ok(self.sink.object(members));
        }
        loop {
            let name = self.name(&mut names)?;
            let value = self.value()?;
            if let Some(name) = name {
                members.push((name, value));
            }
            self.whitespace();
            match self.peek() {
                Some(b',') => self.position += 1,
                Some(b'}') => {
                    self.position += 1;
                    self.depth -= 1;
                    return Ok(self.sink.object(members));
                }
                _ => return Err(Invalid),
            }
        }
    }

    fn name(&mut self, names: &mut HashSet<Cow<'a, str>>) -> Result<Option<Cow<'a, str>>, Invalid> {
        self.whitespace();
        if self.peek() != Some(b'"') {
            return Err(Invalid);
        }
        let name = self.string()?;
        let kept = S::KEEP.then(|| name.clone());
        if !names.insert(name) {
            return Err(Invalid);
        }
        self.whitespace();
        if self.peek() != Some(b':') {
            return Err(Invalid);
        }
        self.position += 1;
        Ok(kept)
    }

    fn digits(&mut self) -> usize {
        let start = self.position;
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.position += 1;
        }
        self.position - start
    }

    fn number(&mut self) -> Result<&'a str, Invalid> {
        let start = self.position;
        if self.peek() == Some(b'-') {
            self.position += 1;
        }
        match self.peek() {
            Some(b'0') => self.position += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return Err(Invalid),
        }
        if self.peek() == Some(b'.') {
            self.position += 1;
            if self.digits() == 0 {
                return Err(Invalid);
            }
        }
        if let Some(b'e' | b'E') = self.peek() {
            self.position += 1;
            if let Some(b'+' | b'-') = self.peek() {
                self.position += 1;
            }
            if self.digits() == 0 {
                return Err(Invalid);
            }
        }
        let lexeme = &self.text[start..self.position];
        match self.syntax.numbers {
            Numbers::Finite if !lexeme.parse::<f64>().is_ok_and(f64::is_finite) => Err(Invalid),
            _ => Ok(lexeme),
        }
    }

    fn hex4(&mut self) -> Result<u32, Invalid> {
        let digits = self
            .bytes
            .get(self.position..self.position + 4)
            .ok_or(Invalid)?;
        let mut value = 0u32;
        for byte in digits {
            value = value * 16 + char::from(*byte).to_digit(16).ok_or(Invalid)?;
        }
        self.position += 4;
        Ok(value)
    }

    fn escape(&mut self) -> Result<char, Invalid> {
        let byte = self.peek().ok_or(Invalid)?;
        self.position += 1;
        let decoded = match byte {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{08}',
            b'f' => '\u{0C}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => self.unicode_escape()?,
            _ => return Err(Invalid),
        };
        Ok(decoded)
    }

    fn unicode_escape(&mut self) -> Result<char, Invalid> {
        let first = self.hex4()?;
        if (0xDC00..=0xDFFF).contains(&first) {
            return Err(Invalid);
        }
        if !(0xD800..=0xDBFF).contains(&first) {
            return char::from_u32(first).ok_or(Invalid);
        }
        if !self.bytes[self.position..].starts_with(b"\\u") {
            return Err(Invalid);
        }
        self.position += 2;
        let second = self.hex4()?;
        if !(0xDC00..=0xDFFF).contains(&second) {
            return Err(Invalid);
        }
        char::from_u32(0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)).ok_or(Invalid)
    }

    fn string(&mut self) -> Result<Cow<'a, str>, Invalid> {
        self.position += 1;
        let start = self.position;
        loop {
            match self.peek().ok_or(Invalid)? {
                b'"' => {
                    let text = &self.text[start..self.position];
                    self.position += 1;
                    return Ok(Cow::Borrowed(text));
                }
                b'\\' => return self.escaped(start).map(Cow::Owned),
                0x00..=0x1F => return Err(Invalid),
                _ => self.position += 1,
            }
        }
    }

    fn skip_string(&mut self) -> Result<(), Invalid> {
        self.position += 1;
        loop {
            match self.peek().ok_or(Invalid)? {
                b'"' => {
                    self.position += 1;
                    return Ok(());
                }
                b'\\' => {
                    self.position += 1;
                    self.escape()?;
                }
                0x00..=0x1F => return Err(Invalid),
                _ => self.position += 1,
            }
        }
    }

    fn escaped(&mut self, mut start: usize) -> Result<String, Invalid> {
        let mut output = String::new();
        loop {
            let byte = self.peek().ok_or(Invalid)?;
            match byte {
                b'"' => {
                    output.push_str(&self.text[start..self.position]);
                    self.position += 1;
                    return Ok(output);
                }
                b'\\' => {
                    output.push_str(&self.text[start..self.position]);
                    self.position += 1;
                    output.push(self.escape()?);
                    start = self.position;
                }
                0x00..=0x1F => return Err(Invalid),
                _ => self.position += 1,
            }
        }
    }
}
