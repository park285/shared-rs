pub fn escape_date_list_markers(input: &str, literal: &[(usize, usize)]) -> String {
    let mut output = String::new();
    let mut last = 0;
    let mut literal = literal;
    let mut start = 0;
    loop {
        while literal.first().is_some_and(|span| span.1 <= start) {
            literal = &literal[1..];
        }
        if let Some(span) = literal.first().filter(|span| span.0 <= start) {
            start = span.1;
            if start >= input.len() {
                break;
            }
        }
        if let Some(dot) = date_list_year_dot(input.as_bytes(), start) {
            output.push_str(&input[last..dot]);
            output.push('\\');
            last = dot;
        }
        let Some(next) = input[start..].find('\n') else {
            break;
        };
        start += next + 1;
    }
    if last == 0 {
        return input.to_owned();
    }
    output.push_str(&input[last..]);
    output
}

fn date_list_year_dot(input: &[u8], start: usize) -> Option<usize> {
    let year = skip_blanks(input, start, 3);
    let dot = skip_digits(input, year, 4);
    if dot - year < 4 || input.get(dot) != Some(&b'.') {
        return None;
    }
    let month = skip_blanks(input, dot + 1, input.len());
    if month == dot + 1 {
        return None;
    }
    let end = skip_digits(input, month, 2);
    (end != month && input.get(end) == Some(&b'.')).then_some(dot)
}

fn skip_blanks(input: &[u8], start: usize, limit: usize) -> usize {
    skip_while(input, start, limit, |byte| byte == b' ' || byte == b'\t')
}

fn skip_digits(input: &[u8], start: usize, limit: usize) -> usize {
    skip_while(input, start, limit, |byte| byte.is_ascii_digit())
}

fn skip_while(input: &[u8], start: usize, limit: usize, accept: impl Fn(u8) -> bool) -> usize {
    let mut end = start;
    while end < input.len() && end - start < limit && accept(input[end]) {
        end += 1;
    }
    end
}

pub fn list_indent(level: usize) -> String {
    "  ".repeat(level)
}
