use std::borrow::Cow;

pub fn escape_help(text: &str) -> Cow<'_, str> {
    escape(text, false)
}

pub fn escape_label_value(text: &str) -> Cow<'_, str> {
    escape(text, true)
}

pub(super) fn next_escape(text: &str, quote: bool) -> Option<(usize, &'static str)> {
    text.bytes()
        .enumerate()
        .find_map(|(index, byte)| match byte {
            b'\\' => Some((index, "\\\\")),
            b'\n' => Some((index, "\\n")),
            b'"' if quote => Some((index, "\\\"")),
            _ => None,
        })
}

pub(super) fn write_escaped<E>(
    mut text: &str,
    quote: bool,
    mut write: impl FnMut(&str) -> Result<(), E>,
) -> Result<(), E> {
    while let Some((pos, replacement)) = next_escape(text, quote) {
        write(&text[..pos])?;
        write(replacement)?;
        text = &text[pos + 1..];
    }
    write(text)
}

pub(super) fn escape(text: &str, quote: bool) -> Cow<'_, str> {
    let mut rest = text;
    let mut escaped = String::new();
    while let Some((pos, replacement)) = next_escape(rest, quote) {
        if escaped.is_empty() {
            escaped.reserve(text.len() + 8);
        }
        escaped.push_str(&rest[..pos]);
        escaped.push_str(replacement);
        rest = &rest[pos + 1..];
    }
    if escaped.is_empty() {
        return Cow::Borrowed(text);
    }
    escaped.push_str(rest);
    Cow::Owned(escaped)
}
