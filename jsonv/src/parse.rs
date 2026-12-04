use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;

use super::value::{Member, Number, Object, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Invalid;

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid JSON")
    }
}

impl std::error::Error for Invalid {}

const MAX_DEPTH: usize = 128;

pub fn decode_text(raw: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(raw).ok()?;
    Some(text.trim_prefix('\u{FEFF}'))
}

pub fn parse(text: &str) -> Result<Value, Invalid> {
    parse_numbers(text, |lexeme| {
        if !lexeme.is_integer() && lexeme.float().is_infinite() {
            return Err(Invalid);
        }
        Ok(Value::Number(lexeme))
    })
}

pub fn parse_numbers(
    text: &str,
    number: impl FnMut(Number) -> Result<Value, Invalid>,
) -> Result<Value, Invalid> {
    run(text, Tree(number))
}

pub fn validate(text: &str) -> Result<(), Invalid> {
    run(text, Check)
}

fn run<'a, S: Sink<'a>>(text: &'a str, sink: S) -> Result<S::Value, Invalid> {
    let mut parser = Parser {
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

enum Scalar<'a> {
    Null,
    Bool(bool),
    String(Cow<'a, str>),
    Number(&'a str),
}

trait Sink<'a> {
    type Value;
    type Items: Default;
    type Members: Default;

    fn scalar(&mut self, scalar: Scalar<'a>) -> Result<Self::Value, Invalid>;
    fn item(items: &mut Self::Items, value: Self::Value);
    fn member(members: &mut Self::Members, name: Cow<'a, str>, value: Self::Value);
    fn array(items: Self::Items) -> Self::Value;
    fn object(members: Self::Members) -> Self::Value;
}

struct Tree<F>(F);

impl<'a, F: FnMut(Number) -> Result<Value, Invalid>> Sink<'a> for Tree<F> {
    type Value = Value;
    type Items = Vec<Value>;
    type Members = Vec<Member>;

    fn scalar(&mut self, scalar: Scalar<'a>) -> Result<Value, Invalid> {
        match scalar {
            Scalar::Null => Ok(Value::Null),
            Scalar::Bool(flag) => Ok(Value::Bool(flag)),
            Scalar::String(text) => Ok(Value::String(text.into_owned())),
            Scalar::Number(lexeme) => (self.0)(Number::new(lexeme)),
        }
    }

    fn item(items: &mut Vec<Value>, value: Value) {
        items.push(value);
    }

    fn member(members: &mut Vec<Member>, name: Cow<'a, str>, value: Value) {
        members.push(Member {
            name: name.into_owned(),
            value,
        });
    }

    fn array(items: Vec<Value>) -> Value {
        Value::Array(items)
    }

    fn object(members: Vec<Member>) -> Value {
        Value::Object(Object::from_parsed(members))
    }
}

struct Check;

impl<'a> Sink<'a> for Check {
    type Value = ();
    type Items = ();
    type Members = ();

    fn scalar(&mut self, _: Scalar<'a>) -> Result<(), Invalid> {
        Ok(())
    }

    fn item((): &mut (), (): ()) {}

    fn member((): &mut (), _: Cow<'a, str>, (): ()) {}

    fn array((): ()) {}

    fn object((): ()) {}
}

struct Parser<'a, S> {
    text: &'a str,
    bytes: &'a [u8],
    position: usize,
    depth: usize,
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
        if self.bytes[self.position..].starts_with(word.as_bytes()) {
            self.position += word.len();
            self.sink.scalar(scalar)
        } else {
            Err(Invalid)
        }
    }

    fn value(&mut self) -> Result<S::Value, Invalid> {
        self.whitespace();
        match self.peek().ok_or(Invalid)? {
            b'n' => self.literal("null", Scalar::Null),
            b't' => self.literal("true", Scalar::Bool(true)),
            b'f' => self.literal("false", Scalar::Bool(false)),
            b'"' => {
                let text = self.string()?;
                self.sink.scalar(Scalar::String(text))
            }
            b'-' | b'0'..=b'9' => {
                let lexeme = self.number_lexeme()?;
                self.sink.scalar(Scalar::Number(lexeme))
            }
            b'[' => self.array(),
            b'{' => self.object(),
            _ => Err(Invalid),
        }
    }

    const fn enter(&mut self) -> Result<(), Invalid> {
        self.position += 1;
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            Err(Invalid)
        } else {
            Ok(())
        }
    }

    fn array(&mut self) -> Result<S::Value, Invalid> {
        self.enter()?;
        let mut items = S::Items::default();
        self.whitespace();
        if self.peek() == Some(b']') {
            self.position += 1;
            self.depth -= 1;
            return Ok(S::array(items));
        }
        loop {
            let value = self.value()?;
            S::item(&mut items, value);
            self.whitespace();
            match self.peek() {
                Some(b',') => self.position += 1,
                Some(b']') => {
                    self.position += 1;
                    self.depth -= 1;
                    return Ok(S::array(items));
                }
                _ => return Err(Invalid),
            }
        }
    }

    fn object(&mut self) -> Result<S::Value, Invalid> {
        self.enter()?;
        let mut members = S::Members::default();
        let mut names = HashSet::new();
        self.whitespace();
        if self.peek() == Some(b'}') {
            self.position += 1;
            self.depth -= 1;
            return Ok(S::object(members));
        }
        loop {
            self.whitespace();
            if self.peek() != Some(b'"') {
                return Err(Invalid);
            }
            let name = self.string()?;
            if !names.insert(name.clone()) {
                return Err(Invalid);
            }
            self.whitespace();
            if self.peek() != Some(b':') {
                return Err(Invalid);
            }
            self.position += 1;
            let value = self.value()?;
            S::member(&mut members, name, value);
            self.whitespace();
            match self.peek() {
                Some(b',') => self.position += 1,
                Some(b'}') => {
                    self.position += 1;
                    self.depth -= 1;
                    return Ok(S::object(members));
                }
                _ => return Err(Invalid),
            }
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.position;
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.position += 1;
        }
        self.position - start
    }

    fn number_lexeme(&mut self) -> Result<&'a str, Invalid> {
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
        Ok(&self.text[start..self.position])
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

    fn escape(&mut self, output: &mut String) -> Result<(), Invalid> {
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
        output.push(decoded);
        Ok(())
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
                    self.escape(&mut output)?;
                    start = self.position;
                }
                0x00..=0x1F => return Err(Invalid),
                _ => self.position += 1,
            }
        }
    }
}
