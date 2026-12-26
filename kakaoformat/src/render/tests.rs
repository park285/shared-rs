use std::fmt::Write as _;
use std::time::{Duration, Instant};

use super::table::{MAX_TABLE_COLUMNS, MAX_TABLE_OUTPUT_LINES, MAX_TABLE_ROWS};
use super::{MAX_NESTING, render};
use crate::{CodeRange, code_ranges, escape_markdown};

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
fn escapes_preserve_utf8_and_reset_the_prefix_only_at_line_breaks() {
    for (input, expected) in [
        ("한🙂<α> &", "한🙂\\<α> \\&"),
        ("💡1. 항목\n\t12)\t끝", "💡1. 항목\n\t12\\)\t끝"),
        ("  + 항목\nx - y\n\t>", "  \\+ 항목\nx - y\n\t\\>"),
        ("123 . 1)\n01.", "123 . 1)\n01\\."),
        ("1.foo\n< x\n<", "1.foo\n< x\n<"),
        ("a\n\u{2003}#별*\t|", "a\n\u{2003}\\#별\\*\t\\|"),
    ] {
        assert_eq!(escape_markdown(input), expected, "{input:?}");
    }
}

#[test]
fn escapes_resume_after_ordinary_runs() {
    for length in [7, 8, 9, 15, 16, 17, 1000] {
        for run in ["x".repeat(length), "한".repeat(length)] {
            for (rest, expected) in [
                ("*", "\\*"),
                ("< x", "< x"),
                ("<x", "\\<x"),
                ("<", "<"),
                ("1. - > x", "1. - > x"),
                ("\n- x", "\n\\- x"),
                ("\n1. x", "\n1\\. x"),
                ("\n1.x", "\n1.x"),
            ] {
                assert_eq!(
                    escape_markdown(&format!("{run}{rest}")),
                    format!("{run}{expected}"),
                    "{length} {rest:?}"
                );
            }
        }
    }
}

#[test]
fn escapes_list_markers_after_long_digit_runs() {
    for length in [7, 8, 9, 15, 16, 17] {
        let digits = "7".repeat(length);
        for (rest, expected) in [
            (". x", "\\. x"),
            (".\tx", "\\.\tx"),
            (".", "\\."),
            (") x", "\\) x"),
            (")\tx", "\\)\tx"),
            (")", "\\)"),
            (".7 x", ".7 x"),
            (" 7. x", " 7. x"),
        ] {
            assert_eq!(
                escape_markdown(&format!("{digits}{rest}")),
                format!("{digits}{expected}"),
                "{length} {rest:?}"
            );
        }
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
fn a_pipe_after_a_run_of_backslashes_stays_in_its_cell() {
    for count in 1..=6 {
        let cell = format!("a{}|b", "\\".repeat(count));
        let table = format!("| H | R |\n| --- | --- |\n| {cell} | **right** |");
        let rendered = render(&table);
        assert!(rendered.starts_with("H | R\na"), "{rendered:?}");
        assert!(rendered.ends_with("|b | right"), "{rendered:?}");
        let extra = format!("{table} extra |");
        assert_eq!(render(&extra), extra);
    }
}

#[test]
fn unicode_space_before_a_pipe_is_cell_content_not_indentation() {
    for space in ['\u{a0}', '\u{2003}', '\u{3000}'] {
        for prefix in ["", " \t"] {
            let row = format!("{prefix}{space}| a\\\\|b |");
            let extra = format!("| H |\n| --- |\n{row}");
            assert_eq!(render(&extra), extra);
            let paired = format!("| H | R |\n| --- | --- |\n{row}");
            assert_eq!(render(&paired), format!("H | R\n{space} | a|b"));
        }
    }
    for prefix in ["", " ", "\t"] {
        let table = format!("| H |\n| --- |\n{prefix}| a\\\\|b |");
        assert_eq!(render(&table), "H\na|b");
    }
}

#[test]
fn table_rows_stop_at_each_source_line_ending() {
    for ending in ["\r", "\r\n", "\n"] {
        let input = format!("| H |\n| --- |\n| a |{ending}| b |");
        assert_eq!(render(&input), "H\na\nb", "{ending:?}");
    }
}

#[test]
fn multiline_cells_preserve_empty_lines_and_pad_exhausted_columns() {
    assert_eq!(
        render("| H |\n| --- |\n| a<br><BR />b<br> |"),
        "H\na\n|\nb\n|"
    );
    let input = "| L | R |\n| --- | --- |\n| a<br>b | c<br>d<br>e |";
    assert_eq!(render(input), "L | R\na | c\nb | d\n | e");
    assert_eq!(render("a<em   >b</em>c<brx>d"), "a<em   >b</em>c<brx>d");
}

#[test]
fn multiline_height_uses_the_remaining_table_budget() {
    let table = |breaks| format!("| H |\n| --- |\n| {}x |", "x<br>".repeat(breaks));
    let exact = table(MAX_TABLE_OUTPUT_LINES - 2);
    let rendered = format!("H\n{}x", "x\n".repeat(MAX_TABLE_OUTPUT_LINES - 2));
    assert_eq!(render(&exact), rendered);
    let next = "| B |\n| --- |\n| y |";
    assert_eq!(
        render(&format!("{exact}\n\n{next}")),
        format!("{rendered}\n{next}")
    );
    for oversized in [
        table(MAX_TABLE_OUTPUT_LINES - 1),
        format!("| H |\n| --- |\n| {} |", "<br>".repeat(5000)),
    ] {
        assert_eq!(render(&oversized), oversized);
        assert_eq!(
            render(&format!("{oversized}\n\n{next}")),
            format!("{oversized}\nB\ny")
        );
    }
}

#[test]
fn a_single_data_row_obeys_the_column_limit() {
    for width in [MAX_TABLE_COLUMNS, MAX_TABLE_COLUMNS + 1] {
        let row = |cell: &str| {
            std::iter::repeat_n(cell, width)
                .collect::<Vec<_>>()
                .join(" | ")
        };
        let text = format!("| {} |\n| {} |\n| {} |", row("H"), row("---"), row("v"));
        if width == MAX_TABLE_COLUMNS {
            assert_eq!(render(&text), format!("{}\n{}", row("H"), row("v")));
        } else {
            assert_eq!(render(&text), text);
        }
    }
}

#[test]
fn table_with_exact_max_data_rows_renders() {
    let mut input = "| H0 | H1 |\n| --- | --- |\n".to_owned();
    let mut expected = "H0 | H1\n".to_owned();
    for row in 0..MAX_TABLE_ROWS {
        let _ = writeln!(input, "| R{row}C0 | R{row}C1 |");
        if row > 0 {
            expected.push('\n');
        }
        let _ = write!(expected, "R{row}C0 | R{row}C1");
    }
    assert_eq!(render(&input), expected);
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
fn quoted_overflow_table_does_not_duplicate_quote_prefix() {
    let mut input = "> | H0 | H1 |\n> | --- | --- |\n".to_owned();
    for line in 0..=MAX_TABLE_ROWS {
        let _ = writeln!(input, "> | R{line}C0 | R{line}C1 |");
    }
    assert_eq!(render(&input), input.trim());

    let prefixed = format!("> intro\n>\n{input}");
    assert_eq!(render(&prefixed), format!("> intro\n{}", input.trim()));
}

#[test]
fn quoted_normal_table_prefixes_every_line_once() {
    let input = "> | a | **b** |\n> | --- | --- |\n> | c<br>d | e |";
    assert_eq!(render(input), "> a | b\n> c | e\n> d |");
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
    let input = format!(
        "| A |\n| --- |\n{}| |",
        "| value |\n".repeat(MAX_TABLE_ROWS)
    );
    assert_eq!(render(&input), input);
}

#[test]
fn table_output_is_capped() {
    let mut input = format!("|{}\n|{}\n", " col |".repeat(100), " --- |".repeat(100));
    input.push_str(&format!("|{}\n", " v |".repeat(100)).repeat(1000));
    let lines = render(&input).matches('\n').count() + 1;
    assert!(lines <= MAX_TABLE_OUTPUT_LINES + 10, "{lines} lines");
}

#[test]
fn links_with_soft_break_inside_quote_and_list_preserve_label() {
    assert_eq!(
        render("> [hello\n> world](https://example.com)"),
        "> hello\n> world( https://example.com )"
    );
    assert_eq!(
        render("- [hello\n  world](https://example.com)"),
        "- hello\n  world( https://example.com )"
    );
    assert_eq!(
        render("> [https://example.com](https://example.com)"),
        "> https://example.com"
    );
}

#[test]
fn scripts_handle_closed_nested_and_unclosed_tags() {
    assert_eq!(render("x<sup>2</sup> + y<sub>10</sub>"), "x² + y₁₀");
    assert_eq!(render("x<sup>a</sup>"), "x^(a)");
    assert_eq!(render("x <sup>unclosed **b**"), "x <sup>unclosed b");
    assert_eq!(render("<sup>outer<sub>1</sub>"), "<sup>outer₁");
    assert_eq!(
        render("[x<sup>2</sup>](https://example.com)"),
        "x²( https://example.com )"
    );
    assert_eq!(
        render("| col |\n| --- |\n| a<sup>2</sup><br>b<sub>0</sub> |"),
        "col\na²\nb₀"
    );
}

#[test]
fn nul_pua_stand_ins_and_form_feed_render_without_bailing_out() {
    assert_eq!(render("**bold**\0**end**"), "bold\0end");
    assert_eq!(
        render("**bold**\u{e000}\u{2e3a}\u{2e3b}\u{a673}\u{2e3f}\u{c}**end**"),
        "bold\u{e000}\u{2e3a}\u{2e3b}\u{a673}\u{2e3f}\u{c}end"
    );
}

#[test]
fn code_ranges_capture_inline_and_block_spans() {
    let input = "pre `a*b` mid\n\n```rust\nlet x = 1;\n```\n\n    indented\n";
    let ranges = code_ranges(input);
    assert_eq!(
        ranges,
        vec![
            CodeRange { start: 4, end: 9 },
            CodeRange { start: 15, end: 37 },
            CodeRange { start: 43, end: 52 },
        ]
    );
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
fn blocks_lists_footnotes_and_extra_column_tables_render() {
    assert_eq!(
        render("# Title\n\nParagraph\n\n- [x] one\n  two\n- [ ] three\n\n[^1]: note"),
        "Title\n\nParagraph\n\n- [x] one\n      two\n- [ ] three\n\n[1] note"
    );
    assert_eq!(render("<!-- hidden -->\nvisible<br>next"), "visible\nnext");
    let ragged = "| a |\n| --- |\n| c | d |";
    assert_eq!(render(ragged), ragged);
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
fn link_labels_collapse_when_lowercase_matches_destination() {
    for (input, want) in [
        ("[Foo](foo)", "foo"),
        (
            "[HTTPS://EXAMPLE.COM/Path](https://example.com/path)",
            "https://example.com/path",
        ),
        ("[İ](i\u{307})", "i\u{307}"),
        ("[ß](ẞ)", "ẞ"),
        ("[\u{212a}](k)", "k"),
        ("[ΟΣ](ος)", "ος"),
        ("[ǅ](ǆ)", "ǆ"),
        (
            "[Label](https://example.com)",
            "Label( https://example.com )",
        ),
        ("[](https://example.com)", "https://example.com"),
        ("[Label]()", "Label"),
    ] {
        assert_eq!(render(input), want, "{input:?}");
    }
}
