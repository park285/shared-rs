use super::{is_east_asian_letter, is_punctuation};

#[test]
fn punctuation_covers_unicode_punctuation_and_symbols() {
    for ch in [
        '!', '/', '~', '\'', '「', '」', '（', '…', '%', '+', '₩', '😀', '¨',
    ] {
        assert!(is_punctuation(ch), "{ch:?}");
    }
    for ch in ['a', '가', '日', '1', ' ', '\u{e000}', '\u{200b}'] {
        assert!(!is_punctuation(ch), "{ch:?}");
    }
}

#[test]
fn east_asian_letters_follow_scripts() {
    for ch in ['가', '힣', 'ㄱ', '日', '本', 'ひ', 'カ', 'ｶ'] {
        assert!(is_east_asian_letter(ch), "{ch:?}");
    }
    for ch in ['a', '1', '。', 'ー', ' ', '😀'] {
        assert!(!is_east_asian_letter(ch), "{ch:?}");
    }
}
