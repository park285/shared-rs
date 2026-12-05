use super::{Edit, Glyphs, apply};

#[test]
fn edits_inside_a_replaced_range_do_not_repeat_the_source() {
    let edits = [Edit::Replace(1..4, "X"), Edit::Escape(2), Edit::Marker(4)];
    assert_eq!(apply("abcdef", &edits, '|').text, "aX|ef");
}

#[test]
fn glyphs_skip_characters_the_input_already_uses() {
    let crowded: String = ('\u{e000}'..='\u{f8ff}')
        .filter(|&ch| ch != '\u{e123}' && ch != '\u{f8ff}')
        .chain(['\u{2e3a}', '\u{c}'])
        .collect();
    let picked = Glyphs::pick(&crowded).map(|glyphs| {
        (
            glyphs.sentinel,
            glyphs.marker,
            glyphs.stand_in,
            glyphs.carriage,
        )
    });
    let full: String = ('\u{e000}'..'\u{f8ff}').collect();
    assert_eq!(
        (picked, Glyphs::pick(&full).is_none()),
        (Some(('\u{e123}', '\u{f8ff}', '\u{2e3b}', None)), true)
    );
}
