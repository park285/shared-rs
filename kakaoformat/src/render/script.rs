#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ScriptKind {
    Sup,
    Sub,
}

impl ScriptKind {
    pub const fn open(value: &str) -> Option<Self> {
        if value.eq_ignore_ascii_case("<sup>") {
            Some(Self::Sup)
        } else if value.eq_ignore_ascii_case("<sub>") {
            Some(Self::Sub)
        } else {
            None
        }
    }

    pub const fn close(value: &str) -> Option<Self> {
        if value.eq_ignore_ascii_case("</sup>") {
            Some(Self::Sup)
        } else if value.eq_ignore_ascii_case("</sub>") {
            Some(Self::Sub)
        } else {
            None
        }
    }

    pub const fn open_tag(self) -> &'static str {
        match self {
            Self::Sup => "<sup>",
            Self::Sub => "<sub>",
        }
    }

    pub fn format(self, value: &str) -> String {
        let (keys, mapped, marker) = match self {
            Self::Sub => ("0123456789+-=()", "₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎", '_'),
            Self::Sup => ("0123456789+-=()in", "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ⁱⁿ", '^'),
        };
        let converted: Option<String> = value
            .chars()
            .map(|ch| {
                keys.chars()
                    .position(|key| key == ch)
                    .and_then(|index| mapped.chars().nth(index))
            })
            .collect();
        converted.unwrap_or_else(|| format!("{marker}({value})"))
    }
}

pub struct ScriptEntry {
    pub kind: ScriptKind,
    pub buf: String,
}

#[derive(Default)]
pub struct ScriptStack {
    entries: Vec<ScriptEntry>,
}

impl ScriptStack {
    pub const fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn active_buf(&mut self, base: usize) -> Option<&mut String> {
        if self.entries.len() > base {
            self.entries.last_mut().map(|entry| &mut entry.buf)
        } else {
            None
        }
    }

    pub fn try_open(&mut self, tag: &str) -> bool {
        let Some(kind) = ScriptKind::open(tag) else {
            return false;
        };
        if self.entries.iter().any(|entry| entry.kind == kind) {
            return false;
        }
        self.entries.push(ScriptEntry {
            kind,
            buf: String::new(),
        });
        true
    }

    pub fn try_close(&mut self, tag: &str, base: usize) -> Option<String> {
        let kind = ScriptKind::close(tag)?;
        let pos = self.entries[base..]
            .iter()
            .position(|entry| entry.kind == kind)?;
        let mut closing = self.entries.drain(base + pos..);
        let mut entry = closing.next()?;
        for unclosed in closing {
            entry.buf.push_str(unclosed.kind.open_tag());
            entry.buf.push_str(&unclosed.buf);
        }
        Some(kind.format(&entry.buf))
    }

    pub fn drain_from(&mut self, base: usize) -> Vec<ScriptEntry> {
        if self.entries.len() > base {
            self.entries.drain(base..).collect()
        } else {
            Vec::new()
        }
    }
}

pub fn raw_inline_html(value: &str) -> &str {
    if break_tag(value) {
        "\n"
    } else if value.starts_with("<!--") {
        ""
    } else {
        value
    }
}

fn break_tag(value: &str) -> bool {
    let Some((prefix, rest)) = value
        .strip_suffix('>')
        .and_then(|tag| tag.split_at_checked(3))
    else {
        return false;
    };
    prefix.eq_ignore_ascii_case("<br")
        && matches!(
            rest.trim_start_matches([' ', '\t', '\n', '\r', '\x0c']),
            "" | "/"
        )
}
