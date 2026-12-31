use super::civil_date;

const fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

const fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => unreachable!(),
    }
}

#[test]
fn civil_date_matches_gregorian_landmarks() {
    for (days, expected) in [
        (-719_468, (0, 3, 1)),
        (-1, (1969, 12, 31)),
        (0, (1970, 1, 1)),
        (11_016, (2000, 2, 29)),
        (19_782, (2024, 2, 29)),
        (47_541, (2100, 3, 1)),
        (2_932_896, (9999, 12, 31)),
    ] {
        assert_eq!(civil_date(days), expected, "days={days}");
    }
}

const EPOCH: (i64, i64, i64) = civil_date(0);

#[test]
fn civil_date_evaluates_in_const_context() {
    assert_eq!(EPOCH, (1970, 1, 1));
}

#[test]
fn civil_date_covers_every_i64_day_count() {
    for (days, expected) in [
        (i64::MIN, (-25_252_734_927_764_585, 6, 7)),
        (i64::MIN + 719_468, (-25_252_734_927_762_615, 4, 7)),
        (i64::MAX - 719_468, (25_252_734_927_766_554, 9, 25)),
        (i64::MAX - 719_467, (25_252_734_927_766_554, 9, 26)),
        (i64::MAX, (25_252_734_927_768_524, 7, 27)),
    ] {
        assert_eq!(civil_date(days), expected, "days={days}");
    }
}

#[test]
fn civil_date_steps_monotonically_across_full_positive_and_negative_eras() {
    let check_era = |start_days: i64| {
        let (mut year, mut month, mut day) = civil_date(start_days);
        for offset in 1..146_097_i64 {
            day += 1;
            if day > days_in_month(year, month) {
                day = 1;
                month += 1;
                if month > 12 {
                    month = 1;
                    year += 1;
                }
            }
            assert_eq!(
                civil_date(start_days + offset),
                (year, month, day),
                "days={}",
                start_days + offset
            );
        }
    };
    check_era(-62_091);
    check_era(-208_188);
}
