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

const MAX_DEPTH: usize = 127;

pub fn validate(text: &str) -> Result<(), Invalid> {
    let mut parser = Parser {
        text,
        bytes: text.as_bytes(),
        position: 0,
        depth: 0,
    };
    parser.value()?;
    parser.whitespace();
    if parser.position != parser.bytes.len() {
        return Err(Invalid);
    }
    Ok(())
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    position: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn whitespace(&mut self) {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.bytes.get(self.position) {
            self.position += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn literal(&mut self, word: &str) -> Result<(), Invalid> {
        if self.bytes[self.position..].starts_with(word.as_bytes()) {
            self.position += word.len();
            Ok(())
        } else {
            Err(Invalid)
        }
    }

    fn value(&mut self) -> Result<(), Invalid> {
        self.whitespace();
        match self.peek().ok_or(Invalid)? {
            b'n' => self.literal("null"),
            b't' => self.literal("true"),
            b'f' => self.literal("false"),
            b'"' => self.skip_string(),
            b'-' | b'0'..=b'9' => self.number(),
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

    fn array(&mut self) -> Result<(), Invalid> {
        self.enter()?;
        self.whitespace();
        if self.peek() == Some(b']') {
            self.position += 1;
            self.depth -= 1;
            return Ok(());
        }
        loop {
            self.value()?;
            self.whitespace();
            match self.peek() {
                Some(b',') => self.position += 1,
                Some(b']') => {
                    self.position += 1;
                    self.depth -= 1;
                    return Ok(());
                }
                _ => return Err(Invalid),
            }
        }
    }

    fn object(&mut self) -> Result<(), Invalid> {
        self.enter()?;
        let mut names = HashSet::new();
        self.whitespace();
        if self.peek() == Some(b'}') {
            self.position += 1;
            self.depth -= 1;
            return Ok(());
        }
        loop {
            self.whitespace();
            if self.peek() != Some(b'"') {
                return Err(Invalid);
            }
            let name = self.string()?;
            if !names.insert(name) {
                return Err(Invalid);
            }
            self.whitespace();
            if self.peek() != Some(b':') {
                return Err(Invalid);
            }
            self.position += 1;
            self.value()?;
            self.whitespace();
            match self.peek() {
                Some(b',') => self.position += 1,
                Some(b'}') => {
                    self.position += 1;
                    self.depth -= 1;
                    return Ok(());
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

    fn number(&mut self) -> Result<(), Invalid> {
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
        if lexeme.parse::<f64>().is_ok_and(f64::is_finite) {
            Ok(())
        } else {
            Err(Invalid)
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
