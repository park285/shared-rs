use crate::unicode_tables::{EAST_ASIAN_LETTERS, PUNCTUATION};

fn within(table: &[(char, char)], ch: char) -> bool {
    table
        .binary_search_by(|&(low, high)| {
            if high < ch {
                std::cmp::Ordering::Less
            } else if low > ch {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

pub fn is_punctuation(ch: char) -> bool {
    within(PUNCTUATION, ch)
}

pub fn is_east_asian_letter(ch: char) -> bool {
    within(EAST_ASIAN_LETTERS, ch)
}

#[cfg(test)]
#[path = "unicode/tests.rs"]
mod tests;
