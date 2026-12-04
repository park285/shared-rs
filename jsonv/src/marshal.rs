use std::fmt::{self, Write};

use super::value::{Object, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unsupported;

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unsupported JSON value")
    }
}

impl std::error::Error for Unsupported {}

pub fn must_marshal(value: &Value) -> Vec<u8> {
    to_vec(value).expect("value holds only finite numbers")
}

pub fn to_vec(value: &Value) -> Result<Vec<u8>, Unsupported> {
    let mut output = String::new();
    write_value(&mut output, value)?;
    Ok(output.into_bytes())
}

fn write_value(output: &mut String, value: &Value) -> Result<(), Unsupported> {
    match value {
        Value::Null => output.push_str("null"),
        Value::Bool(flag) => output.push_str(if *flag { "true" } else { "false" }),
        Value::String(text) => write_string(output, text),
        Value::Number(number) => {
            if number.as_str().is_empty() {
                return Err(Unsupported);
            }
            output.push_str(number.as_str());
        }
        Value::Int(number) => push_display(output, number),
        Value::Uint(number) => push_display(output, number),
        Value::Float(number) => output.push_str(&format_float(*number).ok_or(Unsupported)?),
        Value::Array(items) => {
            output.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                write_value(output, item)?;
            }
            output.push(']');
        }
        Value::Object(object) => write_object(output, object)?,
    }
    Ok(())
}

fn push_display(output: &mut String, value: &impl fmt::Display) {
    let _ = write!(output, "{value}");
}

fn write_object(output: &mut String, object: &Object) -> Result<(), Unsupported> {
    output.push('{');
    for (index, (name, value)) in object.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        write_string(output, name);
        output.push(':');
        write_value(output, value)?;
    }
    output.push('}');
    Ok(())
}

const HEX: &[u8; 16] = b"0123456789abcdef";

fn write_string(output: &mut String, value: &str) {
    output.push('"');
    let mut start = 0;
    for (index, byte) in value.bytes().enumerate() {
        if byte >= 0x20 && byte != b'"' && byte != b'\\' {
            continue;
        }
        output.push_str(&value[start..index]);
        match byte {
            b'"' => output.push_str("\\\""),
            b'\\' => output.push_str("\\\\"),
            0x08 => output.push_str("\\b"),
            0x0C => output.push_str("\\f"),
            b'\n' => output.push_str("\\n"),
            b'\r' => output.push_str("\\r"),
            b'\t' => output.push_str("\\t"),
            _ => {
                output.push_str("\\u00");
                output.push(char::from(HEX[usize::from(byte >> 4)]));
                output.push(char::from(HEX[usize::from(byte & 0x0F)]));
            }
        }
        start = index + 1;
    }
    output.push_str(&value[start..]);
    output.push('"');
}

pub fn format_float(value: f64) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    if value == 0.0 {
        return Some("0".to_owned());
    }
    let (sign, magnitude) = if value < 0.0 {
        ("-", -value)
    } else {
        ("", value)
    };
    let scientific = format!("{magnitude:e}");
    let (mantissa, exponent) = scientific.split_once('e')?;
    let digits = mantissa.replacen('.', "", 1);
    let exponent: i64 = exponent.parse().ok()?;
    let digits = tie_partner(magnitude, &digits, exponent).unwrap_or(digits);
    let text = shortest(&digits, exponent + 1)?;
    Some(format!("{sign}{text}"))
}

fn tie_partner(magnitude: f64, digits: &str, exponent: i64) -> Option<String> {
    if digits.bytes().last()? % 2 == 0 {
        return None;
    }
    let rounded = format!("{magnitude:.precision$e}", precision = digits.len());
    if !rounded.split_once('e')?.0.ends_with('5') {
        return None;
    }
    let head = midpoint_head(magnitude, digits.len(), exponent)?;
    let upper = increment(&head)?;
    let partner = if head == digits {
        upper
    } else if upper == digits {
        head
    } else {
        return None;
    };
    let scale = exponent - i64::try_from(partner.len()).ok()? + 1;
    format!("{partner}e{scale}")
        .parse::<f64>()
        .is_ok_and(|parsed| parsed.to_bits() == magnitude.to_bits())
        .then_some(partner)
}

fn midpoint_head(magnitude: f64, length: usize, exponent: i64) -> Option<String> {
    let exact = format!("{magnitude:.766e}");
    let (mantissa, exact_exponent) = exact.split_once('e')?;
    if exact_exponent.parse::<i64>().ok()? != exponent {
        return None;
    }
    let exact = mantissa.replacen('.', "", 1);
    let (head, tail) = exact.split_at_checked(length)?;
    tail.strip_prefix('5')?
        .bytes()
        .all(|byte| byte == b'0')
        .then(|| head.to_owned())
}

fn increment(digits: &str) -> Option<String> {
    let (rest, last) = digits.split_at_checked(digits.len().checked_sub(1)?)?;
    let last = last.parse::<u8>().ok()?;
    (last < 9).then(|| format!("{rest}{}", last + 1))
}

fn shortest(digits: &str, n: i64) -> Option<String> {
    let k = i64::try_from(digits.len()).ok()?;
    if k <= n && n <= 21 {
        return Some(format!(
            "{digits}{}",
            "0".repeat(usize::try_from(n - k).ok()?)
        ));
    }
    if 0 < n && n <= 21 {
        let split = usize::try_from(n).ok()?;
        return Some(format!("{}.{}", &digits[..split], &digits[split..]));
    }
    if -6 < n && n <= 0 {
        return Some(format!(
            "0.{}{digits}",
            "0".repeat(usize::try_from(-n).ok()?)
        ));
    }
    Some(exponential(digits, n - 1))
}

fn exponential(digits: &str, exponent: i64) -> String {
    let sign = if exponent < 0 { '-' } else { '+' };
    let magnitude = exponent.abs();
    match digits.split_at(1) {
        (lead, "") => format!("{lead}e{sign}{magnitude}"),
        (lead, rest) => format!("{lead}.{rest}e{sign}{magnitude}"),
    }
}
