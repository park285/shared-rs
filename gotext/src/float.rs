#[cfg(test)]
mod tests;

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

struct Decimal {
    negative: bool,
    digits: String,
    point: i32,
}

impl Decimal {
    fn of(value: f64) -> Self {
        let negative = value.is_sign_negative();
        let magnitude = value.abs();
        if magnitude == 0.0 {
            return Self {
                negative,
                digits: "0".to_owned(),
                point: 1,
            };
        }
        let shortest = format!("{magnitude:e}");
        let length = shortest
            .bytes()
            .take_while(|byte| *byte != b'e')
            .filter(u8::is_ascii_digit)
            .count();
        let nearest = format!("{magnitude:.precision$e}", precision = length - 1);
        let chosen = if nearest
            .parse::<f64>()
            .is_ok_and(|parsed| parsed.to_bits() == magnitude.to_bits())
        {
            nearest
        } else {
            shortest
        };
        let (mantissa, exponent) = chosen.split_once('e').unwrap_or((chosen.as_str(), "0"));
        let exponent: i32 = exponent.parse().unwrap_or_default();
        Self {
            negative,
            digits: mantissa.chars().filter(char::is_ascii_digit).collect(),
            point: exponent + 1,
        }
    }

    const fn sign(&self) -> &'static str {
        if self.negative { "-" } else { "" }
    }

    fn fixed(&self) -> String {
        let sign = self.sign();
        let digits = self.digits.as_str();
        match usize::try_from(self.point) {
            Ok(point) if point >= digits.len() => {
                format!("{sign}{digits}{}", "0".repeat(point - digits.len()))
            }
            Ok(point) if point > 0 => format!("{sign}{}.{}", &digits[..point], &digits[point..]),
            _ => format!(
                "{sign}0.{}{digits}",
                "0".repeat(self.point.unsigned_abs() as usize)
            ),
        }
    }

    fn scientific(&self, padded: bool) -> String {
        let (lead, rest) = self.digits.split_at(1);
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
