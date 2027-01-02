use pulldown_cmark::{Event, Parser, Tag};

use crate::options::parser_options;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CodeRange {
    pub start: usize,
    pub end: usize,
}

pub fn code_ranges(input: &str) -> Vec<CodeRange> {
    let mut ranges = Vec::new();
    for (event, range) in Parser::new_ext(input, parser_options()).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) | Event::Code(_) => ranges.push(CodeRange {
                start: range.start,
                end: range.end,
            }),
            _ => {}
        }
    }
    ranges
}
