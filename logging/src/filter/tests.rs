use super::*;

#[test]
fn unset_and_blank_values_leave_the_default_to_the_caller() {
    for raw in [None, Some(""), Some("   "), Some(" \t ")] {
        assert_eq!(rust_log_filter(raw), Ok(None), "{raw:?}");
    }
}

#[test]
fn levels_spacing_and_prefix_specificity_are_accepted() {
    for (raw, level) in [
        ("off", LevelFilter::OFF),
        ("error", LevelFilter::ERROR),
        ("warn", LevelFilter::WARN),
        ("info", LevelFilter::INFO),
        ("debug", LevelFilter::DEBUG),
        ("trace", LevelFilter::TRACE),
    ] {
        let filter = rust_log_filter(Some(raw)).expect("level").expect("set");
        assert_eq!(filter.default_level(), Some(level), "{raw}");
    }
    let filter = rust_log_filter(Some("info, iris_daemon = warn, iris_daemon::health=debug"))
        .expect("target directives")
        .expect("set");
    let enabled = |target: &str, level: LevelFilter| {
        filter.would_enable(target, &level.into_level().expect("level"))
    };
    assert_eq!(filter.default_level(), Some(LevelFilter::INFO));
    assert!(enabled("iris_daemon::health::probe", LevelFilter::DEBUG));
    assert!(!enabled("iris_daemon::watch", LevelFilter::INFO));
}

#[test]
fn duplicates_extended_syntax_and_excess_input_fail() {
    let sized = |bytes: usize| format!("{}=info", "x".repeat(bytes - "=info".len()));
    let listed = |count: usize| {
        let directives: Vec<String> = (0..count).map(|index| format!("x{index}=info")).collect();
        directives.join(",")
    };
    for allowed in [sized(4096), listed(64)] {
        assert!(rust_log_filter(Some(&allowed)).is_ok());
    }
    let (oversized, crowded) = (sized(4097), listed(65));
    for invalid in [
        "=@= not a directive",
        "info,warn",
        "iris_daemon=info,iris_daemon=debug",
        "iris daemon=info",
        "iris_daemon[span]=info",
        "iris_daemon={field=value}",
        "iris_daemon=INFO",
        "info,",
        oversized.as_str(),
        crowded.as_str(),
    ] {
        let error = rust_log_filter(Some(invalid)).expect_err(invalid);
        assert!(
            error.to_string().starts_with("invalid RUST_LOG: "),
            "{error}"
        );
    }
}
