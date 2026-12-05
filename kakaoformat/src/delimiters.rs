mod analysis;
mod lines;
mod runs;
mod tables;
#[cfg(test)]
mod tests;

use std::ops::{Range, RangeInclusive};

use pulldown_cmark::Options;

use self::analysis::{
    Analysis, backtick_fence_line, lazy_underline, tabbed_footnote_block, url_escapes,
};
use self::lines::{lone_carriage_returns, task_edits};
use self::runs::forcing_edits;
use self::tables::{continuation_edits, table_edits};

pub fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_FOOTNOTES
}

const URL_ESCAPED: &[u8] = b"*_~[]!&";
const BACKTICK_ENTITY: &str = "&#96;";
const STAND_INS: [char; 4] = ['\u{2e3a}', '\u{2e3b}', '\u{a673}', '\u{2e3f}'];
const CARRIAGE: char = '\u{c}';
const PRIVATE_USE: RangeInclusive<char> = '\u{e000}'..='\u{f8ff}';
const PRIVATE_WORDS: usize = 100;

#[derive(Clone, Copy)]
pub struct Glyphs {
    pub(crate) sentinel: char,
    pub(crate) marker: char,
    pub(crate) stand_in: char,
    pub(crate) carriage: Option<char>,
}

struct Seen {
    private: [u64; PRIVATE_WORDS],
    stand_ins: [bool; STAND_INS.len()],
    carriage: bool,
}

fn private_bit(ch: char) -> Option<usize> {
    PRIVATE_USE
        .contains(&ch)
        .then(|| (u32::from(ch) - u32::from(*PRIVATE_USE.start())) as usize)
}

impl Seen {
    fn of(input: &str) -> Self {
        let mut seen = Self {
            private: [0; PRIVATE_WORDS],
            stand_ins: [false; STAND_INS.len()],
            carriage: false,
        };
        for ch in input.chars().filter(|&ch| !ch.is_ascii() || ch == CARRIAGE) {
            seen.note(ch);
        }
        seen
    }

    fn note(&mut self, ch: char) {
        if ch == CARRIAGE {
            self.carriage = true;
        } else if let Some(bit) = private_bit(ch) {
            self.private[bit / 64] |= 1_u64 << (bit % 64);
        } else if let Some(index) = STAND_INS.iter().position(|&stand_in| stand_in == ch) {
            self.stand_ins[index] = true;
        }
    }

    fn free_private(&self) -> impl Iterator<Item = char> + '_ {
        PRIVATE_USE.filter(|&ch| {
            private_bit(ch).is_some_and(|bit| self.private[bit / 64] & (1_u64 << (bit % 64)) == 0)
        })
    }

    fn free_stand_in(&self) -> Option<char> {
        STAND_INS
            .into_iter()
            .zip(self.stand_ins)
            .find_map(|(ch, seen)| (!seen).then_some(ch))
    }
}

impl Glyphs {
    pub(crate) fn pick(input: &str) -> Option<Self> {
        let seen = Seen::of(input);
        let mut private = seen.free_private();
        let sentinel = private.next()?;
        let marker = private.next()?;
        Some(Self {
            sentinel,
            marker,
            stand_in: seen.free_stand_in()?,
            carriage: (!seen.carriage).then_some(CARRIAGE),
        })
    }

    pub(crate) fn visible(self, ch: char) -> Option<char> {
        if ch == self.marker || ch == self.stand_in {
            None
        } else if Some(ch) == self.carriage {
            Some('\r')
        } else {
            Some(ch)
        }
    }
}

pub struct Normalized {
    pub(crate) text: String,
    segments: Vec<Segment>,
    source_len: usize,
    base: Option<Box<Self>>,
}

#[derive(Clone, Copy)]
struct Segment {
    edited: usize,
    original: usize,
    len: usize,
}

impl Normalized {
    pub(crate) fn original(&self, edited: usize) -> usize {
        let position = self.staged(edited);
        self.base
            .as_ref()
            .map_or(position, |base| base.original(position))
    }

    fn staged(&self, edited: usize) -> usize {
        let index = self
            .segments
            .partition_point(|segment| segment.edited <= edited);
        let Some(segment) = index.checked_sub(1).map(|index| self.segments[index]) else {
            return self
                .segments
                .first()
                .map_or(self.source_len, |segment| segment.original);
        };
        if edited < segment.edited + segment.len {
            return segment.original + (edited - segment.edited);
        }
        self.segments
            .get(index)
            .map_or(self.source_len, |next| next.original)
    }
}

enum Edit {
    Insert(usize, String),
    Replace(Range<usize>, &'static str),
    Substitute(usize, char),
    Escape(usize),
    Marker(usize),
}

impl Edit {
    const fn key(&self) -> (usize, bool) {
        match self {
            Self::Insert(position, _) => (*position, false),
            Self::Replace(range, _) => (range.start, false),
            Self::Substitute(position, _) | Self::Escape(position) | Self::Marker(position) => {
                (*position, true)
            }
        }
    }
}

pub fn normalize(source: &str, glyphs: Glyphs) -> Normalized {
    let carriages = glyphs
        .carriage
        .filter(|_| source.contains('\r'))
        .map(|carriage| {
            apply(
                source,
                &lone_carriage_returns(source, carriage, glyphs.marker),
                glyphs.marker,
            )
        });
    let text = carriages
        .as_ref()
        .map_or(source, |stage| stage.text.as_str());
    let tasks = text
        .contains('[')
        .then(|| apply(text, &task_edits(text, glyphs.marker), glyphs.marker));
    let mut normalized = normalize_stage(
        tasks.as_ref().map_or(text, |stage| stage.text.as_str()),
        glyphs,
    );
    normalized.base = match tasks {
        Some(mut tasks) => {
            tasks.base = carriages.map(Box::new);
            Some(Box::new(tasks))
        }
        None => carriages.map(Box::new),
    };
    normalized
}

fn normalize_stage(source: &str, glyphs: Glyphs) -> Normalized {
    let marker = glyphs.marker;
    let analysis = Analysis::new(source);
    let mut edits = Vec::new();
    for container in &analysis.containers {
        let runs = analysis.runs(container);
        let literals = analysis.literal_urls(container, &runs);
        edits.extend(forcing_edits(source, &runs, &literals, glyphs));
        for span in &literals {
            let fence = backtick_fence_line(source, container, span.start);
            edits.extend(url_escapes(source.as_bytes(), span.clone(), fence));
        }
        let (table, delimiter) = table_edits(source, container);
        if container.paragraph {
            edits.extend(
                continuation_edits(source, container, false)
                    .into_iter()
                    .filter(|edit| !matches!(edit, Edit::Marker(position) if Some(*position) == delimiter)),
            );
        } else {
            edits.extend(lazy_underline(source, container));
        }
        edits.extend(table);
    }
    edits.extend(
        analysis
            .footnotes
            .iter()
            .filter_map(|&start| tabbed_footnote_block(source, start)),
    );
    edits.sort_by_key(Edit::key);
    apply(source, &edits, marker)
}

fn apply(source: &str, edits: &[Edit], marker: char) -> Normalized {
    let mut text = String::with_capacity(source.len() + edits.len() * 4);
    let mut segments = Vec::new();
    let mut last = 0;
    for edit in edits {
        let (position, _) = edit.key();
        if position < last {
            continue;
        }
        copy(source, last..position, &mut text, &mut segments);
        last = position;
        match edit {
            Edit::Insert(_, value) => text.push_str(value),
            Edit::Replace(range, value) => {
                text.push_str(value);
                last = range.end;
            }
            Edit::Substitute(_, value) => {
                text.push(*value);
                last += 1;
            }
            Edit::Escape(_) => text.push('\\'),
            Edit::Marker(_) => text.push(marker),
        }
    }
    copy(source, last..source.len(), &mut text, &mut segments);
    Normalized {
        text,
        segments,
        source_len: source.len(),
        base: None,
    }
}

fn copy(source: &str, range: Range<usize>, text: &mut String, segments: &mut Vec<Segment>) {
    if range.is_empty() {
        return;
    }
    segments.push(Segment {
        edited: text.len(),
        original: range.start,
        len: range.len(),
    });
    text.push_str(&source[range]);
}
