use super::{Prefix, TEXT_STOPS};

#[test]
fn text_stops_are_the_bytes_that_escape_under_any_lookahead_or_leave_text() {
    for byte in u8::MIN..=u8::MAX {
        let escapes = (u8::MIN..=u8::MAX)
            .map(Some)
            .chain([None])
            .any(|next| Prefix::Text.needs_escape(byte, next));
        let leaves_text = !matches!(Prefix::Text.advance(byte), Prefix::Text);
        assert_eq!(
            TEXT_STOPS[usize::from(byte)],
            escapes || leaves_text,
            "{byte:#04x}"
        );
    }
}
