use crate::links::literal_destinations;
use crate::ranges::{CodeRange, split_code_ranges};
use crate::store::Store;

pub struct Protected {
    pub(crate) text: String,
    pub(crate) containers: Vec<(usize, usize)>,
}

pub fn protect_code_ranges(input: &str, store: &mut Store, barrier: char) -> Protected {
    let mut text = String::with_capacity(input.len());
    let mut containers = Vec::new();
    let mut last = 0;
    let destinations = literal_destinations(input);
    let mut destination = 0;
    for code in split_code_ranges(input, barrier) {
        if code.container {
            let offset = text.len() + code.start - last;
            containers.push((offset, offset + code.end - code.start));
            continue;
        }
        while destinations
            .get(destination)
            .is_some_and(|span| span.1 <= code.start)
        {
            destination += 1;
        }
        let inside_destination = destinations
            .get(destination)
            .is_some_and(|span| span.0 < code.start && code.end <= span.1);
        if !code.block && inside_destination {
            continue;
        }
        text.push_str(&input[last..code.start]);
        text.push_str(&store.put(format_code_range(input, &code)));
        if input[code.start..code.end].ends_with('\n') {
            text.push('\n');
        }
        last = code.end;
    }
    text.push_str(&input[last..]);
    Protected { text, containers }
}

fn format_code_range(input: &str, code: &CodeRange<'_>) -> String {
    if !code.block {
        return input[code.body_start..code.body_end].to_owned();
    }
    if !code.fenced {
        return input[code.start..code.end].to_owned();
    }
    dedent_lines(&input[code.body_start..code.body_end], code.indent.len())
}

fn dedent_lines(body: &str, width: usize) -> String {
    if width == 0 {
        return body.to_owned();
    }
    let lines: Vec<&str> = body
        .split('\n')
        .map(|line| {
            let prefix = &line.as_bytes()[..width.min(line.len())];
            let spaces = prefix.iter().take_while(|&&byte| byte == b' ').count();
            &line[spaces..]
        })
        .collect();
    lines.join("\n")
}
