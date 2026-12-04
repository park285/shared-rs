pub struct Store {
    sentinel: char,
    kind: &'static str,
    values: Vec<String>,
}

impl Store {
    pub(crate) const fn new(sentinel: char, kind: &'static str) -> Self {
        Self {
            sentinel,
            kind,
            values: Vec::new(),
        }
    }

    pub(crate) fn put(&mut self, value: String) -> String {
        let token = self.token(self.values.len());
        self.values.push(value);
        token
    }

    pub(crate) fn restore(&self, text: &str) -> String {
        let mut output = String::with_capacity(text.len());
        let mut last = 0;
        let mut next = 0;
        while let Some(offset) = text[next..].find(self.sentinel) {
            let start = next + offset;
            let (end, own) = self.token_at(text, start);
            if let Some(index) = own {
                output.push_str(&text[last..start]);
                output.push_str(&self.values[index]);
                last = end;
            }
            next = end;
        }
        output.push_str(&text[last..]);
        output
    }

    pub(crate) fn indent_following_lines(&mut self, text: &str, prefix: &str) {
        let mut next = 0;
        while let Some(offset) = text[next..].find(self.sentinel) {
            let start = next + offset;
            let (end, own) = self.token_at(text, start);
            if let Some(index) = own {
                self.values[index] = indent_after_first(&self.values[index], prefix);
            }
            next = end;
        }
    }

    fn token_at(&self, text: &str, start: usize) -> (usize, Option<usize>) {
        let open = start + self.sentinel.len_utf8();
        let rest = &text[open..];
        let kind = rest.bytes().take_while(u8::is_ascii_uppercase).count();
        let digits = &rest[kind..];
        let width = digits.bytes().take_while(u8::is_ascii_digit).count();
        if kind == 0 || width == 0 || !digits[width..].starts_with(self.sentinel) {
            return (open, None);
        }
        let end = open + kind + width + self.sentinel.len_utf8();
        if &rest[..kind] != self.kind {
            return (end, None);
        }
        let index = (width == 1 || !digits.starts_with('0'))
            .then(|| digits[..width].parse::<usize>().ok())
            .flatten()
            .filter(|&index| index < self.values.len());
        (if index.is_some() { end } else { open }, index)
    }

    fn token(&self, index: usize) -> String {
        let mut token = String::new();
        token.push(self.sentinel);
        token.push_str(self.kind);
        token.push_str(&index.to_string());
        token.push(self.sentinel);
        token
    }
}

fn indent_after_first(value: &str, prefix: &str) -> String {
    let body = value.strip_suffix('\n').unwrap_or(value);
    let mut output = String::with_capacity(value.len());
    for (line, text) in body.split('\n').enumerate() {
        if line > 0 {
            output.push('\n');
            if !text.is_empty() {
                output.push_str(prefix);
            }
        }
        output.push_str(text);
    }
    output
}

#[cfg(test)]
#[path = "store/tests.rs"]
mod tests;
