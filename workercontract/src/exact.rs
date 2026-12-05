use std::collections::{BTreeSet, HashMap};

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
    let mut unmatched: HashMap<String, usize> = HashMap::new();
    for item in encoded {
        *unmatched.entry(shape(item)).or_default() += 1;
    }
    for (index, item) in raw.iter().enumerate() {
        match unmatched.get_mut(&shape(item)) {
            Some(count) if *count > 0 => *count -= 1,
            _ => {
                let path = format!("{path}[{index}]");
                same_shape(item, &encoded[index], &path)?;
                return Err(format!(
                    "{path}: its shape is already matched by another item"
                ));
            }
        }
    }
    Ok(())
}

fn shape(value: &Value) -> String {
    let mut text = String::new();
    write_shape(value, &mut text);
    text
}

fn write_shape(value: &Value, text: &mut String) {
    match value {
        Value::Object(members) => {
            let mut names: Vec<&String> = members.keys().collect();
            names.sort_unstable();
            text.push('{');
            for name in names {
                text.push('"');
                text.extend(name.escape_debug());
                text.push_str("\":");
                write_shape(&members[name], text);
                text.push(',');
            }
            text.push('}');
        }
        Value::Array(items) => {
            let mut shapes: Vec<String> = items.iter().map(shape).collect();
            shapes.sort_unstable();
            text.push('[');
            for item in shapes {
                text.push_str(&item);
                text.push(',');
            }
            text.push(']');
        }
        _ => text.push('s'),
    }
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
