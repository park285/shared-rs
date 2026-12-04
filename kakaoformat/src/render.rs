use crate::blocks::escape_date_list_markers;
use crate::code::protect_code_ranges;
use crate::delimiters::{Glyphs, normalize};
use crate::document::Document;
use crate::neutralized::protect_neutralized_markers;
use crate::spacing::cleanup_spacing;
use crate::store::Store;

pub fn render(input: &str) -> String {
    if input.trim().is_empty() || input.contains('\0') {
        return input.to_owned();
    }
    let Some(glyphs) = Glyphs::pick(input) else {
        return input.to_owned();
    };
    let mut literal = Store::new(glyphs.sentinel, "NEUTRALIZED");
    let mut code = Store::new(glyphs.sentinel, "CODE");
    let neutral = protect_neutralized_markers(input, &mut literal);
    let protected = protect_code_ranges(&neutral, &mut code, glyphs.sentinel);
    let source = escape_date_list_markers(&protected.text, &protected.containers);
    let normalized = normalize(&source, glyphs);
    let Some(body) = Document::new(&normalized, &source, &mut code, glyphs).render() else {
        return input.to_owned();
    };
    literal.restore(&code.restore(cleanup_spacing(&body).trim()))
}

#[cfg(test)]
#[path = "render/tests.rs"]
mod tests;
