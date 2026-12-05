use std::ops::Range;

use super::analysis::Container;
use super::{Edit, Glyphs};
use crate::escapes::markdown_escaped;
use crate::unicode::{is_east_asian_letter, is_punctuation};

pub(super) struct Run {
    pub(super) range: Range<usize>,
    byte: u8,
    quoted: bool,
    before: char,
    pub(super) after: char,
    pub(super) next: char,
}

impl Run {
    pub(super) fn new(source: &str, container: &Container, range: Range<usize>) -> Self {
        let line_start = range.start == container.range.start
            || container.line_starts.binary_search(&range.start).is_ok();
        let previous = source[..range.start].chars().next_back().unwrap_or('\n');
        let quoted = line_start && previous == '>' && range.start != container.range.start;
        let before = if line_start && !quoted {
            '\n'
        } else {
            previous
        };
        let mut rest = source[range.end..container.range.end].chars();
        let after = rest.next().unwrap_or(' ');
        let next = rest.next().unwrap_or(' ');
        Self {
            byte: source.as_bytes()[range.start],
            range,
            quoted,
            before,
            after,
            next,
        }
    }

    pub(super) const fn len(&self) -> usize {
        self.range.end - self.range.start
    }

    fn flanking(&self) -> Flanking {
        Flanking::new(self.byte, self.before, self.after)
    }

    fn can_open(&self) -> bool {
        match self.byte {
            b'*' => self.star().open,
            b'_' => self.flanking().open,
            _ => self.tilde_delimiter() && self.flanking().open,
        }
    }

    fn can_close(&self) -> bool {
        match self.byte {
            b'*' => self.star().close,
            _ => self.flanking().close,
        }
    }

    const fn digits(&self) -> bool {
        self.before.is_ascii_digit() && self.after.is_ascii_digit()
    }

    fn star(&self) -> Flanking {
        if self.digits() {
            return Flanking::default();
        }
        let mut flanking = self.flanking();
        flanking.close |= self.forced_close();
        flanking.open |= self.forced_open();
        flanking
    }

    fn forced_close(&self) -> bool {
        !self.flanking().close
            && !self.before.is_whitespace()
            && is_punctuation(self.before)
            && is_east_asian_letter(self.after)
    }

    fn forced_open(&self) -> bool {
        !self.flanking().open
            && !self.after.is_whitespace()
            && is_punctuation(self.after)
            && is_east_asian_letter(self.before)
    }

    fn underscore_close_blocked(&self) -> bool {
        self.flanking().close
            && matches!(self.after, '.' | '(')
            && self.next.is_ascii_alphanumeric()
    }

    const fn tilde_delimiter(&self) -> bool {
        self.len() == 2 && self.before != '~'
    }
}

#[derive(Default, Clone, Copy)]
struct Flanking {
    open: bool,
    close: bool,
}

impl Flanking {
    fn new(byte: u8, before: char, after: char) -> Self {
        let left = left_flanking(before, after);
        let right = right_flanking(before, after);
        if byte != b'_' {
            return Self {
                open: left,
                close: right,
            };
        }
        Self {
            open: left && (!right || is_punctuation(before)),
            close: right && (!left || is_punctuation(after)),
        }
    }
}

fn left_flanking(before: char, after: char) -> bool {
    !after.is_whitespace()
        && (!is_punctuation(after) || before.is_whitespace() || is_punctuation(before))
}

fn right_flanking(before: char, after: char) -> bool {
    !before.is_whitespace()
        && (!is_punctuation(before) || after.is_whitespace() || is_punctuation(after))
}

pub(super) fn forcing_edits(
    source: &str,
    runs: &[Run],
    literals: &[Range<usize>],
    glyphs: Glyphs,
) -> Vec<Edit> {
    let bytes = source.as_bytes();
    let delimiter = |index: Option<usize>| {
        index
            .and_then(|index| bytes.get(index))
            .is_some_and(|byte| matches!(byte, b'_' | b'~'))
    };
    let runs: Vec<&Run> = runs
        .iter()
        .filter(|run| !inside(literals, run.range.start))
        .collect();
    let unmatched = unmatched_tildes(&runs);
    let mut edits = Vec::new();
    for (index, run) in runs.iter().enumerate() {
        if run.quoted {
            edits.push(Edit::Insert(run.range.start, glyphs.stand_in.to_string()));
        }
        if escape_run(run) || unmatched[index] {
            edits.extend(run.range.clone().map(Edit::Escape));
        } else if run.byte == b'*' && run.forced_close() {
            if delimiter(run.range.start.checked_sub(1)) {
                edits.push(Edit::Insert(
                    run.range.start,
                    format!("{}{}", glyphs.stand_in, glyphs.marker),
                ));
            } else {
                edits.push(Edit::Marker(run.range.start));
            }
        } else if run.byte == b'*' && run.forced_open() {
            if delimiter(Some(run.range.end)) {
                edits.push(Edit::Insert(
                    run.range.end,
                    format!("{}{}", glyphs.marker, glyphs.stand_in),
                ));
            } else {
                edits.push(Edit::Marker(run.range.end));
            }
        }
    }
    edits
}

fn unmatched_tildes(runs: &[&Run]) -> Vec<bool> {
    let mut openers = Vec::new();
    let mut unmatched = vec![false; runs.len()];
    for (index, run) in runs.iter().enumerate() {
        if run.byte != b'~' || !run.tilde_delimiter() {
            continue;
        }
        let flanking = run.flanking();
        if flanking.close && openers.pop().is_some() {
            continue;
        }
        if flanking.open {
            openers.push(index);
        } else {
            unmatched[index] = true;
        }
    }
    for index in openers {
        unmatched[index] = true;
    }
    unmatched
}

fn escape_run(run: &Run) -> bool {
    match run.byte {
        b'*' => run.digits(),
        b'_' => run.underscore_close_blocked(),
        _ => run.len() == 1 || (run.len() == 2 && run.before == '~'),
    }
}

fn inside(spans: &[Range<usize>], position: usize) -> bool {
    let after = spans.partition_point(|span| span.start <= position);
    after
        .checked_sub(1)
        .is_some_and(|index| spans[index].contains(&position))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Opener {
    byte: u8,
    pub(super) width: usize,
    closes: bool,
}

pub(super) struct OpenerSet {
    candidates: Vec<(Opener, usize)>,
    expiries: Vec<(usize, Opener)>,
    added: usize,
    expired: usize,
    counts: Vec<(Opener, usize)>,
}

impl OpenerSet {
    pub(super) fn new(source: &str, runs: &[Run], links: &[Range<usize>]) -> Self {
        let mut candidates = Vec::new();
        let mut expiries = Vec::new();
        let mut pending = links.iter().peekable();
        let mut enclosing: Vec<&Range<usize>> = Vec::new();
        for run in runs
            .iter()
            .filter(|run| run.can_open() && !closed_tilde(source, run))
        {
            let opener = Opener {
                byte: run.byte,
                width: run.len() % 3,
                closes: run.can_close(),
            };
            candidates.push((opener, run.range.end));
            let position = run.range.start;
            while let Some(link) = pending.next_if(|link| link.start <= position) {
                enclosing.push(link);
            }
            while enclosing.pop_if(|link| link.end <= position).is_some() {}
            expiries.extend(enclosing.last().map(|link| (link.end, opener)));
        }
        expiries.sort_by_key(|&(end, _)| end);
        Self {
            candidates,
            expiries,
            added: 0,
            expired: 0,
            counts: Vec::new(),
        }
    }

    pub(super) fn active(&mut self, start: usize) -> Vec<Opener> {
        while let Some(&(opener, _)) = self
            .candidates
            .get(self.added)
            .filter(|&&(_, end)| end <= start)
        {
            self.count(opener, true);
            self.added += 1;
        }
        while let Some(&(_, opener)) = self
            .expiries
            .get(self.expired)
            .filter(|&&(end, _)| end <= start)
        {
            self.count(opener, false);
            self.expired += 1;
        }
        self.counts
            .iter()
            .filter(|&&(_, count)| count > 0)
            .map(|&(opener, _)| opener)
            .collect()
    }

    pub(super) fn count(&mut self, opener: Opener, add: bool) {
        let index = self
            .counts
            .iter()
            .position(|&(known, _)| known == opener)
            .unwrap_or_else(|| {
                self.counts.push((opener, 0));
                self.counts.len() - 1
            });
        let count = &mut self.counts[index].1;
        *count = if add { *count + 1 } else { *count - 1 };
    }
}

fn closed_tilde(source: &str, run: &Run) -> bool {
    if run.byte != b'~' {
        return false;
    }
    let bytes = source.as_bytes();
    let mut scan = run.range.end;
    while let Some(offset) = bytes[scan..]
        .iter()
        .position(|&byte| matches!(byte, b'~' | b'\n'))
    {
        let index = scan + offset;
        if bytes[index] == b'\n' {
            return false;
        }
        let end = index
            + bytes[index..]
                .iter()
                .take_while(|&&byte| byte == b'~')
                .count();
        scan = end;
        if end - index > run.len() {
            return false;
        }
        match bytes[index - 1] {
            b'\\' if end - index == 1 && escapes_next(bytes, run.range.end, index) => continue,
            b' ' | b'\t' | b'\\' => return false,
            _ => {}
        }
        let before = source[..index].chars().next_back().unwrap_or(' ');
        let after = source[end..]
            .chars()
            .next()
            .filter(|&ch| ch != '\n')
            .unwrap_or(' ');
        let closer = Flanking::new(b'~', before, after);
        if !closer.close {
            return false;
        }
        let rule_of_three = (run.can_close() || closer.open)
            && (run.len() + end - index).is_multiple_of(3)
            && !(end - index).is_multiple_of(3);
        return !rule_of_three
            && end - index == run.len()
            && plain_inline(&bytes[run.range.end..index]);
    }
    false
}

fn escapes_next(bytes: &[u8], from: usize, index: usize) -> bool {
    let slashes = bytes[from..index]
        .iter()
        .rev()
        .take_while(|&&byte| byte == b'\\')
        .count();
    slashes % 2 == 1
}

fn plain_inline(inner: &[u8]) -> bool {
    let mut index = 0;
    while let Some(&byte) = inner.get(index) {
        if byte == b'\\' && index + 1 < inner.len() {
            index += 2;
            continue;
        }
        if matches!(
            byte,
            b'`' | b'!' | b'[' | b']' | b'<' | b'*' | b'_' | b'~' | b':' | b'\n'
        ) {
            return false;
        }
        index += 1;
    }
    true
}

pub(super) fn cut_at_closer(source: &str, span: Range<usize>, openers: &[Opener]) -> usize {
    let tail = source[span.end..]
        .find(|ch: char| !matches!(ch, '*' | '_' | '~'))
        .map_or(source.len(), |offset| {
            let next = span.end + offset;
            next + source[next..].chars().next().map_or(0, char::len_utf8)
        });
    let line = &source[span.start..tail];
    let bytes = line.as_bytes();
    let limit = span.end - span.start;
    let mut index = 0;
    while let Some(offset) = bytes[index..limit]
        .iter()
        .position(|byte| matches!(byte, b'*' | b'_' | b'~'))
    {
        let start = index + offset;
        let byte = bytes[start];
        let end = start
            + bytes[start..]
                .iter()
                .take_while(|&&next| next == byte)
                .count();
        let run = DelimiterRun {
            byte,
            range: start..end,
            escaped: markdown_escaped(bytes, start),
            before: line[..start].chars().next_back().unwrap_or(' '),
            after: line[end..].chars().next().unwrap_or(' '),
        };
        let cut = openers
            .iter()
            .filter(|opener| opener.byte == byte)
            .filter_map(|&opener| run.first_closer(opener, limit))
            .min();
        if let Some(cut) = cut {
            return span.start + cut;
        }
        index = end.min(limit);
    }
    span.end
}

struct DelimiterRun {
    byte: u8,
    range: Range<usize>,
    escaped: bool,
    before: char,
    after: char,
}

impl DelimiterRun {
    fn first_closer(&self, opener: Opener, limit: usize) -> Option<usize> {
        let start = self.range.start;
        if !self.escaped && self.closes(opener, self.before, start) {
            return Some(start);
        }
        (start + 1..self.range.end.min(limit))
            .take(3)
            .find(|&index| self.closes(opener, char::from(self.byte), index))
    }

    fn closes(&self, opener: Opener, before: char, index: usize) -> bool {
        let length = self.range.end - index;
        let closer = Flanking::new(opener.byte, before, self.after);
        let blocked = (opener.closes || closer.open)
            && (opener.width + length).is_multiple_of(3)
            && !length.is_multiple_of(3);
        closer.close && !blocked
    }
}
