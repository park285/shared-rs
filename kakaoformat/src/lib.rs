mod escapes;
mod ranges;
mod render;
mod spacing;

pub use escapes::escape_markdown;
pub use ranges::{CodeRange, code_ranges};
pub use render::render;

pub(crate) fn parser_options() -> pulldown_cmark::Options {
    pulldown_cmark::Options::ENABLE_TABLES
        | pulldown_cmark::Options::ENABLE_TASKLISTS
        | pulldown_cmark::Options::ENABLE_STRIKETHROUGH
        | pulldown_cmark::Options::ENABLE_FOOTNOTES
}
