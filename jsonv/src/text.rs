pub fn folds_to(name: &str, field: &str) -> bool {
    let mut folded = name.chars().map(|character| match character {
        '\u{212A}' => 'k',
        '\u{017F}' => 's',
        other => other.to_ascii_lowercase(),
    });
    field
        .chars()
        .all(|expected| folded.next() == Some(expected))
        && folded.next().is_none()
}

pub fn code_points(value: &str) -> usize {
    value.chars().count()
}

pub fn utf16_length(value: &str) -> usize {
    value.chars().map(char::len_utf16).sum()
}

pub fn has_control(value: &str) -> bool {
    value.chars().any(char::is_control)
}

pub const fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{0B}'
            | '\u{0C}'
            | '\r'
            | ' '
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
            | '\u{2000}'..='\u{200A}'
    )
}

pub fn has_space(value: &str) -> bool {
    value.chars().any(is_space)
}

pub fn trim(value: &str) -> &str {
    value.trim_matches(is_space)
}
