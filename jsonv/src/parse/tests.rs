use super::{Invalid, Member, Numbers, Scalar, Syntax, Visit, validate_bytes};

const GO_JSONTEXT: &str = include_str!("../../testdata/go-jsontext.tsv");
const GO_GRAMMAR: Syntax = Syntax {
    max_depth: u8::MAX,
    numbers: Numbers::Unbounded,
};

fn records() -> impl Iterator<Item = (Vec<u8>, bool)> {
    GO_JSONTEXT.lines().map(|line| {
        let (input, valid) = line.split_once('\t').expect("oracle record");
        let bytes = (0..input.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&input[at..at + 2], 16).expect("hex"))
            .collect();
        (bytes, valid == "1")
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Tree {
    Scalar(String),
    Array(Vec<Self>),
    Object(Vec<(String, Self)>),
}

struct Build;

impl<'a> Visit<'a> for Build {
    type Value = Tree;

    fn scalar(&mut self, scalar: Scalar<'a>) -> Result<Tree, Invalid> {
        Ok(Tree::Scalar(match scalar {
            Scalar::Null => "null".to_owned(),
            Scalar::Bool(flag) => flag.to_string(),
            Scalar::String(text) => format!("s:{text}"),
            Scalar::Number("13") => return Err(Invalid),
            Scalar::Number(lexeme) => format!("n:{lexeme}"),
        }))
    }

    fn array(&mut self, items: Vec<Tree>) -> Tree {
        Tree::Array(items)
    }

    fn object(&mut self, members: Vec<Member<'a, Tree>>) -> Tree {
        Tree::Object(
            members
                .into_iter()
                .map(|(name, value)| (name.into_owned(), value))
                .collect(),
        )
    }
}

fn scalar(text: &str) -> Tree {
    Tree::Scalar(text.to_owned())
}

#[test]
fn go_grammar_accepts_exactly_what_go_jsontext_accepts() {
    let mut checked = 0;
    for (bytes, go) in records() {
        let ours = std::str::from_utf8(&bytes).is_ok_and(|text| GO_GRAMMAR.validate(text).is_ok());
        assert_eq!(ours, go, "{:?}", String::from_utf8_lossy(&bytes));
        checked += 1;
    }
    assert_eq!(checked, 3_222);
}

#[test]
fn validate_bytes_accepts_what_both_go_and_serde_json_accept() {
    for (bytes, go) in records() {
        let serde = serde_json::from_slice::<serde_json::Value>(&bytes).is_ok();
        assert_eq!(
            validate_bytes(&bytes).is_ok(),
            go && serde,
            "{:?}",
            String::from_utf8_lossy(&bytes)
        );
    }
}

#[test]
fn parse_and_validate_agree_on_every_go_record() {
    for (bytes, _) in records() {
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        let checked = Syntax::SERDE.validate(text).is_ok();
        let built = Syntax::SERDE.parse(text, &mut Build);
        let refused = built.is_err() && text.contains("13");
        assert!(checked == built.is_ok() || refused, "{text:?}");
    }
}

#[test]
fn validate_bytes_returns_the_checked_text() {
    assert_eq!(validate_bytes(br#" {"a":1} "#), Ok(r#" {"a":1} "#));
    assert_eq!(validate_bytes(b"\"\xff\""), Err(Invalid));
}

#[test]
fn parse_keeps_order_lexemes_and_decoded_text() {
    let text = r#"{"b":[1.50,"x\n",true],"\u0061":null,"c":{}}"#;
    assert_eq!(
        Syntax::SERDE.parse(text, &mut Build),
        Ok(Tree::Object(vec![
            (
                "b".to_owned(),
                Tree::Array(vec![scalar("n:1.50"), scalar("s:x\n"), scalar("true")])
            ),
            ("a".to_owned(), scalar("null")),
            ("c".to_owned(), Tree::Object(Vec::new())),
        ]))
    );
}

#[test]
fn visitor_errors_stop_the_parse() {
    assert_eq!(Syntax::SERDE.parse("[1,13]", &mut Build), Err(Invalid));
}

#[test]
fn limits_come_from_the_syntax() {
    let shallow = Syntax {
        max_depth: 2,
        numbers: Numbers::Unbounded,
    };
    assert!(shallow.validate("[[1e400]]").is_ok());
    assert!(shallow.validate("[[[]]]").is_err());
    assert!(Syntax::SERDE.validate("[[1e400]]").is_err());
    let deepest = format!("{}{}", "[".repeat(255), "]".repeat(255));
    assert!(GO_GRAMMAR.validate(&deepest).is_ok());
    assert!(GO_GRAMMAR.validate(&format!("[{deepest}]")).is_err());
}
