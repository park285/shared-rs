use std::fmt::{self, Write};
use std::iter;

#[cfg(test)]
mod tests;

const TEXT_BYTES: usize = 32;

pub fn format_g(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "+Inf" } else { "-Inf" }.to_owned();
    }
    let decimal = Decimal::of(value);
    let exponent = decimal.point - 1;
    if (-4..6).contains(&exponent) {
        decimal.fixed()
    } else {
        decimal.scientific(true)
    }
}

pub fn format_json(value: f64) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let decimal = Decimal::of(value);
    let magnitude = value.abs();
    Some(if magnitude != 0.0 && !(1e-6..1e21).contains(&magnitude) {
        decimal.scientific(false)
    } else {
        decimal.fixed()
    })
}

struct Text {
    bytes: [u8; TEXT_BYTES],
    len: usize,
}

impl Text {
    const fn new() -> Self {
        Self {
            bytes: [0; TEXT_BYTES],
            len: 0,
        }
    }

    fn exponent_form(magnitude: f64, precision: Option<usize>) -> Self {
        let mut text = Self::new();
        let written = match precision {
            Some(precision) => write!(text, "{magnitude:.precision$e}"),
            None => write!(text, "{magnitude:e}"),
        };
        written.expect("an f64 in exponent form fits 32 bytes");
        text
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len]).expect("float text is ASCII")
    }

    const fn push(&mut self, byte: u8) {
        self.bytes[self.len] = byte;
        self.len += 1;
    }
}

impl Write for Text {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let end = self.len + text.len();
        self.bytes
            .get_mut(self.len..end)
            .ok_or(fmt::Error)?
            .copy_from_slice(text.as_bytes());
        self.len = end;
        Ok(())
    }
}

struct Decimal {
    negative: bool,
    digits: Text,
    point: i32,
}

impl Decimal {
    fn of(value: f64) -> Self {
        let negative = value.is_sign_negative();
        let magnitude = value.abs();
        let mut digits = Text::new();
        if magnitude == 0.0 {
            digits.push(b'0');
            return Self {
                negative,
                digits,
                point: 1,
            };
        }
        let shortest = Text::exponent_form(magnitude, None);
        let length = shortest
            .as_str()
            .bytes()
            .take_while(|byte| *byte != b'e')
            .filter(u8::is_ascii_digit)
            .count();
        let nearest = Text::exponent_form(magnitude, Some(length - 1));
        let chosen = if nearest
            .as_str()
            .parse::<f64>()
            .is_ok_and(|parsed| parsed.to_bits() == magnitude.to_bits())
        {
            nearest
        } else {
            shortest
        };
        let (mantissa, exponent) = chosen
            .as_str()
            .split_once('e')
            .unwrap_or((chosen.as_str(), "0"));
        let exponent: i32 = exponent.parse().unwrap_or_default();
        for byte in mantissa.bytes().filter(u8::is_ascii_digit) {
            digits.push(byte);
        }
        Self {
            negative,
            digits,
            point: exponent + 1,
        }
    }

    const fn sign(&self) -> &'static str {
        if self.negative { "-" } else { "" }
    }

    fn fixed(&self) -> String {
        let digits = self.digits.as_str();
        let zeros = self.point.unsigned_abs() as usize;
        let mut text = String::with_capacity(digits.len() + zeros + 3);
        text.push_str(self.sign());
        match usize::try_from(self.point) {
            Ok(point) if point >= digits.len() => {
                text.push_str(digits);
                text.extend(iter::repeat_n('0', point - digits.len()));
            }
            Ok(point) if point > 0 => {
                text.push_str(&digits[..point]);
                text.push('.');
                text.push_str(&digits[point..]);
            }
            _ => {
                text.push_str("0.");
                text.extend(iter::repeat_n('0', zeros));
                text.push_str(digits);
            }
        }
        text
    }

    fn scientific(&self, padded: bool) -> String {
        let (lead, rest) = self.digits.as_str().split_at(1);
        let point = if rest.is_empty() { "" } else { "." };
        let exponent = self.point - 1;
        let direction = if exponent < 0 { '-' } else { '+' };
        let magnitude = exponent.unsigned_abs();
        let width = if padded || direction == '+' { 2 } else { 1 };
        format!(
            "{}{lead}{point}{rest}e{direction}{magnitude:0width$}",
            self.sign()
        )
    }
}
