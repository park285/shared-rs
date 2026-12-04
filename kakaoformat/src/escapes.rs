const ALWAYS_ESCAPED: &str = "\\`*_[]|~#&";
const LINE_START_ESCAPED: &str = ">-+=";

pub fn escape_markdown(input: &str) -> String {
    let mut output = String::with_capacity(input.len() + input.len() / 4);
    let mut line_blank = true;
    let mut digits = true;
    for (index, ch) in input.char_indices() {
        if needs_escape(input, index, ch, LineState { line_blank, digits }) {
            output.push('\\');
        }
        output.push(ch);
        if ch == '\n' {
            line_blank = true;
            digits = true;
        } else if ch != ' ' && ch != '\t' {
            line_blank = false;
            digits = digits && ch.is_ascii_digit();
        } else if !line_blank {
            digits = false;
        }
    }
    output
}

#[derive(Clone, Copy)]
struct LineState {
    line_blank: bool,
    digits: bool,
}

fn needs_escape(input: &str, index: usize, ch: char, state: LineState) -> bool {
    if ALWAYS_ESCAPED.contains(ch) || (state.line_blank && LINE_START_ESCAPED.contains(ch)) {
        return true;
    }
    let next = input.as_bytes().get(index + 1).copied();
    if ch == '<' {
        return next.is_some_and(|byte| byte != b' ');
    }
    (ch == '.' || ch == ')')
        && !state.line_blank
        && state.digits
        && next.is_none_or(|byte| byte == b' ' || byte == b'\t')
}

pub fn markdown_escaped(input: &[u8], index: usize) -> bool {
    input[..index]
        .iter()
        .rev()
        .take_while(|&&byte| byte == b'\\')
        .count()
        % 2
        != 0
}
