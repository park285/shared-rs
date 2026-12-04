use super::Store;

const SENTINEL: char = '\u{e000}';

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(limit).expect("limit")).expect("index")
    }

    fn pick<'a>(&mut self, choices: &[&'a str]) -> &'a str {
        choices[self.below(choices.len())]
    }
}

const TEXT: [&str; 9] = ["", "CODE", "NEUTRALIZED", "0", "1", "10", "x", "한", " "];

#[test]
fn restoring_both_stores_returns_every_value() {
    let mut random = Random(20_261_202);
    for _ in 0..2000 {
        let mut literal = Store::new(SENTINEL, "NEUTRALIZED");
        let mut code = Store::new(SENTINEL, "CODE");
        let mut text = String::new();
        let mut expected = String::new();
        for _ in 0..random.below(12) {
            let plain = format!("{}{}", random.pick(&TEXT), random.pick(&TEXT));
            text.push_str(&plain);
            expected.push_str(&plain);
            let value = format!("{}{}", random.pick(&TEXT), random.pick(&TEXT));
            expected.push_str(&value);
            if random.below(2) == 0 {
                text.push_str(&literal.put(value));
            } else {
                let inner = literal.put(value);
                text.push_str(&code.put(inner));
            }
        }
        assert_eq!(literal.restore(&code.restore(&text)), expected, "{text:?}");
    }
}

#[test]
fn malformed_tokens_stay_as_text() {
    let mut code = Store::new(SENTINEL, "CODE");
    code.put("v".to_owned());
    let cases = [
        "\u{e000}CODE0",
        "\u{e000}CODE\u{e000}",
        "\u{e000}CODE00\u{e000}",
        "\u{e000}CODE1\u{e000}",
        "\u{e000}\u{e000}CODE0\u{e000}",
        "\u{e000}CODE99999999999999999999999\u{e000}",
    ]
    .map(|text| code.restore(text));
    assert_eq!(
        cases,
        [
            "\u{e000}CODE0",
            "\u{e000}CODE\u{e000}",
            "\u{e000}CODE00\u{e000}",
            "\u{e000}CODE1\u{e000}",
            "\u{e000}v",
            "\u{e000}CODE99999999999999999999999\u{e000}",
        ]
    );
}
