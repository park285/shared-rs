use super::{Edit, apply};

#[test]
fn edits_inside_a_replaced_range_do_not_repeat_the_source() {
    let edits = [Edit::Replace(1..4, "X"), Edit::Escape(2), Edit::Marker(4)];
    assert_eq!(apply("abcdef", &edits, '|').text, "aX|ef");
}
