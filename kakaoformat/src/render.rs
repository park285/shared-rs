mod script;
mod table;
#[cfg(test)]
mod tests;

use std::ops::Range;

use pulldown_cmark::{CowStr, Event, LinkType, Parser, Tag, TagEnd};

use self::script::{ScriptStack, raw_inline_html};
use self::table::{MAX_TABLE_OUTPUT_LINES, TableOutput, TableState};
use crate::parser_options;
use crate::spacing::cleanup_spacing;

pub const MAX_NESTING: usize = 128;

pub fn render(input: &str) -> String {
    if input.trim().is_empty() {
        return input.to_owned();
    }
    let mut renderer = Renderer::new(input);
    for (event, range) in Parser::new_ext(input, parser_options()).into_offset_iter() {
        if !renderer.step(event, range) {
            return input.to_owned();
        }
    }
    renderer.finish()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrevBlock {
    None,
    Heading,
    ClosedHtml,
    Other,
}

enum Container {
    Root {
        has_block: bool,
        prev: PrevBlock,
    },
    Quote {
        has_block: bool,
        prev: PrevBlock,
    },
    Item {
        marker: String,
        header_emitted: bool,
        first_block: bool,
        has_block: bool,
        prev: PrevBlock,
    },
    Footnote {
        has_block: bool,
        prev: PrevBlock,
    },
    List {
        next_num: Option<u64>,
        has_item: bool,
    },
}

impl Container {
    const fn is_quote(&self) -> bool {
        matches!(self, Self::Quote { .. })
    }

    const fn block_state(&mut self) -> Option<(&mut bool, &mut PrevBlock)> {
        match self {
            Self::Root { has_block, prev }
            | Self::Quote { has_block, prev }
            | Self::Item {
                has_block, prev, ..
            }
            | Self::Footnote { has_block, prev } => Some((has_block, prev)),
            Self::List { .. } => None,
        }
    }

    const fn finish_block(&mut self, kind: PrevBlock, wrote: bool) {
        if let Self::Item { first_block, .. } = self
            && wrote
        {
            *first_block = false;
        }
        if let Some((has_block, prev)) = self.block_state() {
            if wrote {
                *has_block = true;
            }
            *prev = kind;
        }
    }
}

struct LinkState<'a> {
    destination: CowStr<'a>,
    autolink: bool,
    label: String,
    script_base: usize,
}

impl LinkState<'_> {
    fn matches_destination(&self) -> bool {
        if self.label.is_ascii() && self.destination.is_ascii() {
            self.label.eq_ignore_ascii_case(&self.destination)
        } else {
            self.label == self.destination.as_ref()
                || self.label.to_lowercase() == self.destination.to_lowercase()
        }
    }
}

#[derive(Clone, Copy)]
enum BlockKind {
    Paragraph,
    Heading,
    Table,
    Other,
}

enum RawKind {
    Code,
    Html {
        comment: bool,
        closed_prefix: bool,
        has_newline: bool,
    },
}

struct RawBlock {
    kind: RawKind,
    checked_first: bool,
    wrote: bool,
    trailing_nl: bool,
}

struct Renderer<'a> {
    input: &'a str,
    output: String,
    containers: Vec<Container>,
    links: Vec<LinkState<'a>>,
    scripts: ScriptStack,
    table: Option<TableState>,
    raw_block: Option<RawBlock>,
    pending_sep: Option<bool>,
    at_line_start: bool,
    after_task: bool,
    block_wrote: bool,
    table_lines: usize,
    depth: usize,
}

impl<'a> Renderer<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input,
            output: String::with_capacity(input.len()),
            containers: vec![Container::Root {
                has_block: false,
                prev: PrevBlock::None,
            }],
            links: Vec::new(),
            scripts: ScriptStack::default(),
            table: None,
            raw_block: None,
            pending_sep: None,
            at_line_start: true,
            after_task: false,
            block_wrote: false,
            table_lines: 0,
            depth: 0,
        }
    }

    fn finish(mut self) -> String {
        self.flush_unclosed_scripts(0);
        cleanup_spacing(self.output.trim())
    }

    fn step(&mut self, event: Event<'a>, range: Range<usize>) -> bool {
        match event {
            Event::Start(tag) => {
                self.depth += 1;
                if self.depth > MAX_NESTING {
                    return false;
                }
                self.handle_start(tag, range);
            }
            Event::End(tag) => {
                self.depth = self.depth.saturating_sub(1);
                self.handle_end(tag, range);
            }
            other => self.handle_leaf(other, range),
        }
        true
    }

    fn handle_start(&mut self, tag: Tag<'a>, range: Range<usize>) {
        match tag {
            Tag::Paragraph => self.begin_block(BlockKind::Paragraph, range.start),
            Tag::Heading { .. } => self.begin_block(BlockKind::Heading, range.start),
            Tag::BlockQuote(_) => self.start_quote(range.start),
            Tag::CodeBlock(_) => self.start_raw_block(false, range.start),
            Tag::HtmlBlock => self.start_raw_block(true, range.start),
            Tag::List(start) => self.start_list(start, range.start),
            Tag::Item => self.start_item(),
            Tag::FootnoteDefinition(label) => self.start_footnote(&label, range.start),
            Tag::Table(_) => self.start_table(range),
            Tag::TableHead => self.start_table_head(),
            Tag::TableRow => self.start_table_body_row(range),
            Tag::TableCell => self.start_table_cell(),
            Tag::Link {
                link_type,
                dest_url,
                ..
            } => self.start_link(link_type, dest_url),
            Tag::Image { dest_url, .. } => self.start_link(LinkType::Inline, dest_url),
            _ => {}
        }
    }

    fn handle_end(&mut self, tag: TagEnd, range: Range<usize>) {
        match tag {
            TagEnd::Paragraph => self.end_inline_block(PrevBlock::Other),
            TagEnd::Heading(_) => self.end_inline_block(PrevBlock::Heading),
            TagEnd::BlockQuote(_) | TagEnd::FootnoteDefinition => self.pop_container(),
            TagEnd::CodeBlock => self.end_raw_block(false),
            TagEnd::HtmlBlock => self.end_raw_block(true),
            TagEnd::List(_) => self.end_list(),
            TagEnd::Item => self.end_item(),
            TagEnd::Table => self.end_table(range),
            TagEnd::TableHead => self.end_table_row(true),
            TagEnd::TableRow => self.end_table_row(false),
            TagEnd::TableCell => self.end_table_cell(),
            TagEnd::Link | TagEnd::Image => self.end_link(),
            _ => {}
        }
    }

    fn handle_leaf(&mut self, event: Event<'_>, range: Range<usize>) {
        if self.raw_block.is_some() {
            self.handle_raw_leaf(event);
            return;
        }
        match event {
            Event::TaskListMarker(done) => self.apply_task_marker(done),
            Event::Rule => self.emit_rule(range.start),
            Event::SoftBreak | Event::HardBreak => self.emit_break(),
            Event::Text(text) => self.emit_text(&text),
            Event::Code(text) => self.emit_code(&text),
            Event::Html(text) | Event::InlineHtml(text) => self.emit_inline_html(&text),
            Event::FootnoteReference(label) => self.emit_footnote_ref(&label),
            _ => {}
        }
    }

    fn begin_block(&mut self, kind: BlockKind, start: usize) {
        self.block_wrote = false;
        if let Some(Container::Item {
            header_emitted: false,
            ..
        }) = self.containers.last()
        {
            if !matches!(kind, BlockKind::Paragraph) {
                self.ensure_item_headers();
            }
            return;
        }
        let Some(top) = self.containers.last_mut() else {
            return;
        };
        let in_quote = top.is_quote();
        let Some((has_block, prev)) = top.block_state() else {
            return;
        };
        if !*has_block {
            return;
        }
        let blank = matches!(kind, BlockKind::Heading)
            || *prev == PrevBlock::Heading
            || (!in_quote && *prev == PrevBlock::ClosedHtml)
            || (!matches!(kind, BlockKind::Table) && blank_line(self.input, start));
        self.pending_sep = Some(self.pending_sep.unwrap_or(false) || blank);
    }

    fn end_inline_block(&mut self, kind: PrevBlock) {
        let base = self.links.last().map_or(0, |link| link.script_base);
        self.flush_unclosed_scripts(base);
        self.after_task = false;
        let wrote = std::mem::take(&mut self.block_wrote);
        if let Some(top) = self.containers.last_mut() {
            top.finish_block(kind, wrote);
        }
    }

    fn start_quote(&mut self, start: usize) {
        self.begin_block(BlockKind::Other, start);
        self.containers.push(Container::Quote {
            has_block: false,
            prev: PrevBlock::None,
        });
    }

    fn start_list(&mut self, start: Option<u64>, range_start: usize) {
        if let Some(Container::Item {
            header_emitted,
            first_block,
            has_block,
            ..
        }) = self.containers.last_mut()
            && !*header_emitted
        {
            *first_block = false;
            *has_block = true;
            self.ensure_item_headers();
        } else {
            self.begin_block(BlockKind::Other, range_start);
        }
        self.containers.push(Container::List {
            next_num: start,
            has_item: false,
        });
    }

    fn start_item(&mut self) {
        let marker = match self.containers.last_mut() {
            Some(Container::List { next_num, has_item }) => {
                if *has_item {
                    self.pending_sep = Some(false);
                }
                *has_item = true;
                match next_num {
                    Some(value) => {
                        let current = *value;
                        *value += 1;
                        format!("{current}. ")
                    }
                    None => "- ".to_owned(),
                }
            }
            _ => "- ".to_owned(),
        };
        self.containers.push(Container::Item {
            marker,
            header_emitted: false,
            first_block: true,
            has_block: false,
            prev: PrevBlock::None,
        });
    }

    fn end_item(&mut self) {
        self.ensure_item_headers();
        self.after_task = false;
        self.containers.pop();
        if let Some(top) = self.containers.last_mut() {
            top.finish_block(PrevBlock::Other, true);
        }
    }

    fn end_list(&mut self) {
        let wrote = match self.containers.pop() {
            Some(Container::List { has_item, .. }) => has_item,
            _ => false,
        };
        if let Some(top) = self.containers.last_mut() {
            top.finish_block(PrevBlock::Other, wrote);
        }
    }

    fn start_footnote(&mut self, label: &str, start: usize) {
        self.begin_block(BlockKind::Other, start);
        self.write_text(&format!("[{label}] "));
        self.containers.push(Container::Footnote {
            has_block: false,
            prev: PrevBlock::None,
        });
    }

    fn pop_container(&mut self) {
        let wrote = match self.containers.pop() {
            Some(Container::Quote { has_block, .. } | Container::Footnote { has_block, .. }) => {
                has_block
            }
            _ => false,
        };
        if let Some(top) = self.containers.last_mut() {
            top.finish_block(PrevBlock::Other, wrote);
        }
    }

    fn start_raw_block(&mut self, is_html: bool, start: usize) {
        self.begin_block(BlockKind::Other, start);
        self.raw_block = Some(RawBlock {
            kind: if is_html {
                RawKind::Html {
                    comment: false,
                    closed_prefix: false,
                    has_newline: false,
                }
            } else {
                RawKind::Code
            },
            checked_first: false,
            wrote: false,
            trailing_nl: false,
        });
    }

    fn handle_raw_leaf(&mut self, event: Event<'_>) {
        let (Event::Text(text) | Event::Html(text)) = event else {
            return;
        };
        let Some(raw) = self.raw_block.as_mut() else {
            return;
        };
        let is_comment = update_raw_html(raw, &text);
        if is_comment {
            raw.trailing_nl = text.ends_with('\n');
            return;
        }
        let body = text.strip_suffix('\n').unwrap_or(&text);
        let prev_nl = raw.trailing_nl;
        raw.trailing_nl = text.ends_with('\n');
        let has_content = !body.is_empty();
        if has_content {
            raw.wrote = true;
            if prev_nl {
                self.write_text("\n");
            }
            self.write_text(body);
        }
    }

    fn end_raw_block(&mut self, is_html: bool) {
        let Some(raw) = self.raw_block.take() else {
            return;
        };
        let closed = is_html
            && matches!(
                raw.kind,
                RawKind::Html {
                    closed_prefix: true,
                    has_newline: true,
                    ..
                }
            );
        let kind = if closed {
            PrevBlock::ClosedHtml
        } else {
            PrevBlock::Other
        };
        if let Some(top) = self.containers.last_mut() {
            top.finish_block(kind, raw.wrote);
        }
    }

    fn start_table(&mut self, range: Range<usize>) {
        self.begin_block(BlockKind::Table, range.start);
        let line_start = self.at_line_start || self.pending_sep.is_some();
        let already_full = self.table_lines >= MAX_TABLE_OUTPUT_LINES;
        self.table = Some(TableState::new(
            range.start,
            range.end,
            line_start,
            already_full,
        ));
    }

    fn start_table_head(&mut self) {
        if let Some(table) = self.table.as_mut() {
            table.start_head_row();
        }
    }

    fn start_table_body_row(&mut self, range: Range<usize>) {
        let budget = MAX_TABLE_OUTPUT_LINES.saturating_sub(self.table_lines);
        if let Some(table) = self.table.as_mut() {
            table.start_body_row(self.input, range, budget);
        }
    }

    fn end_table_row(&mut self, is_head: bool) {
        let budget = MAX_TABLE_OUTPUT_LINES.saturating_sub(self.table_lines);
        if let Some(table) = self.table.as_mut() {
            table.end_row(is_head, budget);
        }
    }

    fn start_table_cell(&mut self) {
        if let Some(table) = self.table.as_mut()
            && !table.overflow
        {
            table.current_cell = Some(String::new());
        }
    }

    fn end_table_cell(&mut self) {
        let base = self.links.last().map_or(0, |link| link.script_base);
        self.flush_unclosed_scripts(base);
        self.after_task = false;
        if let Some(table) = self.table.as_mut()
            && let Some(cell) = table.current_cell.take()
        {
            table.current_row.push(cell);
        }
    }

    fn end_table(&mut self, range: Range<usize>) {
        let Some(mut table) = self.table.take() else {
            return;
        };
        table.end = table.end.max(range.end);
        let mut table_lines = self.table_lines;
        let output = table.finish(self.input, &mut table_lines);
        self.table_lines = table_lines;
        match output {
            TableOutput::Formatted(text) => self.write_text(&text),
            TableOutput::Raw { text, line_start } => self.write_raw_table(text, line_start),
        }
        if let Some(top) = self.containers.last_mut() {
            top.finish_block(PrevBlock::Other, true);
        }
    }

    fn write_raw_table(&mut self, text: &str, line_start: bool) {
        if line_start {
            self.flush_pending_sep();
        }
        self.output.push_str(text);
        self.at_line_start = false;
    }

    fn start_link(&mut self, link_type: LinkType, destination: CowStr<'a>) {
        self.after_task = false;
        self.links.push(LinkState {
            destination,
            autolink: matches!(link_type, LinkType::Autolink | LinkType::Email),
            label: String::new(),
            script_base: self.scripts.len(),
        });
    }

    fn end_link(&mut self) {
        let Some(mut link) = self.links.pop() else {
            return;
        };
        self.flush_unclosed_scripts(link.script_base);
        if link.autolink || link.destination.is_empty() {
            self.push_inline(&link.label);
        } else if link.label.is_empty() || link.matches_destination() {
            self.push_inline(&link.destination);
        } else {
            link.label.reserve(link.destination.len() + 4);
            link.label.push_str("( ");
            link.label.push_str(&link.destination);
            link.label.push_str(" )");
            self.push_inline(&link.label);
        }
    }

    fn apply_task_marker(&mut self, done: bool) {
        self.after_task = true;
        if let Some(Container::Item {
            marker,
            header_emitted: false,
            ..
        }) = self.containers.last_mut()
        {
            marker.push_str(if done { "[x] " } else { "[ ] " });
        }
    }

    fn emit_rule(&mut self, start: usize) {
        self.begin_block(BlockKind::Other, start);
        self.write_text("---");
        if let Some(top) = self.containers.last_mut() {
            top.finish_block(PrevBlock::Other, true);
        }
    }

    fn emit_break(&mut self) {
        if self.after_task {
            self.after_task = false;
            return;
        }
        self.push_inline("\n");
    }

    fn emit_text(&mut self, text: &str) {
        if self.after_task && text.is_empty() {
            return;
        }
        self.after_task = false;
        self.push_inline(text);
    }

    fn emit_code(&mut self, text: &str) {
        self.after_task = false;
        self.push_inline(text);
    }

    fn emit_footnote_ref(&mut self, label: &str) {
        self.after_task = false;
        self.push_inline(&format!("[{label}]"));
    }

    fn emit_inline_html(&mut self, text: &str) {
        self.after_task = false;
        let base = self.links.last().map_or(0, |link| link.script_base);
        if self.scripts.try_open(text) {
            return;
        }
        if let Some(formatted) = self.scripts.try_close(text, base) {
            self.push_inline(&formatted);
            return;
        }
        let converted = raw_inline_html(text);
        if !converted.is_empty() {
            self.push_inline(converted);
        }
    }

    fn flush_unclosed_scripts(&mut self, base: usize) {
        for entry in self.scripts.drain_from(base) {
            self.push_inline(entry.kind.open_tag());
            self.push_inline(&entry.buf);
        }
    }

    fn push_inline(&mut self, text: &str) {
        let base = self.links.last().map_or(0, |link| link.script_base);
        if let Some(buf) = self.scripts.active_buf(base) {
            buf.push_str(text);
            return;
        }
        if let Some(link) = self.links.last_mut() {
            link.label.push_str(text);
            return;
        }
        if let Some(table) = self.table.as_mut() {
            if let Some(cell) = table.current_cell.as_mut() {
                cell.push_str(text);
            }
            return;
        }
        self.write_text(text);
    }

    fn write_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.ensure_item_headers();
        self.block_wrote = true;
        for (index, part) in text.split('\n').enumerate() {
            if index > 0 {
                self.flush_pending_sep();
                self.output.push('\n');
                self.at_line_start = true;
            }
            self.write_part(part);
        }
    }

    fn write_part(&mut self, part: &str) {
        if part.is_empty() {
            return;
        }
        self.flush_pending_sep();
        if self.at_line_start {
            self.emit_prefixes(self.containers.len());
            self.at_line_start = false;
        }
        self.output.push_str(part);
    }

    fn ensure_item_headers(&mut self) {
        for index in 0..self.containers.len() {
            let unemitted = matches!(
                self.containers[index],
                Container::Item {
                    header_emitted: false,
                    ..
                }
            );
            if !unemitted {
                continue;
            }
            self.flush_pending_sep();
            if self.at_line_start {
                self.emit_prefixes(index);
            } else {
                self.output.push_str("  ");
            }
            if let Container::Item {
                marker,
                header_emitted,
                ..
            } = &mut self.containers[index]
            {
                self.output.push_str(marker);
                *header_emitted = true;
            }
            self.at_line_start = false;
        }
    }

    fn flush_pending_sep(&mut self) {
        if let Some(blank) = self.pending_sep.take() {
            self.output.push_str(if blank { "\n\n" } else { "\n" });
            self.at_line_start = true;
        }
    }

    fn emit_prefixes(&mut self, limit: usize) {
        for container in &self.containers[..limit] {
            match container {
                Container::Quote { .. } => self.output.push_str("> "),
                Container::Item {
                    marker,
                    first_block: true,
                    ..
                } => push_spaces(&mut self.output, marker.len()),
                Container::Item {
                    first_block: false, ..
                } => self.output.push_str("  "),
                Container::Root { .. } | Container::Footnote { .. } | Container::List { .. } => {}
            }
        }
    }
}

fn push_spaces(output: &mut String, count: usize) {
    for _ in 0..count {
        output.push(' ');
    }
}

fn update_raw_html(raw: &mut RawBlock, text: &str) -> bool {
    let first = !raw.checked_first;
    raw.checked_first = true;
    let RawKind::Html {
        comment,
        closed_prefix,
        has_newline,
    } = &mut raw.kind
    else {
        return false;
    };
    if first {
        *comment = text.trim_start_matches(' ').starts_with("<!--");
        *closed_prefix = has_closed_html_prefix(text);
    }
    if (raw.trailing_nl && !text.is_empty()) || text.trim_end_matches(['\n', '\r']).contains('\n') {
        *has_newline = true;
    }
    *comment
}

fn has_closed_html_prefix(raw: &str) -> bool {
    let trimmed = raw.trim_start_matches(' ');
    let lower = trimmed.to_ascii_lowercase();
    ["<!--", "<?", "<![cdata["]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
        || lower
            .strip_prefix("<!")
            .is_some_and(|rest| rest.starts_with(|ch: char| ch.is_ascii_alphabetic()))
        || ["script", "pre", "style", "textarea"].iter().any(|name| {
            lower
                .strip_prefix('<')
                .and_then(|rest| rest.strip_prefix(name))
                .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t', '>']))
        })
}

fn blank_line(input: &str, start: usize) -> bool {
    let text = input.as_bytes();
    let start = if text.get(start) == Some(&b'\n') {
        start + 1
    } else {
        start
    };
    let Some(line_break) = text[..start].iter().rposition(|&byte| byte == b'\n') else {
        return false;
    };
    let depth: usize = text[line_break..start]
        .iter()
        .map(|&byte| usize::from(byte == b'>'))
        .sum();
    let previous_start = text[..line_break]
        .iter()
        .rposition(|&byte| byte == b'\n')
        .map_or(0, |position| position + 1);
    let mut quotes = 0;
    text[previous_start..line_break].iter().all(|&byte| {
        if byte == b'>' {
            quotes += 1;
            return quotes <= depth;
        }
        byte.is_ascii_whitespace()
    })
}
