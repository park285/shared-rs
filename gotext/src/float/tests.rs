use super::{format_g, format_json};

#[test]
fn shortest_digit_ties_round_to_even_like_go() {
    for (exact, g, json) in [
        (
            "82080058698655.625",
            "8.208005869865562e+13",
            "82080058698655.62",
        ),
        (
            "-85211181640625.125",
            "-8.521118164062512e+13",
            "-85211181640625.12",
        ),
        (
            "5.9604644775390625e-8",
            "5.960464477539063e-08",
            "5.960464477539063e-8",
        ),
    ] {
        let value: f64 = exact.parse().expect("exact binary value");
        assert_eq!(format_g(value), g, "{exact}");
        assert_eq!(format_json(value).as_deref(), Some(json), "{exact}");
    }
}

#[test]
fn layouts_follow_the_go_thresholds() {
    for (value, g, json) in [
        (-0.0, "-0", "-0"),
        (1e21, "1e+21", "1e+21"),
        (1e-7, "1e-07", "1e-7"),
        (1.5e-6, "1.5e-06", "0.0000015"),
        (123_456.0, "123456", "123456"),
        (1_234_567.0, "1.234567e+06", "1234567"),
        (1e-4, "0.0001", "0.0001"),
        (1e-5, "1e-05", "0.00001"),
        (5e-324, "5e-324", "5e-324"),
    ] {
        assert_eq!(format_g(value), g, "{value:e}");
        assert_eq!(format_json(value).as_deref(), Some(json), "{value:e}");
    }
}

#[test]
fn non_finite_values_have_go_g_text_and_no_json_text() {
    assert_eq!(format_g(f64::NAN), "NaN");
    assert_eq!(format_g(f64::INFINITY), "+Inf");
    assert_eq!(format_g(f64::NEG_INFINITY), "-Inf");
    assert_eq!(format_json(f64::NAN), None);
    assert_eq!(format_json(f64::INFINITY), None);
}
