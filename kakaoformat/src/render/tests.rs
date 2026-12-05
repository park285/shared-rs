use serde::Deserialize;

use std::time::{Duration, Instant};

use super::render;
use crate::document::{MAX_NESTING, MAX_TABLE_COLUMNS, MAX_TABLE_OUTPUT_LINES, MAX_TABLE_ROWS};
use crate::{code_ranges, escape_markdown};

#[derive(Deserialize)]
struct Record {
    input: String,
    render: String,
    escape: String,
    code: Option<Vec<Range>>,
}

#[derive(Deserialize, PartialEq, Eq, Debug)]
struct Range {
    start: usize,
    end: usize,
    body_start: usize,
    body_end: usize,
    indent: String,
    language: String,
    width: usize,
    block: bool,
    fenced: bool,
    container: bool,
}

fn records() -> Vec<Record> {
    include_str!("../../testdata/go-oracle.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).expect("oracle record"))
        .collect()
}

#[test]
fn render_matches_go_oracle() {
    let mismatches: Vec<String> = records()
        .iter()
        .filter_map(|record| {
            let got = render(&record.input);
            (got != record.render).then(|| {
                format!(
                    "input={:?}\n  got ={got:?}\n  want={:?}",
                    record.input, record.render
                )
            })
        })
        .collect();
    assert!(
        mismatches.is_empty(),
        "{} mismatches\n{}",
        mismatches.len(),
        mismatches
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn escape_and_code_ranges_match_go_oracle() {
    for record in records() {
        assert_eq!(
            escape_markdown(&record.input),
            record.escape,
            "{:?}",
            record.input
        );
        let got: Vec<Range> = code_ranges(&record.input)
            .into_iter()
            .map(|range| Range {
                start: range.start,
                end: range.end,
                body_start: range.body_start,
                body_end: range.body_end,
                indent: range.indent.to_owned(),
                language: range.language.to_owned(),
                width: range.width,
                block: range.block,
                fenced: range.fenced,
                container: range.container,
            })
            .collect();
        assert_eq!(got, record.code.unwrap_or_default(), "{:?}", record.input);
    }
}

#[test]
fn escaped_literals_render_back_to_input() {
    let literals = [
        "&amp;",
        "1) item",
        "0)",
        "0.",
        "a &#42; b",
        "https://example.com/a*b*?x=&amp;",
        "<tag>literal</tag>",
        "__literal__",
        "[a](https://example.com/a_(b))",
        "[x](y)",
        "**hello**",
        "# title",
        "- item",
        "1. item",
        "a|b",
        "~~literal~~",
        "https://example.com/a_b",
        r"C:\folder\file",
        "> quoted",
    ];
    for input in literals {
        assert_eq!(render(&escape_markdown(input)), input);
    }
}

#[test]
fn escaped_pipes_stay_inside_table_cells() {
    let input = format!(
        "| expression | description |\n| --- | --- |\n| {} | preserved |",
        escape_markdown("|x|")
    );
    let got = render(&input);
    assert!(got.contains("|x|") && got.contains("preserved"), "{got:?}");
}

#[test]
fn oversized_tables_stay_raw() {
    for columns in [2, MAX_TABLE_COLUMNS + 1] {
        let row =
            |cell: &dyn Fn(usize) -> String| (0..columns).map(cell).collect::<String>() + "|\n";
        let mut input = row(&|column| format!("| H{column} "));
        input.push_str(&row(&|_| "| --- ".to_owned()));
        for line in 0..=MAX_TABLE_ROWS {
            input.push_str(&row(&|column| format!("| R{line}C{column} ")));
        }
        assert_eq!(render(&input), input.trim(), "{columns} columns");
    }
}

#[test]
fn table_budget_keeps_later_tables_raw() {
    let table = format!(
        "|{}\n|{}\n{}",
        " name |".repeat(10),
        " --- |".repeat(10),
        format!("|{}\n", " value |".repeat(10)).repeat(199)
    );
    let first = format!(
        "{}name\n{}",
        "name | ".repeat(9),
        format!("{}value\n", "value | ".repeat(9)).repeat(199)
    );
    assert_eq!(render(&format!("{table}\n{table}")), first + table.trim());
}

#[test]
fn oversized_table_keeps_empty_last_row() {
    let input = format!("| A |\n| --- |\n{}|", "| value |\n".repeat(MAX_TABLE_ROWS));
    assert_eq!(render(&input), input);
}

#[test]
fn table_output_is_capped() {
    let mut input = format!("|{}\n|{}\n", " col |".repeat(100), " --- |".repeat(100));
    input.push_str(&format!("|{}\n", " v |".repeat(100)).repeat(1000));
    let lines = render(&input).matches('\n').count() + 1;
    assert!(lines <= MAX_TABLE_OUTPUT_LINES + 10, "{lines} lines");
}

fn assert_renders_in_bounded_time<const N: usize>(shapes: [(String, &str); N]) {
    for (input, prefix) in shapes {
        let started = Instant::now();
        let output = render(&input);
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{prefix:?} {:?}",
            started.elapsed()
        );
        assert!(output.starts_with(prefix), "{:?}", &output[..60]);
    }
}

#[test]
fn large_inputs_render_in_bounded_time() {
    assert_renders_in_bounded_time([
        (
            "*굵게* 그리고 _기울임_ 텍스트 ".repeat(20_000),
            "굵게 그리고 기울임 텍스트",
        ),
        (
            "*x https://a.b/c*d ".repeat(20_000),
            "x https://a.b/cd x https://a.b",
        ),
        (
            "> *굵게* 인용 _기울임_\n".repeat(20_000),
            "> 굵게 인용 기울임\n> 굵게 인용 기울임",
        ),
        (
            "- *굵게* 항목 _기울임_\n".repeat(20_000),
            "- 굵게 항목 기울임\n- 굵게 항목 기울임",
        ),
        ("a\rb *c* ".repeat(20_000), "a\rb c a\rb c a\rb c"),
        (
            "http://a ".to_owned() + &"~~a ".repeat(15_000),
            "http://a ~~a ~~a",
        ),
        ("~~a ".repeat(100_000), "~~a ~~a ~~a"),
    ]);
}

#[test]
fn adversarial_inputs_render_in_bounded_time() {
    assert_renders_in_bounded_time([
        (
            format!("_x http://a/a{}a", "_".repeat(50_000)),
            "_x http://a/a___",
        ),
        (format!("http://a/{}", "\\".repeat(50_000)), "http://a/\\\\"),
        (
            format!("{} http://u", "[l](http://x) _a ".repeat(10_000)),
            "l( http://x ) _a",
        ),
        ("x <sup>".repeat(20_000), "x <sup>x <sup>"),
        (
            format!("*x http://a*{}", "http://a*".repeat(10_000)),
            "x http://ahttp://a",
        ),
        (
            ('\u{e000}'..='\u{f8fd}').collect::<String>().repeat(4),
            "\u{e000}\u{e001}\u{e002}",
        ),
    ]);
}

#[test]
fn literal_markers_next_to_code_text_survive() {
    let cases = ["`x` *\u{200b}CODE0*\u{200b}", "`x` *\u{200b}CODE0`y`"].map(render);
    assert_eq!(
        cases,
        [
            "x *\u{200b}CODE0*\u{200b}".to_owned(),
            "x *\u{200b}CODE0y".to_owned(),
        ]
    );
}

fn nested(depth: usize) -> [String; 4] {
    [
        ">".repeat(depth) + "a",
        "- ".repeat(depth) + "a",
        "*".repeat(depth) + "a" + &"*".repeat(depth),
        "![".repeat(depth) + "a" + &"](x)".repeat(depth),
    ]
}

#[test]
fn nesting_beyond_the_limit_stays_unrendered() {
    let rendered = std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(|| {
            let shallow = nested(MAX_NESTING / 2 - 2).map(|input| render(&input) != input);
            let deep = nested(20_000).map(|input| render(&input) == input);
            (shallow, deep)
        })
        .expect("spawn")
        .join()
        .expect("render");
    assert_eq!(rendered, ([true; 4], [true; 4]));
}

#[test]
fn link_labels_fold_case_like_go() {
    let labels = [
        "[µ](μ)",
        "[ſ](s)",
        "[ς](σ)",
        "[İ](i\u{307})",
        "[ı](i)",
        "[\u{212a}](k)",
        "[ᾳ](ᾼ)",
        "[ß](ẞ)",
        "[ß](ss)",
        "[ǅ](ǆ)",
    ]
    .map(|input| !render(input).contains("( "));
    assert_eq!(
        labels,
        [
            true, true, true, false, false, true, true, true, false, true
        ]
    );
}

#[test]
fn inputs_with_nul_stay_unchanged() {
    for input in ["\0CODE0\0", "**a**\0"] {
        assert_eq!(render(input), input);
    }
}
