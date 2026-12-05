use std::collections::BTreeSet;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

#[cfg(test)]
mod tests;

pub fn decode<T: DeserializeOwned + Serialize>(raw: &Value, path: &str) -> Result<T, String> {
    let decoded = T::deserialize(raw).map_err(|error| format!("{path}: {error}"))?;
    let encoded = serde_json::to_value(&decoded).map_err(|error| format!("{path}: {error}"))?;
    same_shape(raw, &encoded, path)?;
    Ok(decoded)
}

fn same_shape(raw: &Value, encoded: &Value, path: &str) -> Result<(), String> {
    match (raw, encoded) {
        (Value::Object(raw), Value::Object(encoded)) => same_members(raw, encoded, path),
        (Value::Array(raw), Value::Array(encoded)) => same_items(raw, encoded, path),
        (Value::Object(_) | Value::Array(_), _) | (_, Value::Object(_) | Value::Array(_)) => {
            Err(format!("{path}: got {}, want {}", kind(raw), kind(encoded)))
        }
        _ => Ok(()),
    }
}

fn same_items(raw: &[Value], encoded: &[Value], path: &str) -> Result<(), String> {
    if raw.len() != encoded.len() {
        return Err(format!(
            "{path}: {} items decode to {}",
            raw.len(),
            encoded.len()
        ));
    }
    let mut unmatched = vec![true; encoded.len()];
    for (index, item) in raw.iter().enumerate() {
        let path = format!("{path}[{index}]");
        let found = std::iter::once(index)
            .chain(0..encoded.len())
            .find(|&slot| unmatched[slot] && same_shape(item, &encoded[slot], &path).is_ok());
        let Some(slot) = found else {
            same_shape(item, &encoded[index], &path)?;
            return Err(format!(
                "{path}: its shape is already matched by another item"
            ));
        };
        unmatched[slot] = false;
    }
    Ok(())
}

fn same_members(
    raw: &Map<String, Value>,
    encoded: &Map<String, Value>,
    path: &str,
) -> Result<(), String> {
    let actual: BTreeSet<&str> = raw.keys().map(String::as_str).collect();
    let expected: BTreeSet<&str> = encoded.keys().map(String::as_str).collect();
    if actual != expected {
        return Err(format!("{path}: got keys {actual:?}, want {expected:?}"));
    }
    raw.iter().try_for_each(|(name, raw)| {
        encoded.get(name).map_or_else(
            || Err(format!("{path}.{name}: missing from encoding")),
            |encoded| same_shape(raw, encoded, &format!("{path}.{name}")),
        )
    })
}

const fn kind(value: &Value) -> &'static str {
    match value {
        Value::Object(_) => "object",
        Value::Array(_) => "array",
        _ => "scalar",
    }
}
