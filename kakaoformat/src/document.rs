use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Parser, Tag};

use crate::blocks::list_indent;
use crate::delimiters::{Glyphs, Normalized, options};
use crate::store::Store;

pub const MAX_TABLE_COLUMNS: usize = 32;
pub const MAX_TABLE_ROWS: usize = 200;
pub const MAX_TABLE_OUTPUT_LINES: usize = 4000;
pub const MAX_NESTING: usize = 128;

#[derive(Debug, PartialEq, Eq)]
enum Kind {
    Root,
    Paragraph,
    Heading,
    Quote,
    List(Option<u64>),
    Item,
    CodeBlock,
    HtmlBlock,
    Rule,
    Table,
    TableRow,
    TableCell,
    Footnote(String),
    Text(String),
    Code(String),
    Html(String),
    Link(String),
    Autolink,
    Group,
    Break,
    FootnoteReference(String),
    Task(bool),
}

struct Node {
    kind: Kind,
    range: Range<usize>,
    children: Vec<Self>,
    implicit: bool,
}

impl Node {
    const fn new(kind: Kind, range: Range<usize>) -> Self {
        Self {
            kind,
            range,
            children: Vec::new(),
            implicit: false,
        }
    }

    const fn inline(&self) -> bool {
        matches!(
            self.kind,
            Kind::Text(_)
                | Kind::Code(_)
                | Kind::Html(_)
                | Kind::Link(_)
                | Kind::Autolink
                | Kind::Group
                | Kind::Break
                | Kind::FootnoteReference(_)
                | Kind::Task(_)
        )
    }

    fn task(&self) -> Option<bool> {
        let first = self.children.first()?.children.first()?;
        match first.kind {
            Kind::Task(done) => Some(done),
            _ => None,
        }
    }
}

pub struct Document<'a> {
    normalized: &'a Normalized,
    source: &'a str,
    code: &'a mut Store,
    glyphs: Glyphs,
    table_lines: usize,
}

impl<'a> Document<'a> {
    pub(crate) const fn new(
        normalized: &'a Normalized,
        source: &'a str,
        code: &'a mut Store,
        glyphs: Glyphs,
    ) -> Self {
        Self {
            normalized,
            source,
            code,
            glyphs,
            table_lines: 0,
        }
    }

    pub(crate) fn render(&mut self) -> Option<String> {
        let root = build(&self.normalized.text)?;
        Some(self.blocks(&root, 0))
    }

    fn blocks(&mut self, parent: &Node, level: usize) -> String {
        let mut output = String::new();
        let mut previous: Option<&Node> = None;
        for (index, node) in parent.children.iter().enumerate() {
            let sibling = index.checked_sub(1).map(|index| &parent.children[index]);
            let value = self.block(node, sibling, level);
            if value.is_empty() {
                continue;
            }
            if let Some(previous) = previous {
                let heading = node.kind == Kind::Heading || previous.kind == Kind::Heading;
                let closed = parent.kind != Kind::Quote
                    && sibling.is_some_and(|sibling| self.closed_html(sibling));
                let blank = heading || closed || self.blank_before(node);
                output.push_str(separator(blank));
            }
            output.push_str(&value);
            previous = Some(node);
        }
        output
    }

    fn block(&mut self, node: &Node, previous: Option<&Node>, level: usize) -> String {
        match &node.kind {
            Kind::Paragraph | Kind::Heading => self.inline(node),
            Kind::Rule => "---".to_owned(),
            Kind::Quote => {
                let value = self.blocks(node, level);
                self.prefix_lines(&value, "> ")
            }
            Kind::List(start) => self.list(node, *start, level),
            Kind::Table => {
                let joined = previous.filter(|previous| {
                    previous.kind == Kind::Paragraph && !self.blank_line(node.range.start)
                });
                self.table(
                    node,
                    joined.map_or(node.range.start, |paragraph| paragraph.range.start),
                )
            }
            Kind::CodeBlock => self.code_block(&self.raw_lines(node)),
            Kind::HtmlBlock => html_block(&self.raw_lines(node)),
            Kind::Footnote(label) => {
                let padding = self.footnote_padding(node).to_owned();
                format!("[{label}] {padding}{}", self.blocks(node, level))
            }
            _ => self.blocks(node, level),
        }
    }

    fn closed_html(&self, node: &Node) -> bool {
        if node.kind != Kind::HtmlBlock {
            return false;
        }
        let raw = self.raw_lines(node);
        let raw = raw.trim_end_matches(['\n', '\r']);
        let start = raw.trim_start_matches(' ').to_ascii_lowercase();
        let terminated = ["<!--", "<?", "<![cdata["]
            .iter()
            .any(|prefix| start.starts_with(prefix))
            || start
                .strip_prefix("<!")
                .is_some_and(|rest| rest.starts_with(|ch: char| ch.is_ascii_alphabetic()))
            || ["script", "pre", "style", "textarea"].iter().any(|name| {
                start
                    .strip_prefix('<')
                    .and_then(|rest| rest.strip_prefix(name))
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t', '>']))
            });
        terminated && raw.contains('\n')
    }

    fn blank_before(&self, node: &Node) -> bool {
        node.kind != Kind::Table && self.blank_line(node.range.start)
    }

    fn blank_line(&self, start: usize) -> bool {
        let text = self.normalized.text.as_bytes();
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

    fn footnote_padding(&self, node: &Node) -> &str {
        let Some(first) = node.children.first().filter(|child| {
            child.kind == Kind::HtmlBlock && !html_block(&self.raw_lines(child)).is_empty()
        }) else {
            return "";
        };
        let text = &self.normalized.text[node.range.start..first.range.start];
        text.find("]:")
            .map_or("", |colon| &text[colon + 2..])
            .trim_start_matches(|ch: char| ch != ' ' && ch != '\t')
    }

    fn raw_lines(&self, node: &Node) -> String {
        node.children
            .iter()
            .filter_map(|child| match &child.kind {
                Kind::Text(text) | Kind::Html(text) => {
                    let crlf = self.normalized.text[..child.range.end].ends_with("\r\n");
                    let line = match text.strip_suffix('\n') {
                        Some(line) if crlf && !line.ends_with('\r') => format!("{line}\r\n"),
                        _ => text.clone(),
                    };
                    Some(self.text(&line))
                }
                _ => None,
            })
            .collect()
    }

    fn code_block(&mut self, value: &str) -> String {
        let value = value.strip_suffix('\n').unwrap_or(value);
        let lines: Vec<String> = value
            .split('\n')
            .map(|line| {
                let restored = self.code.restore(line);
                self.code.put(restored)
            })
            .collect();
        lines.join("\n")
    }

    fn prefix_lines(&mut self, input: &str, prefix: &str) -> String {
        self.code.indent_following_lines(input, prefix);
        prefix_lines(input, prefix)
    }

    fn list(&mut self, node: &Node, start: Option<u64>, level: usize) -> String {
        let mut output = String::new();
        let mut number = start;
        for item in &node.children {
            if !output.is_empty() {
                output.push('\n');
            }
            let mut marker = number.map_or_else(|| "- ".to_owned(), |value| format!("{value}. "));
            number = number.map(|value| value + 1);
            marker.push_str(item.task().map_or("", task_marker));
            output.push_str(&list_indent(level));
            output.push_str(&marker);
            output.push_str(&self.item(item, &marker, level));
        }
        output
    }

    fn item(&mut self, item: &Node, marker: &str, level: usize) -> String {
        let mut output = String::new();
        for (index, child) in item.children.iter().enumerate() {
            if index > 0 {
                output.push_str(separator(self.blank_before(child)));
            }
            let value = self.block(
                child,
                index.checked_sub(1).map(|index| &item.children[index]),
                level + 1,
            );
            let nested = matches!(child.kind, Kind::List(_));
            if index == 0 && !nested {
                let indent = list_indent(level) + &" ".repeat(marker.len());
                self.code.indent_following_lines(&value, &indent);
                output.push_str(&value.replace('\n', &format!("\n{indent}")));
            } else if nested {
                output.push_str(&value);
            } else {
                output.push_str(&self.prefix_lines(&value, &list_indent(level + 1)));
            }
        }
        output
    }

    fn table(&mut self, node: &Node, origin: usize) -> String {
        let source = self.table_source(node, origin);
        let columns = node
            .children
            .first()
            .map_or(0, |header| header.children.len());
        let rows = node.children.len().saturating_sub(1);
        let budget = MAX_TABLE_OUTPUT_LINES.saturating_sub(self.table_lines);
        if columns > MAX_TABLE_COLUMNS || rows > MAX_TABLE_ROWS || columns * (rows + 2) > budget {
            return source;
        }
        if node
            .children
            .iter()
            .any(|row| self.row_column_count(row) > columns)
        {
            return source;
        }
        self.table_lines += columns * (rows + 2);
        let lines: Vec<String> = node
            .children
            .iter()
            .map(|row| {
                let mut cells: Vec<String> =
                    row.children.iter().map(|cell| self.inline(cell)).collect();
                cells.resize(columns, String::new());
                table_row(&cells)
            })
            .collect();
        lines.join("\n")
    }

    fn table_source(&self, node: &Node, origin: usize) -> String {
        let bytes = self.source.as_bytes();
        let mut start = self.normalized.original(origin);
        let mut end = self.normalized.original(node.range.end);
        while start > 0 && bytes[start - 1] != b'\n' {
            start -= 1;
        }
        while end > start && bytes[end - 1] == b'\n' {
            end -= 1;
        }
        while end < bytes.len() && bytes[end] != b'\n' {
            end += 1;
        }
        self.source[start..end].to_owned()
    }

    fn row_column_count(&self, row: &Node) -> usize {
        let start = self.normalized.original(row.range.start);
        let end = self.source[start..]
            .find('\n')
            .map_or(self.source.len(), |end| start + end);
        table_column_count(&self.source[start..end])
    }

    fn inline(&mut self, parent: &Node) -> String {
        let mut output = String::new();
        self.inlines(&mut output, &parent.children);
        output
    }

    fn inlines(&mut self, output: &mut String, children: &[Node]) {
        let mut unclosed = [false; 2];
        let mut index = 0;
        let mut after_task = false;
        while index < children.len() {
            match &children[index].kind {
                Kind::Task(_) => after_task = true,
                Kind::Break if after_task => {
                    after_task = false;
                    index += 1;
                    continue;
                }
                Kind::Text(text) if after_task && self.text(text).is_empty() => {}
                _ => after_task = false,
            }
            if let Some((end, value)) = self.script(children, index, &mut unclosed) {
                output.push_str(&value);
                index = end + 1;
                continue;
            }
            self.inline_node(output, &children[index]);
            index += 1;
        }
    }

    fn inline_node(&mut self, output: &mut String, node: &Node) {
        match &node.kind {
            Kind::Text(text) | Kind::Code(text) => output.push_str(&self.text(text)),
            Kind::Break => output.push('\n'),
            Kind::Link(destination) => self.link(output, node, destination),
            Kind::Html(text) => output.push_str(&self.text(raw_html_text(text))),
            Kind::FootnoteReference(label) => {
                output.push('[');
                output.push_str(label);
                output.push(']');
            }
            Kind::Task(_) => {}
            _ => self.inlines(output, &node.children),
        }
    }

    fn text(&self, text: &str) -> String {
        text.chars()
            .filter_map(|ch| self.glyphs.visible(ch))
            .collect()
    }

    fn link(&mut self, output: &mut String, node: &Node, destination: &str) {
        let destination = self.text(destination);
        let label = self.inline(node);
        if label.is_empty() || eq_fold(&label, &destination) {
            output.push_str(&destination);
        } else if destination.is_empty() {
            output.push_str(&label);
        } else {
            output.push_str(&label);
            output.push_str("( ");
            output.push_str(&destination);
            output.push_str(" )");
        }
    }

    fn script(
        &mut self,
        children: &[Node],
        index: usize,
        unclosed: &mut [bool; 2],
    ) -> Option<(usize, String)> {
        let Kind::Html(open) = &children[index].kind else {
            return None;
        };
        let script = Script::open(open)?;
        let unclosed = &mut unclosed[script.slot()];
        if *unclosed {
            return None;
        }
        let closing = script.closing();
        let Some(offset) = children[index + 1..]
            .iter()
            .position(|node| match &node.kind {
                Kind::Html(text) => text.eq_ignore_ascii_case(closing),
                _ => false,
            })
        else {
            *unclosed = true;
            return None;
        };
        let end = index + 1 + offset;
        let mut body = String::new();
        for node in &children[index + 1..end] {
            self.inline_node(&mut body, node);
        }
        Some((end, script.text(&body)))
    }
}

fn html_block(value: &str) -> String {
    if value.trim_start_matches(' ').starts_with("<!--") {
        return String::new();
    }
    value.strip_suffix('\n').unwrap_or(value).to_owned()
}

const fn separator(blank: bool) -> &'static str {
    if blank { "\n\n" } else { "\n" }
}

const fn task_marker(done: bool) -> &'static str {
    if done { "[x] " } else { "[ ] " }
}

pub fn prefix_lines(input: &str, prefix: &str) -> String {
    let mut output = String::with_capacity(input.len());
    for (index, line) in input.split('\n').enumerate() {
        if index > 0 {
            output.push('\n');
        }
        if !line.is_empty() {
            output.push_str(prefix);
        }
        output.push_str(line);
    }
    output
}

fn table_row(cells: &[String]) -> String {
    let lines: Vec<Vec<&str>> = cells
        .iter()
        .map(|cell| cell.split('\n').collect())
        .collect();
    let height = lines.iter().map(Vec::len).max().unwrap_or(0);
    let mut output = String::new();
    for line in 0..height {
        if line > 0 {
            output.push('\n');
        }
        for (column, values) in lines.iter().enumerate() {
            if column > 0 {
                output.push_str(" | ");
            }
            match values.get(line) {
                Some(&"") if lines.len() == 1 => output.push('|'),
                Some(value) => output.push_str(value),
                None => {}
            }
        }
    }
    output
}

fn table_column_count(line: &str) -> usize {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    line.replace("\\|", "").matches('|').count() + 1
}

fn raw_html_text(value: &str) -> &str {
    if break_tag(value) {
        "\n"
    } else if value.starts_with("<!--") {
        ""
    } else {
        value
    }
}

fn break_tag(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let Some(rest) = lower
        .strip_prefix("<br")
        .and_then(|rest| rest.strip_suffix('>'))
    else {
        return false;
    };
    let rest = rest.trim_start_matches([' ', '\t', '\n', '\r', '\x0c']);
    rest.is_empty() || rest == "/"
}

#[derive(Clone, Copy)]
enum Script {
    Sup,
    Sub,
}

impl Script {
    const fn open(value: &str) -> Option<Self> {
        if value.eq_ignore_ascii_case("<sup>") {
            Some(Self::Sup)
        } else if value.eq_ignore_ascii_case("<sub>") {
            Some(Self::Sub)
        } else {
            None
        }
    }

    const fn slot(self) -> usize {
        match self {
            Self::Sup => 0,
            Self::Sub => 1,
        }
    }

    const fn closing(self) -> &'static str {
        match self {
            Self::Sup => "</sup>",
            Self::Sub => "</sub>",
        }
    }

    fn text(self, value: &str) -> String {
        let (keys, mapped, marker) = match self {
            Self::Sub => ("0123456789+-=()", "₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎", '_'),
            Self::Sup => ("0123456789+-=()in", "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ⁱⁿ", '^'),
        };
        let converted: Option<String> = value
            .chars()
            .map(|ch| {
                keys.chars()
                    .position(|key| key == ch)
                    .and_then(|index| mapped.chars().nth(index))
            })
            .collect();
        converted.unwrap_or_else(|| format!("{marker}({value})"))
    }
}

fn eq_fold(left: &str, right: &str) -> bool {
    left.chars()
        .map(simple_fold)
        .eq(right.chars().map(simple_fold))
}

fn simple_fold(ch: char) -> char {
    if matches!(ch, '\u{130}' | '\u{131}') {
        return ch;
    }
    single(ch.to_uppercase()).map_or_else(
        || single(ch.to_lowercase()).unwrap_or(ch),
        |upper| single(upper.to_lowercase()).unwrap_or(upper),
    )
}

fn single(mut chars: impl Iterator<Item = char>) -> Option<char> {
    let first = chars.next()?;
    chars.next().is_none().then_some(first)
}

fn build(text: &str) -> Option<Node> {
    let mut stack = vec![Node::new(Kind::Root, 0..text.len())];
    for (event, range) in Parser::new_ext(text, options()).into_offset_iter() {
        match event {
            Event::Start(tag) => open(&mut stack, start_kind(tag), range),
            Event::End(_) => close(&mut stack),
            event => leaf(&mut stack, event, range),
        }
        if stack.len() > MAX_NESTING {
            return None;
        }
    }
    while stack.len() > 1 {
        pop(&mut stack);
    }
    stack.pop()
}

fn start_kind(tag: Tag<'_>) -> Kind {
    match tag {
        Tag::Paragraph => Kind::Paragraph,
        Tag::Heading { .. } => Kind::Heading,
        Tag::BlockQuote(_) => Kind::Quote,
        Tag::CodeBlock(_) => Kind::CodeBlock,
        Tag::HtmlBlock => Kind::HtmlBlock,
        Tag::List(start) => Kind::List(start),
        Tag::Item => Kind::Item,
        Tag::FootnoteDefinition(label) => Kind::Footnote(label.into_string()),
        Tag::Table(_) => Kind::Table,
        Tag::TableHead | Tag::TableRow => Kind::TableRow,
        Tag::TableCell => Kind::TableCell,
        Tag::Link {
            link_type: LinkType::Autolink | LinkType::Email,
            ..
        } => Kind::Autolink,
        Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
            Kind::Link(dest_url.into_string())
        }
        _ => Kind::Group,
    }
}

fn leaf(stack: &mut Vec<Node>, event: Event<'_>, range: Range<usize>) {
    let kind = match event {
        Event::Text(text) => Kind::Text(text.into_string()),
        Event::Code(text) => Kind::Code(text.into_string()),
        Event::Html(text) | Event::InlineHtml(text) => Kind::Html(text.into_string()),
        Event::SoftBreak | Event::HardBreak => Kind::Break,
        Event::Rule => Kind::Rule,
        Event::FootnoteReference(label) => Kind::FootnoteReference(label.into_string()),
        Event::TaskListMarker(done) => Kind::Task(done),
        _ => return,
    };
    let node = Node::new(kind, range);
    prepare(stack, &node);
    attach(stack, node);
}

fn open(stack: &mut Vec<Node>, kind: Kind, range: Range<usize>) {
    let node = Node::new(kind, range);
    prepare(stack, &node);
    stack.push(node);
}

fn prepare(stack: &mut Vec<Node>, node: &Node) {
    let inline = node.inline();
    let top = stack
        .last()
        .map(|top| (top.implicit, top.kind == Kind::Item));
    match top {
        Some((true, _)) if !inline => pop(stack),
        Some((false, true)) if inline => {
            let mut paragraph = Node::new(Kind::Paragraph, node.range.clone());
            paragraph.implicit = true;
            stack.push(paragraph);
        }
        _ => {}
    }
}

fn attach(stack: &mut [Node], node: Node) {
    if let Some(parent) = stack.last_mut() {
        if parent.implicit {
            parent.range.end = parent.range.end.max(node.range.end);
        }
        parent.children.push(node);
    }
}

fn close(stack: &mut Vec<Node>) {
    if stack.last().is_some_and(|top| top.implicit) {
        pop(stack);
    }
    pop(stack);
}

fn pop(stack: &mut Vec<Node>) {
    if stack.len() > 1
        && let Some(node) = stack.pop()
    {
        attach(stack, node);
    }
}
