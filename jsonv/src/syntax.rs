use serde::Deserialize;

use crate::error::{Invalid, Reason};
use crate::parser::Parser;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Syntax {
    pub max_depth: u8,
    pub finite_numbers: bool,
    pub require_all_struct_fields: bool,
}

impl Syntax {
    pub const STRICT: Self = Self {
        max_depth: 127,
        finite_numbers: true,
        require_all_struct_fields: false,
    };

    pub const STRICT_EXACT: Self = Self {
        max_depth: 127,
        finite_numbers: true,
        require_all_struct_fields: true,
    };

    pub fn validate(self, input: &str) -> Result<(), Invalid> {
        let mut parser = Parser::new(self, input);
        parser.skip_value()?;
        parser.finish()
    }

    pub fn validate_bytes(self, bytes: &[u8]) -> Result<(), Invalid> {
        let input = std::str::from_utf8(bytes)
            .map_err(|err| Invalid::at(err.valid_up_to(), Reason::Utf8))?;
        self.validate(input)
    }

    pub fn from_str<'de, T: Deserialize<'de>>(self, input: &'de str) -> Result<T, Invalid> {
        let mut parser = Parser::new(self, input);
        let value = T::deserialize(&mut parser)?;
        parser.finish()?;
        Ok(value)
    }

    pub fn from_bytes<'de, T: Deserialize<'de>>(self, bytes: &'de [u8]) -> Result<T, Invalid> {
        let input = std::str::from_utf8(bytes)
            .map_err(|err| Invalid::at(err.valid_up_to(), Reason::Utf8))?;
        self.from_str(input)
    }
}

impl Default for Syntax {
    fn default() -> Self {
        Self::STRICT
    }
}

pub fn validate(input: &str) -> Result<(), Invalid> {
    Syntax::STRICT.validate(input)
}

pub fn validate_bytes(bytes: &[u8]) -> Result<(), Invalid> {
    Syntax::STRICT.validate_bytes(bytes)
}

pub fn from_str<'de, T: Deserialize<'de>>(input: &'de str) -> Result<T, Invalid> {
    Syntax::STRICT.from_str(input)
}

pub fn from_bytes<'de, T: Deserialize<'de>>(bytes: &'de [u8]) -> Result<T, Invalid> {
    Syntax::STRICT.from_bytes(bytes)
}
