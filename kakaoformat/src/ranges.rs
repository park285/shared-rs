use std::collections::HashMap;

use crate::escapes::markdown_escaped;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CodeRange<'a> {
    pub start: usize,
    pub end: usize,
    pub body_start: usize,
    pub body_end: usize,
    pub indent: &'a str,
    pub language: &'a str,
    pub width: usize,
    pub block: bool,
    pub fenced: bool,
    pub container: bool,
}

pub fn code_ranges(input: &str) -> Vec<CodeRange<'_>> {
    split_code_ranges(input, '\0')
}

pub fn split_code_ranges(input: &str, barrier: char) -> Vec<CodeRange<'_>> {
    let mut result = Vec::new();
    let mut start = 0;
    for block in code_blocks(input) {
        result.extend(inline_code_ranges(input, start..block.start, barrier));
        start = block.end;
        result.push(block);
    }
    result.extend(inline_code_ranges(input, start..input.len(), barrier));
    result
}

fn code_blocks(input: &str) -> Vec<CodeRange<'_>> {
    let mut result = Vec::new();
    let mut lists = ListContext::default();
    let mut previous_blank = true;
    let mut offset = 0;
    while offset < input.len() {
        let line_end = code_line_end(input, offset);
        let line = &input[offset..line_end];
        let base = lists.observe(line, previous_blank);
        let block = code_block_at(input, offset..line_end, previous_blank, base);
        previous_blank = line.trim().is_empty();
        offset = block.map_or(line_end, |block| {
            result.push(block);
            block.end
        });
    }
    result
}

struct LineShape<'a> {
    content: &'a str,
    quotes: usize,
    indent: usize,
    trimmed: &'a str,
    list_width: usize,
}

impl<'a> LineShape<'a> {
    fn new(line: &'a str) -> Self {
        let (content, quotes) = strip_code_quotes(line);
        let indent = leading_spaces(content);
        let mut trimmed = &content[indent..];
        let list_width = code_list_prefix(trimmed);
        if list_width > 0 {
            trimmed = trimmed[list_width..].trim_start_matches(' ');
        }
        Self {
            content,
            quotes,
            indent,
            trimmed,
            list_width,
        }
    }
}

fn code_block_at(
    input: &str,
    line: std::ops::Range<usize>,
    previous_blank: bool,
    base: usize,
) -> Option<CodeRange<'_>> {
    let shape = LineShape::new(&input[line.clone()]);
    let base = if shape.quotes > 0 || shape.indent < base {
        0
    } else {
        base
    };
    let relative = shape.indent - base;
    let indented = relative >= 4 || (base == 0 && shape.content.starts_with('\t'));
    if previous_blank && shape.quotes == 0 && shape.list_width == 0 && indented {
        let end = indented_code_end(input, line.end, base);
        return Some(CodeRange {
            start: line.start,
            end,
            body_start: line.start,
            body_end: end,
            block: true,
            ..CodeRange::default()
        });
    }
    fenced_block_at(input, line, &shape, base)
}

fn fenced_block_at<'a>(
    input: &'a str,
    line: std::ops::Range<usize>,
    shape: &LineShape<'a>,
    base: usize,
) -> Option<CodeRange<'a>> {
    let width = code_fence_width(shape.trimmed);
    let relative = shape.indent - base;
    let marker = *shape.trimmed.as_bytes().first()?;
    if width < 3 || relative > 3 || (marker == b'`' && shape.trimmed[width..].contains('`')) {
        return None;
    }
    let block = CodeRange {
        start: line.start,
        end: input.len(),
        body_start: line.end,
        body_end: input.len(),
        indent: &shape.content[..shape.indent],
        language: shape.trimmed[width..].trim(),
        width,
        block: true,
        fenced: true,
        container: shape.quotes > 0 || shape.list_width > 0,
    };
    let list_indent = if shape.list_width > 0 {
        shape.indent + shape.list_width
    } else {
        base
    };
    let fence = Fence {
        quotes: shape.quotes,
        list_indent,
        marker,
    };
    Some(close_code_block(input, block, &fence))
}

fn indented_code_end(input: &str, start: usize, base: usize) -> usize {
    let prefix = " ".repeat(base + 4);
    let mut end = start;
    while end < input.len() {
        let next = code_line_end(input, end);
        let part = &input[end..next];
        let tab = base == 0 && part.starts_with('\t');
        if !part.trim().is_empty() && !part.starts_with(&prefix) && !tab {
            break;
        }
        end = next;
    }
    end
}

struct Fence {
    quotes: usize,
    list_indent: usize,
    marker: u8,
}

fn close_code_block<'a>(input: &'a str, mut block: CodeRange<'a>, fence: &Fence) -> CodeRange<'a> {
    let mut end = block.body_start;
    while end < input.len() {
        let next = code_line_end(input, end);
        match fence_line(&input[end..next], fence, block.width) {
            FenceLine::Leaves => {
                (block.end, block.body_end) = (end, end);
                return block;
            }
            FenceLine::Closes => {
                (block.end, block.body_end) = (next, end);
                return block;
            }
            FenceLine::Body => end = next,
        }
    }
    block
}

enum FenceLine {
    Leaves,
    Closes,
    Body,
}

fn fence_line(line: &str, fence: &Fence, width: usize) -> FenceLine {
    let (mut part, quotes) = strip_code_quotes(line);
    let mut leading = leading_spaces(part);
    let list_indent = fence.list_indent;
    if quotes < fence.quotes
        || (list_indent > 0 && !part.trim().is_empty() && leading < list_indent)
    {
        return FenceLine::Leaves;
    }
    if list_indent > 0 && leading >= list_indent {
        part = &part[list_indent..];
        leading -= list_indent;
    }
    let part = part.trim_start_matches(' ');
    let closing = code_fence_width(part);
    let closes = leading <= 3
        && closing >= width
        && part.as_bytes()[0] == fence.marker
        && part[closing..].trim().is_empty();
    if closes {
        FenceLine::Closes
    } else {
        FenceLine::Body
    }
}

fn strip_code_quotes(mut line: &str) -> (&str, usize) {
    let mut depth = 0;
    loop {
        let trimmed = line.trim_start_matches(' ');
        if line.len() - trimmed.len() > 3 || !trimmed.starts_with('>') {
            return (line, depth);
        }
        line = trimmed[1..]
            .strip_prefix(' ')
            .unwrap_or_else(|| &trimmed[1..]);
        depth += 1;
    }
}

fn code_list_prefix(line: &str) -> usize {
    let bytes = line.as_bytes();
    let marker_end = if bytes.len() > 1 && matches!(bytes[0], b'-' | b'*' | b'+') {
        1
    } else {
        let digits = bytes
            .iter()
            .take(9)
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits == 0 || !matches!(bytes.get(digits), Some(b'.' | b')')) {
            return 0;
        }
        digits + 1
    };
    if bytes.get(marker_end) == Some(&b' ') {
        marker_end + 1
    } else {
        0
    }
}

pub fn code_line_end(input: &str, start: usize) -> usize {
    input[start..]
        .find('\n')
        .map_or(input.len(), |end| start + end + 1)
}

fn code_fence_width(line: &str) -> usize {
    let Some(&first) = line
        .as_bytes()
        .first()
        .filter(|&&byte| byte == b'`' || byte == b'~')
    else {
        return 0;
    };
    line.bytes().take_while(|&byte| byte == first).count()
}

fn leading_spaces(text: &str) -> usize {
    text.len() - text.trim_start_matches(' ').len()
}

#[derive(Default)]
struct ListContext {
    indents: Vec<usize>,
}

impl ListContext {
    fn observe(&mut self, line: &str, previous_blank: bool) -> usize {
        if line.trim().is_empty() {
            return 0;
        }
        let (content, quotes) = strip_code_quotes(line);
        if quotes > 0 {
            self.indents.clear();
            return 0;
        }
        let indent = leading_spaces(content);
        let trimmed = &content[indent..];
        let marker = code_list_prefix(trimmed);
        while self.indents.last().is_some_and(|&last| indent < last) {
            if !previous_blank && marker == 0 && code_fence_width(trimmed) < 3 {
                return 0;
            }
            self.indents.pop();
        }
        let base = self.indents.last().copied().unwrap_or(0);
        if marker > 0 {
            self.indents
                .push(indent + list_content_offset(trimmed, marker));
        }
        base
    }
}

fn list_content_offset(line: &str, marker: usize) -> usize {
    let spaces = line.as_bytes()[marker - 1..]
        .iter()
        .take_while(|&&byte| byte == b' ')
        .count();
    marker - 1 + if spaces > 4 { 1 } else { spaces }
}

fn inline_code_ranges(
    input: &str,
    span: std::ops::Range<usize>,
    barrier: char,
) -> Vec<CodeRange<'_>> {
    let offset = span.start;
    let segment = &input[span];
    let runs = backtick_runs(segment.as_bytes());
    let closing = closing_runs(segment, &runs, barrier);
    let mut result = Vec::new();
    let mut index = 0;
    while index < runs.len() {
        let (start, end) = runs[index];
        match closing.get(&index) {
            Some(&close) if !markdown_escaped(segment.as_bytes(), start) => {
                result.push(CodeRange {
                    start: offset + start,
                    end: offset + runs[close].1,
                    body_start: offset + end,
                    body_end: offset + runs[close].0,
                    width: end - start,
                    ..CodeRange::default()
                });
                index = close + 1;
            }
            _ => index += 1,
        }
    }
    result
}

fn backtick_runs(input: &[u8]) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut index = 0;
    while index < input.len() {
        if input[index] == b'`' {
            let end = index
                + input[index..]
                    .iter()
                    .take_while(|&&byte| byte == b'`')
                    .count();
            runs.push((index, end));
            index = end;
        } else {
            index += 1;
        }
    }
    runs
}

fn closing_runs(input: &str, runs: &[(usize, usize)], barrier: char) -> HashMap<usize, usize> {
    let mut closing = HashMap::new();
    let mut next: HashMap<usize, usize> = HashMap::new();
    for (index, &(start, end)) in runs.iter().enumerate().rev() {
        if let Some(&(following, _)) = runs.get(index + 1) {
            let gap = &input[end..following];
            if gap.contains("\n\n") || gap.contains(barrier) {
                next.clear();
            }
        }
        if let Some(&close) = next.get(&(end - start)) {
            closing.insert(index, close);
        }
        next.insert(end - start, index);
    }
    closing
}
