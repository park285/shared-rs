use base64ct::{Base64, Encoding};

const BEGIN: &[u8] = b"\n-----BEGIN ";
const END: &[u8] = b"\n-----END ";
const END_OF_LINE: &[u8] = b"-----";

pub struct Block {
    pub kind: Vec<u8>,
    pub bytes: Vec<u8>,
    pub headers: bool,
}

pub struct Decoded<'a> {
    pub block: Block,
    pub rest: &'a [u8],
}

struct Body<'a> {
    headers: bool,
    rest: &'a [u8],
}

enum Step<'a> {
    Found(Decoded<'a>),
    Retry(&'a [u8]),
    Missing,
}

fn line(data: &[u8]) -> (&[u8], &[u8]) {
    let (mut line, rest) = match data.iter().position(|byte| *byte == b'\n') {
        Some(index) => {
            let line = &data[..index];
            (line.strip_suffix(b"\r").unwrap_or(line), &data[index + 1..])
        }
        None => (data, &data[data.len()..]),
    };
    while let [head @ .., b' ' | b'\t'] = line {
        line = head;
    }
    (line, rest)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn start(rest: &[u8]) -> Option<&[u8]> {
    if let Some(after) = rest.strip_prefix(&BEGIN[1..]) {
        return Some(after);
    }
    find(rest, BEGIN).map(|index| &rest[index + BEGIN.len()..])
}

fn skip_headers(mut rest: &[u8]) -> Option<Body<'_>> {
    let mut headers = false;
    loop {
        if rest.is_empty() {
            return None;
        }
        let (current, next) = line(rest);
        if !current.contains(&b':') {
            return Some(Body { headers, rest });
        }
        headers = true;
        rest = next;
    }
}

fn decode_base64(body: &[u8]) -> Option<Vec<u8>> {
    let text: String = body
        .iter()
        .filter(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
        .map(|byte| char::from(*byte))
        .collect();
    Base64::decode_vec(&text).ok()
}

fn attempt<'a>(kind: &[u8], rest: &'a [u8]) -> Step<'a> {
    let Some(Body { headers, rest }) = skip_headers(rest) else {
        return Step::Missing;
    };
    let (end, trailer) = if !headers && rest.starts_with(&END[1..]) {
        (0, END.len() - 1)
    } else {
        match find(rest, END) {
            Some(index) => (index, index + END.len()),
            None => return Step::Retry(rest),
        }
    };
    let closing = &rest[trailer..];
    let length = kind.len() + END_OF_LINE.len();
    let closed = closing.len() >= length
        && closing[..length].starts_with(kind)
        && closing[..length].ends_with(END_OF_LINE)
        && line(&closing[length..]).0.is_empty();
    let decoded = closed.then(|| decode_base64(&rest[..end])).flatten();
    match decoded {
        Some(bytes) => {
            let block = Block {
                kind: kind.to_vec(),
                bytes,
                headers,
            };
            Step::Found(Decoded {
                block,
                rest: line(&rest[end + END.len() - 1..]).1,
            })
        }
        None => Step::Retry(rest),
    }
}

pub fn decode(data: &[u8]) -> Option<Decoded<'_>> {
    let mut rest = data;
    loop {
        rest = start(rest)?;
        let (type_line, after) = line(rest);
        rest = after;
        let Some(kind) = type_line.strip_suffix(END_OF_LINE) else {
            continue;
        };
        match attempt(kind, rest) {
            Step::Found(decoded) => return Some(decoded),
            Step::Retry(remaining) => rest = remaining,
            Step::Missing => return None,
        }
    }
}
