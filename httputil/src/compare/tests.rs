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

#[test]
fn handles_binary_slices_and_varied_lengths() {
    let left = vec![0xAAu8; 1024];
    let mut right = left.clone();
    assert!(constant_time_eq(&left, &right));
    right[1023] ^= 0x01;
    assert!(!constant_time_eq(&left, &right));
    assert!(!constant_time_eq(
        b"short".as_slice(),
        b"shorter".as_slice()
    ));
}
