use super::Edit;
use super::analysis::Container;
use super::lines::checkbox;
use crate::escapes::markdown_escaped;

pub(super) fn table_edits(source: &str, container: &Container) -> (Vec<Edit>, Option<usize>) {
    if container.line_starts.len() < 2 {
        return (Vec::new(), None);
    }
    let starts = &container.line_starts;
    let lines: Vec<&str> = starts
        .iter()
        .map(|&start| line_from(source, start))
        .collect();
    let Some((header, columns)) = table_delimiter(source, container, &lines) else {
        return (Vec::new(), None);
    };
    let line = lines[header];
    let (cells, pipe_end) = header_cells(line);
    if row_cells(line) > columns || cells > columns || (!container.paragraph && header > 0) {
        return (delimiter_pipe_escapes(source, &starts[header + 1..]), None);
    }
    let mut edits = if container.paragraph {
        Vec::new()
    } else {
        continuation_edits(source, container, true)
    };
    if header == 0 && container.nested && checkbox(line) {
        edits.push(Edit::Escape(starts[0]));
    }
    edits.extend(
        starts[header + 2..]
            .iter()
            .filter_map(|&start| escaped_terminator(source, start)),
    );
    edits.extend(delimiter_row(starts[header + 1], lines[header + 1]));
    let start = starts[header];
    if header > 0 && !line.starts_with('|') {
        edits.push(Edit::Insert(start, "|".to_owned()));
    }
    if cells < columns || !line.contains('|') {
        let missing = columns - cells + usize::from(!pipe_end);
        let end = start + line.trim_end_matches([' ', '\t', '\r']).len();
        edits.push(Edit::Insert(end, " |".repeat(missing)));
    }
    edits.extend(
        starts
            .iter()
            .zip(&lines)
            .skip(header + 2)
            .filter_map(|(&start, line)| body_row(start, line)),
    );
    (edits, Some(starts[header + 1]))
}

fn delimiter_row(start: usize, line: &str) -> Vec<Edit> {
    let mut edits = Vec::new();
    if !line.contains('|') || list_marker(line) {
        edits.push(Edit::Insert(start, "|".to_owned()));
    }
    let content = line.trim_end_matches('\r').len();
    let trimmed = line.trim_end_matches([' ', '\t', '\r']).len();
    if line[trimmed..content].contains('\t') {
        edits.push(Edit::Replace(start + trimmed..start + content, ""));
    }
    edits
}

fn table_delimiter(source: &str, container: &Container, lines: &[&str]) -> Option<(usize, usize)> {
    (1..lines.len()).find_map(|index| {
        let columns = if !container.nested && indented_rule(source, container.line_starts[index]) {
            (index + 1 < lines.len()).then_some(1)
        } else {
            delimiter_columns(lines[index])
        };
        columns.map(|columns| (index - 1, columns))
    })
}

fn body_row(start: usize, line: &str) -> Option<Edit> {
    if line.trim_matches([' ', '\t', '\r']) == "|" {
        Some(Edit::Insert(start, "|".to_owned()))
    } else {
        row_interrupt(line).then_some(Edit::Marker(start))
    }
}

pub(super) fn continuation_edits(
    source: &str,
    container: &Container,
    underline: bool,
) -> Vec<Edit> {
    let interrupts = |begin: usize| {
        row_interrupt(line_from(source, begin)) || setext_underline(line_from(source, begin))
    };
    let prefix = if container.nested {
        container_prefix(source, container.line_starts[0])
    } else {
        String::new()
    };
    let first = container
        .line_starts
        .first()
        .copied()
        .unwrap_or(container.range.start);
    let end = container.range.end.min(source.len());
    let body_end = source[..end].trim_end_matches('\n').len().max(first);
    let last_begin = source[first..body_end]
        .rfind('\n')
        .map_or(first, |offset| first + offset + 1);
    let mut edits = Vec::new();
    for (offset, _) in source[first..end].match_indices('\n') {
        let begin = first + offset + 1;
        if begin >= end {
            break;
        }
        let marks = source.as_bytes()[begin..end]
            .iter()
            .take_while(|&&byte| matches!(byte, b' ' | b'\t' | b'>'))
            .count();
        edits.push(Edit::Insert(begin, prefix.clone()));
        edits.push(Edit::Replace(begin..begin + marks, ""));
        let last = begin >= last_begin;
        let rule = setext_rule(line_from(source, begin + marks));
        if ((marks > 0 && interrupts(begin + marks)) || rule) && !(underline && last) {
            edits.push(Edit::Marker(begin + marks));
        }
    }
    edits
}

fn escaped_terminator(source: &str, start: usize) -> Option<Edit> {
    let line = line_from(source, start).trim_end_matches([' ', '\t', '\r']);
    let pipe = line.len().checked_sub(1)?;
    (line.ends_with('|') && markdown_escaped(line.as_bytes(), pipe))
        .then(|| Edit::Replace(start + pipe - 1..start + pipe + 1, "\\\\"))
}

pub(super) fn setext_rule(line: &str) -> bool {
    let line = line.trim_end_matches([' ', '\t', '\r']);
    !line.is_empty()
        && (line.bytes().all(|byte| byte == b'=') || line.bytes().all(|byte| byte == b'-'))
}

fn setext_underline(line: &str) -> bool {
    let line = line.trim_end_matches([' ', '\t', '\r']);
    !line.is_empty() && line.bytes().all(|byte| byte == b'=')
}

fn delimiter_pipe_escapes(source: &str, starts: &[usize]) -> Vec<Edit> {
    starts
        .iter()
        .filter(|&&start| delimiter_columns(line_from(source, start)).is_some())
        .filter_map(|&start| {
            let line = line_from(source, start).as_bytes();
            (0..line.len())
                .find(|&index| line[index] == b'|' && !markdown_escaped(line, index))
                .map(|index| Edit::Escape(start + index))
        })
        .collect()
}

pub(super) fn row_interrupt(line: &str) -> bool {
    let bytes = line.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    let rest = |index: usize| {
        bytes
            .get(index)
            .is_none_or(|&byte| matches!(byte, b' ' | b'\t' | b'\r'))
    };
    let digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let run = bytes.iter().take_while(|&&byte| byte == first).count();
    match first {
        b'-' | b'*' | b'+' if rest(1) => true,
        b'-' | b'*' | b'_' => horizontal_rule(line, first),
        b'>' | b'<' => true,
        b'[' => bytes.get(1) == Some(&b'^'),
        b'#' => run <= 6 && rest(run),
        b'`' | b'~' => run >= 3,
        b'0'..=b'9' => {
            digits <= 9 && matches!(bytes.get(digits), Some(b'.' | b')')) && rest(digits + 1)
        }
        _ => false,
    }
}

pub(super) fn list_marker(line: &str) -> bool {
    let bytes = line.as_bytes();
    let rest = |index: usize| {
        bytes
            .get(index)
            .is_none_or(|&byte| matches!(byte, b' ' | b'\t' | b'\r'))
    };
    let digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    match bytes.first() {
        Some(b'-' | b'*' | b'+') => rest(1),
        Some(b'0'..=b'9') => {
            digits <= 9 && matches!(bytes.get(digits), Some(b'.' | b')')) && rest(digits + 1)
        }
        _ => false,
    }
}

fn horizontal_rule(line: &str, marker: u8) -> bool {
    let line = line.trim_end_matches(['\r']);
    line.bytes()
        .all(|byte| byte == marker || byte == b' ' || byte == b'\t')
        && line.bytes().filter(|&byte| byte == marker).count() >= 3
}

fn header_cells(line: &str) -> (usize, bool) {
    let bytes = line.trim_matches([' ', '\t', '\r']).as_bytes();
    let separators: Vec<usize> = (0..bytes.len())
        .filter(|&index| bytes[index] == b'|' && (index == 0 || bytes[index - 1] != b'\\'))
        .collect();
    let leading = separators.first() == Some(&0);
    let trailing = separators
        .last()
        .is_some_and(|&index| index + 1 == bytes.len());
    let cells = separators.len() - usize::from(leading) + usize::from(!trailing);
    (cells, trailing)
}

fn row_cells(line: &str) -> usize {
    let line = line.trim_matches([' ', '\t', '\r']);
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    if line.is_empty() {
        return 0;
    }
    let bytes = line.as_bytes();
    1 + (0..bytes.len())
        .filter(|&index| bytes[index] == b'|' && (index == 0 || bytes[index - 1] != b'\\'))
        .count()
}

fn delimiter_columns(line: &str) -> Option<usize> {
    let line = line.trim_end_matches('\r');
    let allowed = line
        .bytes()
        .all(|byte| matches!(byte, b' ' | b'\t' | b'-' | b'|' | b':'));
    if !allowed || line.bytes().all(|byte| byte == b'-') {
        return None;
    }
    let mut columns: Vec<&str> = line.split('|').collect();
    if columns
        .first()
        .is_some_and(|column| column.trim().is_empty())
    {
        columns.remove(0);
    }
    if columns
        .last()
        .is_some_and(|column| column.trim().is_empty())
    {
        columns.pop();
    }
    let valid = !columns.is_empty()
        && columns.iter().all(|column| {
            let column = column.trim();
            let column = column.strip_prefix(':').unwrap_or(column);
            let column = column.strip_suffix(':').unwrap_or(column);
            !column.is_empty() && column.bytes().all(|byte| byte == b'-')
        });
    valid.then_some(columns.len())
}

fn indent_width(source: &str, start: usize) -> usize {
    source[line_begin(source, start)..start]
        .chars()
        .map(|ch| if ch == '\t' { 4 } else { 1 })
        .sum()
}

fn indented_rule(source: &str, start: usize) -> bool {
    let line = line_from(source, start).trim_end_matches([' ', '\t', '\r']);
    indent_width(source, start) > 3 && !line.is_empty() && line.bytes().all(|byte| byte == b'-')
}

fn line_begin(source: &str, position: usize) -> usize {
    source[..position].rfind('\n').map_or(0, |index| index + 1)
}

pub(super) fn line_from(source: &str, start: usize) -> &str {
    let end = source[start..]
        .find('\n')
        .map_or(source.len(), |end| start + end);
    &source[start..end]
}

pub(super) fn container_prefix(source: &str, content: usize) -> String {
    let text = &source[line_begin(source, content)..content];
    let label = text
        .find("[^")
        .filter(|&label| text[label..].contains("]:"));
    let outer = label.map_or(text, |label| &text[..label]);
    let mut prefix: String = outer
        .chars()
        .map(|ch| if ch == '>' || ch == '\t' { ch } else { ' ' })
        .collect();
    if label.is_some() {
        prefix.push_str("    ");
    }
    prefix
}
