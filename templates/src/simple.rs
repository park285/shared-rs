use std::borrow::Cow;
use std::collections::BTreeSet;

use serde_json::Value;

use crate::error::Problem;

#[derive(Debug)]
enum Part {
    Text(String),
    Variable(String),
}

#[derive(Debug)]
pub struct Simple(Vec<Part>);

pub fn identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == b'_')
        && bytes.all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
}

impl Simple {
    pub fn parse(mut body: &str) -> crate::error::Parsed<Self> {
        let mut parts = Vec::new();
        let mut names = BTreeSet::new();
        while let Some(index) = body.find(['{', '}']) {
            let (text, rest) = body.split_at(index);
            if !text.is_empty() {
                parts.push(Part::Text(text.into()));
            }
            let (name, tail) = rest
                .strip_prefix('{')
                .and_then(|s| s.split_once('}'))
                .filter(|(name, _)| identifier(name))
                .ok_or(Problem::Syntax)?;
            parts.push(Part::Variable(name.into()));
            names.insert(name.into());
            body = tail;
        }
        if !body.is_empty() {
            parts.push(Part::Text(body.into()));
        }
        Ok((Self(parts), names))
    }

    pub fn render(&self, args: &Value, limit: usize) -> Result<String, Problem> {
        let mut output = String::new();
        for part in &self.0 {
            let value = match part {
                Part::Text(text) => Cow::Borrowed(text.as_str()),
                Part::Variable(name) => argument(args, name)?,
            };
            if value.len() > limit - output.len() {
                return Err(Problem::TooLong);
            }
            output.push_str(&value);
        }
        Ok(output)
    }
}

fn argument<'a>(args: &'a Value, name: &str) -> Result<Cow<'a, str>, Problem> {
    match args.get(name) {
        Some(Value::String(value)) => Ok(Cow::Borrowed(value)),
        Some(value @ (Value::Bool(_) | Value::Number(_))) => Ok(Cow::Owned(value.to_string())),
        _ => Err(Problem::Argument(name.into())),
    }
}

pub type LegacyParam<'a> = (&'a str, &'a dyn std::fmt::Display);

pub fn fill_legacy(body: &str, params: &[LegacyParam<'_>]) -> String {
    use std::fmt::Write;

    let mut output = String::with_capacity(body.len());
    let mut start = 0;
    let mut opening = None;
    for (index, brace) in body.match_indices(['{', '}']) {
        if brace == "{" {
            opening = Some(index);
            continue;
        }
        let Some(left) = opening.take() else { continue };
        let name = &body[left + 1..index];
        if let Some((_, value)) = params.iter().find(|(key, _)| *key == name) {
            output.push_str(&body[start..left]);
            write!(output, "{value}").expect("writing to a string");
            start = index + 1;
        }
    }
    output.push_str(&body[start..]);
    output
}
