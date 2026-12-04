use super::constant_time_eq;

#[test]
fn only_identical_strings_match() {
    let verdicts = [
        constant_time_eq("secret", "secret"),
        constant_time_eq("", ""),
        constant_time_eq("secret", "secreT"),
        constant_time_eq("secret", "secret "),
        constant_time_eq("", "secret"),
    ];
    assert_eq!(verdicts, [true, true, false, false, false]);
}
