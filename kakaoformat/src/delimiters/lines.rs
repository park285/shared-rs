use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser, Tag};

use super::tables::{line_from, list_marker, row_interrupt, setext_rule};
use super::{Edit, options};

pub(super) fn task_edits(source: &str, marker: char) -> Vec<Edit> {
    let mut edits: Vec<Edit> =
        Parser::new_ext(source, options().difference(Options::ENABLE_TABLES))
            .into_offset_iter()
            .filter_map(|(event, range)| match event {
                Event::Start(Tag::Item) => task_spacing(source, range.start, marker),
                _ => None,
            })
            .collect();
    edits.sort_by_key(Edit::key);
    edits
}

fn task_spacing(source: &str, start: usize, marker: char) -> Option<Edit> {
    let line = line_from(source, start).trim_end_matches('\r');
    let content = line.trim_start_matches([' ', '\t']);
    let width = content.find([' ', '\t'])?;
    let bytes = content.as_bytes();
    let bullet = width == 1 && matches!(bytes[0], b'-' | b'*' | b'+');
    let ordered = width > 1
        && bytes[..width - 1].iter().all(u8::is_ascii_digit)
        && matches!(bytes[width - 1], b'.' | b')');
    let body = content[width..].trim_start_matches([' ', '\t']);
    if !(bullet || ordered) || !checkbox(body) {
        return None;
    }
    let after = start + line.len() - body.len() + 3;
    let rest = &body[3..];
    if rest.trim_start_matches([' ', '\t']).is_empty() {
        return Some(Edit::Insert(start + line.len(), format!(" {marker}")));
    }
    (!rest.starts_with([' ', '\t'])).then(|| Edit::Insert(after, " ".to_owned()))
}

pub(super) const fn checkbox(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 3
        && bytes[0] == b'['
        && matches!(bytes[1], b' ' | b'x' | b'X')
        && bytes[2] == b']'
}

pub(super) fn lone_carriage_returns(source: &str, carriage: char, marker: char) -> Vec<Edit> {
    let mut raw = Vec::new();
    let mut headings = Vec::new();
    for (event, range) in
        Parser::new_ext(source, options().difference(Options::ENABLE_TABLES)).into_offset_iter()
    {
        match event {
            Event::Start(Tag::HtmlBlock | Tag::CodeBlock(_)) => raw.push(range),
            Event::Start(Tag::Heading { .. }) => headings.push(range),
            _ => {}
        }
    }
    let mut edits = Vec::new();
    let mut begin = 0;
    for line in source.split_inclusive('\n') {
        let end = begin + line.trim_end_matches('\n').len();
        let carriage_line = CarriageLine {
            source,
            begin,
            end,
            raw: &raw,
            headings: &headings,
        };
        for (offset, _) in line.match_indices('\r') {
            edits.extend(carriage_line.edits(begin + offset, carriage, marker));
        }
        begin += line.len();
    }
    edits
}

struct CarriageLine<'a> {
    pub(super) source: &'a str,
    pub(super) begin: usize,
    pub(super) end: usize,
    pub(super) raw: &'a [Range<usize>],
    headings: &'a [Range<usize>],
}

impl CarriageLine<'_> {
    fn edits(&self, index: usize, carriage: char, marker: char) -> Vec<Edit> {
        let source = self.source;
        let prefix = &source[self.begin..index];
        let bare = bare_marker(prefix) && !self.setext_dash(prefix, index);
        if source.as_bytes().get(index + 1) == Some(&b'\n') {
            return (bare && !self.in_raw(index, true))
                .then_some(Edit::Substitute(index, marker))
                .into_iter()
                .collect();
        }
        let trailing = source.as_bytes()[index..self.end]
            .iter()
            .all(|byte| matches!(byte, b' ' | b'\t' | b'\r'));
        if self.in_raw(index, trailing) {
            return (!trailing)
                .then_some(Edit::Substitute(index, carriage))
                .into_iter()
                .collect();
        }
        if trailing {
            return vec![if bare {
                Edit::Substitute(index, marker)
            } else {
                Edit::Replace(index..index + 1, "")
            }];
        }
        if !content_start(prefix) {
            return vec![Edit::Substitute(index, carriage)];
        }
        let spaces = source.as_bytes()[index + 1..self.end]
            .iter()
            .take_while(|&&byte| matches!(byte, b' ' | b'\t'))
            .count();
        let rest = &source[index + 1 + spaces..self.end];
        let blank = index + 1..index + 1 + spaces;
        if row_interrupt(rest) || list_marker(rest) || setext_rule(rest) {
            vec![Edit::Substitute(index, marker), Edit::Replace(blank, "")]
        } else {
            vec![Edit::Replace(index..blank.end, "")]
        }
    }

    fn setext_dash(&self, prefix: &str, index: usize) -> bool {
        let after = self.headings.partition_point(|range| range.start < index);
        prefix.trim_start_matches([' ', '\t', '>']) == "-"
            && after
                .checked_sub(1)
                .is_some_and(|heading| self.headings[heading].end > index)
    }

    fn in_raw(&self, index: usize, trailing: bool) -> bool {
        let after = self.raw.partition_point(|range| range.start <= index);
        self.raw[after.saturating_sub(2)..after]
            .iter()
            .any(|range| range.contains(&index) || (range.end == self.begin && !trailing))
    }
}

fn bare_marker(line: &str) -> bool {
    let mut rest = line.trim_start_matches([' ', '\t', '>']);
    while let Some(next) = strip_list_marker(rest) {
        rest = next;
    }
    marker_width(rest) == Some(rest.len())
}

fn marker_width(text: &str) -> Option<usize> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    match text.as_bytes().first()? {
        b'-' | b'*' | b'+' => Some(1),
        b'0'..=b'9' if digits <= 9 && matches!(text.as_bytes().get(digits), Some(b'.' | b')')) => {
            Some(digits + 1)
        }
        _ => None,
    }
}

fn strip_list_marker(text: &str) -> Option<&str> {
    let after = &text[marker_width(text)?..];
    after
        .starts_with([' ', '\t'])
        .then(|| after.trim_start_matches([' ', '\t']))
}

fn content_start(prefix: &str) -> bool {
    let rest = prefix.trim_start_matches([' ', '\t', '>', '\r']);
    let mut rest = match rest
        .strip_prefix("[^")
        .and_then(|label| label.find("]:").map(|end| &label[end + 2..]))
    {
        Some(content) => content,
        None => rest,
    };
    let mut listed = false;
    while let Some(next) = strip_list_marker(rest) {
        rest = next;
        listed = true;
    }
    let rest = rest.trim_start_matches([' ', '\t', '\r']);
    let rest = if listed && checkbox(rest) {
        &rest[3..]
    } else {
        rest
    };
    rest.bytes()
        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r'))
}
