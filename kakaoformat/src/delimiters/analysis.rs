use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};

use super::runs::{OpenerSet, Run, cut_at_closer};
use super::tables::{container_prefix, line_from, list_marker};
use super::{BACKTICK_ENTITY, Edit, URL_ESCAPED, options};
use crate::escapes::markdown_escaped;
use crate::links::{literal_url_stop_from, literal_url_tail};

pub(super) fn tabbed_footnote_block(source: &str, start: usize) -> Option<Edit> {
    let line = line_from(source, start);
    let colon = start + line.find("]:")? + 2;
    let rest = &source[colon..start + line.len()];
    let content = rest.trim_start_matches([' ', '\t']);
    let padding = rest.len() - content.len();
    if !rest[..padding].contains('\t') {
        return None;
    }
    Some(if list_marker(content) {
        Edit::Marker(colon + padding)
    } else {
        Edit::Replace(colon..colon + padding, "")
    })
}

pub(super) fn lazy_underline(source: &str, container: &Container) -> Option<Edit> {
    if !container.nested {
        return None;
    }
    let body = source[container.range.clone()].trim_end_matches(['\n', '\r']);
    let begin = container.range.start + body.rfind('\n')? + 1;
    let marks = source.as_bytes()[begin..]
        .iter()
        .take_while(|&&byte| matches!(byte, b' ' | b'\t' | b'>'))
        .count();
    let prefix = container_prefix(source, *container.line_starts.first()?);
    lazy(&source[begin..begin + marks], &prefix).then_some(Edit::Marker(begin + marks))
}

fn lazy(marks: &str, prefix: &str) -> bool {
    let quotes = |text: &str| text.bytes().filter(|&byte| byte == b'>').count();
    let indent = |text: &str| {
        let tail = text.rsplit('>').next().unwrap_or_default();
        let width: usize = tail.chars().map(|ch| if ch == '\t' { 4 } else { 1 }).sum();
        if text.contains('>') {
            width.saturating_sub(1)
        } else {
            width
        }
    };
    quotes(marks) < quotes(prefix)
        || (quotes(marks) == quotes(prefix) && indent(marks) < indent(prefix).min(4))
}

pub(super) fn backtick_fence_line(source: &str, container: &Container, position: usize) -> bool {
    let line = container
        .line_starts
        .partition_point(|&start| start <= position);
    let begin = line
        .checked_sub(1)
        .map_or(container.range.start, |line| container.line_starts[line]);
    source[begin..position]
        .trim_start_matches([' ', '\t', '>'])
        .starts_with("```")
}

pub(super) fn url_escapes(
    source: &[u8],
    span: Range<usize>,
    fence: bool,
) -> impl Iterator<Item = Edit> {
    let trailing = span.end - 1;
    let mut escaped_next = markdown_escaped(source, span.start);
    span.filter_map(move |index| {
        let byte = source[index];
        let escaped = escaped_next;
        escaped_next = byte == b'\\' && !escaped;
        if byte == b'`' {
            return (!escaped).then_some(if fence {
                Edit::Escape(index)
            } else {
                Edit::Replace(index..index + 1, BACKTICK_ENTITY)
            });
        }
        let special = URL_ESCAPED.contains(&byte) || (byte == b'\\' && index == trailing);
        (special && !escaped).then_some(Edit::Escape(index))
    })
}

pub(super) struct Container {
    pub(super) range: Range<usize>,
    pub(super) line_starts: Vec<usize>,
    pub(super) nested: bool,
    pub(super) paragraph: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    Inline(usize),
    Item(Option<usize>),
    Nesting,
    Other,
}

pub(super) struct Analysis<'a> {
    pub(super) source: &'a str,
    pub(super) raw: Vec<bool>,
    pub(super) containers: Vec<Container>,
    links: Vec<Range<usize>>,
    pub(super) footnotes: Vec<usize>,
}

impl<'a> Analysis<'a> {
    pub(super) fn new(source: &'a str) -> Self {
        let mut analysis = Self {
            source,
            raw: vec![false; source.len()],
            containers: Vec::new(),
            links: Vec::new(),
            footnotes: Vec::new(),
        };
        let mut walk = Walk::default();
        let options = options().difference(Options::ENABLE_TABLES);
        for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
            analysis.observe(&event, range, &mut walk);
        }
        analysis
    }

    fn observe(&mut self, event: &Event<'_>, range: Range<usize>, walk: &mut Walk) {
        if matches!(event, Event::Start(Tag::FootnoteDefinition(_))) {
            self.footnotes.push(range.start);
        }
        if self.open_block(event, &range, walk) {
            return;
        }
        if block_end(event) {
            walk.contexts.pop();
            return;
        }
        let Some(container) = self.inline_container(&range, walk) else {
            return;
        };
        self.note_line_start(container, &range, walk);
        self.observe_inline(event, range, walk);
    }

    fn open_block(&mut self, event: &Event<'_>, range: &Range<usize>, walk: &mut Walk) -> bool {
        let Some(context) = block_start(event) else {
            return false;
        };
        let paragraph = matches!(event, Event::Start(Tag::Paragraph));
        if let Some(Context::Item(open)) = walk.contexts.last_mut() {
            *open = None;
        }
        let context = if context == Context::Inline(0) {
            let nested = walk
                .contexts
                .iter()
                .any(|context| matches!(context, Context::Item(_) | Context::Nesting));
            self.containers.push(Container {
                range: range.clone(),
                line_starts: Vec::new(),
                nested,
                paragraph,
            });
            walk.line_start = true;
            Context::Inline(self.containers.len() - 1)
        } else {
            context
        };
        walk.contexts.push(context);
        true
    }

    fn inline_container(&mut self, range: &Range<usize>, walk: &mut Walk) -> Option<usize> {
        match walk.contexts.last_mut()? {
            Context::Inline(index) => Some(*index),
            Context::Item(Some(index)) => {
                let container = &mut self.containers[*index];
                container.range.end = container.range.end.max(range.end);
                Some(*index)
            }
            Context::Item(open @ None) => {
                self.containers.push(Container {
                    range: range.clone(),
                    line_starts: Vec::new(),
                    nested: true,
                    paragraph: true,
                });
                walk.line_start = true;
                *open = Some(self.containers.len() - 1);
                *open
            }
            Context::Nesting | Context::Other => None,
        }
    }

    fn note_line_start(&mut self, container: usize, range: &Range<usize>, walk: &mut Walk) {
        if walk.line_start {
            let escaped = range.start > 0 && markdown_escaped(self.source.as_bytes(), range.start);
            let start = if escaped {
                range.start - 1
            } else {
                range.start
            };
            self.containers[container].line_starts.push(start);
        }
        walk.line_start = false;
    }

    fn observe_inline(&mut self, event: &Event<'_>, range: Range<usize>, walk: &mut Walk) {
        let source = self.source;
        match event {
            Event::SoftBreak | Event::HardBreak => walk.line_start = true,
            Event::Start(Tag::Link {
                link_type: LinkType::Autolink | LinkType::Email,
                ..
            }) => walk.literal += 1,
            Event::End(TagEnd::Link) if walk.autolinks.last() == Some(&true) => walk.literal -= 1,
            Event::Start(Tag::Link { .. } | Tag::Image { .. }) => self.links.push(range),
            Event::Start(Tag::Emphasis) => self.mark_delimiters(range, 1),
            Event::Start(Tag::Strong) => self.mark_delimiters(range, 2),
            Event::Start(Tag::Strikethrough) => {
                let width = source.as_bytes()[range.clone()]
                    .iter()
                    .take_while(|&&byte| byte == b'~')
                    .count();
                self.mark_delimiters(range, width.min(2));
            }
            Event::Text(text) if walk.literal == 0 && source[range.clone()] == **text => {
                self.raw[range].fill(true);
            }
            _ => {}
        }
        track_links(event, walk);
    }

    fn mark_delimiters(&mut self, range: Range<usize>, width: usize) {
        self.raw[range.start..range.start + width].fill(true);
        self.raw[range.end - width..range.end].fill(true);
    }

    pub(super) fn runs(&self, container: &Container) -> Vec<Run> {
        let source = self.source;
        let bytes = source.as_bytes();
        let mut runs = Vec::new();
        let mut index = container.range.start;
        while index < container.range.end {
            let byte = bytes[index];
            if !self.raw[index]
                || !matches!(byte, b'*' | b'_' | b'~')
                || markdown_escaped(bytes, index)
            {
                index += 1;
                continue;
            }
            let end = index
                + bytes[index..container.range.end]
                    .iter()
                    .zip(&self.raw[index..])
                    .take_while(|&(&next, &raw)| next == byte && raw)
                    .count();
            runs.push(Run::new(source, container, index..end));
            index = end;
        }
        runs
    }

    pub(super) fn literal_urls(&self, container: &Container, runs: &[Run]) -> Vec<Range<usize>> {
        let source = self.source;
        let limit = container.range.end;
        let mut spans = Vec::new();
        let mut openers = None;
        let mut unbroken = 0..0;
        let mut from = container.range.start;
        while let Some(found) = source[from..limit].find("http") {
            let start = from + found;
            let Some(end) = self.url_match_end(&source.as_bytes()[..limit], start, &mut unbroken)
            else {
                from = start + 1;
                continue;
            };
            let openers = openers
                .get_or_insert_with(|| OpenerSet::new(source, runs, self.links_in(container)));
            let end = cut_at_closer(source, start..end, &openers.active(start));
            spans.push(start..end);
            from = end;
        }
        spans
    }

    fn links_in(&self, container: &Container) -> &[Range<usize>] {
        let first = self
            .links
            .partition_point(|link| link.start < container.range.start);
        let last = self
            .links
            .partition_point(|link| link.start < container.range.end);
        &self.links[first..last]
    }

    fn url_match_end(
        &self,
        bytes: &[u8],
        start: usize,
        unbroken: &mut Range<usize>,
    ) -> Option<usize> {
        let tail = literal_url_tail(bytes, start)?;
        if tail < unbroken.start || tail > unbroken.end {
            *unbroken = tail..literal_url_stop_from(bytes, tail);
        }
        let end = unbroken.end;
        (end > tail && self.raw[start..tail].iter().all(|&raw| raw)).then_some(end)
    }
}

const fn block_start(event: &Event<'_>) -> Option<Context> {
    let Event::Start(tag) = event else {
        return None;
    };
    match tag {
        Tag::Paragraph | Tag::Heading { .. } | Tag::TableCell => Some(Context::Inline(0)),
        Tag::Item => Some(Context::Item(None)),
        Tag::BlockQuote(_) | Tag::FootnoteDefinition(_) => Some(Context::Nesting),
        Tag::List(_)
        | Tag::CodeBlock(_)
        | Tag::HtmlBlock
        | Tag::Table(_)
        | Tag::TableHead
        | Tag::TableRow => Some(Context::Other),
        _ => None,
    }
}

const fn block_end(event: &Event<'_>) -> bool {
    matches!(
        event,
        Event::End(
            TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::TableCell
                | TagEnd::Item
                | TagEnd::BlockQuote(_)
                | TagEnd::FootnoteDefinition
                | TagEnd::List(_)
                | TagEnd::CodeBlock
                | TagEnd::HtmlBlock
                | TagEnd::Table
                | TagEnd::TableHead
                | TagEnd::TableRow
        )
    )
}

#[derive(Default)]
struct Walk {
    contexts: Vec<Context>,
    line_start: bool,
    literal: usize,
    autolinks: Vec<bool>,
}

fn track_links(event: &Event<'_>, walk: &mut Walk) {
    match event {
        Event::Start(Tag::Link { link_type, .. }) => {
            walk.autolinks
                .push(matches!(link_type, LinkType::Autolink | LinkType::Email));
        }
        Event::End(TagEnd::Link) => {
            walk.autolinks.pop();
        }
        _ => {}
    }
}
