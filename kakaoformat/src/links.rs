use std::collections::HashMap;

pub fn literal_destinations(input: &str) -> Vec<(usize, usize)> {
    let mut ranges = link_destinations(input);
    let mut from = 0;
    while let Some(found) = input[from..].find("http") {
        let start = from + found;
        match literal_url_match_end(input.as_bytes(), start) {
            Some(end) => {
                ranges.push((start, end));
                from = end;
            }
            None => from = start + 1,
        }
    }
    ranges.sort_by_key(|span| span.0);
    merge(ranges)
}

pub fn link_destinations(input: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut closing: Option<HashMap<usize, usize>> = None;
    let mut from = 0;
    while let Some(head) = reference_head_end(input.as_bytes(), from) {
        let pairs = closing.get_or_insert_with(|| link_parentheses(input.as_bytes()));
        if let Some(&end) = pairs.get(&(head - 1)) {
            ranges.push((head, end));
        }
        from = head;
    }
    ranges
}

fn merge(ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for span in ranges {
        match merged.last_mut() {
            Some(last) if span.0 <= last.1 => last.1 = last.1.max(span.1),
            _ => merged.push(span),
        }
    }
    merged
}

pub fn literal_url_match_end(input: &[u8], start: usize) -> Option<usize> {
    let tail = literal_url_tail(input, start)?;
    let end = literal_url_stop_from(input, tail);
    (end > tail).then_some(end)
}

pub fn literal_url_tail(input: &[u8], start: usize) -> Option<usize> {
    let rest = &input[start..];
    if rest.starts_with(b"https://") {
        Some(start + "https://".len())
    } else if rest.starts_with(b"http://") {
        Some(start + "http://".len())
    } else {
        None
    }
}

pub fn literal_url_stop_from(input: &[u8], from: usize) -> usize {
    from + input[from..]
        .iter()
        .take_while(|&&byte| !literal_url_stop(byte))
        .count()
}

const fn literal_url_stop(byte: u8) -> bool {
    matches!(byte, b'\t' | b'\n' | 0x0c | b'\r' | b' ' | b'<' | b'>')
}

fn reference_head_end(input: &[u8], mut from: usize) -> Option<usize> {
    loop {
        let open = from + input[from..].iter().position(|&byte| byte == b'[')?;
        let close = open + 1 + input[open + 1..].iter().position(|&byte| byte == b']')?;
        if input.get(close + 1) == Some(&b'(') {
            return Some(close + 2);
        }
        from = close + 1;
    }
}

fn link_parentheses(input: &[u8]) -> HashMap<usize, usize> {
    let mut pairs = HashMap::new();
    let mut stack = Vec::new();
    let mut index = 0;
    while index < input.len() {
        match input[index] {
            b'\\' => index += 1,
            b'(' => stack.push(index),
            b')' => {
                if let Some(open) = stack.pop() {
                    pairs.insert(open, index);
                }
            }
            _ => {}
        }
        index += 1;
    }
    pairs
}
