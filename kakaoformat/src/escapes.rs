#[cfg(test)]
mod tests;

pub fn escape_markdown(input: &str) -> String {
    let mut output = String::with_capacity(input.len() + input.len() / 4);
    let mut prefix = Prefix::Indent;
    let mut copied = 0;
    for (index, byte) in input.bytes().enumerate() {
        if !TEXT_STOPS[usize::from(byte)] && matches!(prefix, Prefix::Text) {
            continue;
        }
        if prefix.needs_escape(byte, input.as_bytes().get(index + 1).copied()) {
            output.push_str(&input[copied..index]);
            output.push('\\');
            copied = index;
        }
        prefix = prefix.advance(byte);
    }
    output.push_str(&input[copied..]);
    output
}

static TEXT_STOPS: [bool; 256] = {
    let mut stops = [false; 256];
    let mut byte = u8::MIN;
    loop {
        stops[byte as usize] = Prefix::Text.needs_escape(byte, Some(b'x'))
            || !matches!(Prefix::Text.advance(byte), Prefix::Text);
        if byte == u8::MAX {
            break stops;
        }
        byte += 1;
    }
};

#[derive(Clone, Copy)]
enum Prefix {
    Indent,
    Digits,
    Text,
}

impl Prefix {
    const fn advance(self, byte: u8) -> Self {
        match (self, byte) {
            (_, b'\n') | (Self::Indent, b' ' | b'\t') => Self::Indent,
            (Self::Indent | Self::Digits, b'0'..=b'9') => Self::Digits,
            _ => Self::Text,
        }
    }

    const fn needs_escape(self, byte: u8, next: Option<u8>) -> bool {
        match byte {
            b'\\' | b'`' | b'*' | b'_' | b'[' | b']' | b'|' | b'~' | b'#' | b'&' => true,
            b'>' | b'-' | b'+' | b'=' => matches!(self, Self::Indent),
            b'<' => !matches!(next, None | Some(b' ')),
            b'.' | b')' => {
                matches!(self, Self::Digits) && matches!(next, None | Some(b' ' | b'\t'))
            }
            _ => false,
        }
    }
}
