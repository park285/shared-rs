use super::super::Policy;
use super::super::redact::{KeyClass, REDACTED, normalize_key, redact_diagnostic, redact_rendered};
use super::POLICY;

const CBGK: Policy = Policy {
    privacy_keys: &["room", "thread_id", "session_thread_id"],
    dotted_groups: false,
};

const MASKED: [&str; 33] = [
    "room",
    "Room-Name",
    " THREAD-ID ",
    "user.name",
    "token",
    "Bot-Token",
    "access_token",
    "password",
    "pwd",
    "passwd",
    "secret",
    "client_secret",
    "api_key",
    "APIKEY",
    "private_key",
    "secret_key",
    "authorization",
    "Proxy-Authorization",
    "auth_header",
    "cookie",
    "webhook_url",
    "database_url",
    "postgres_dsn",
    "connection_url",
    "chat_id",
    "x_token",
    "my-secret",
    "db.password",
    "a_pwd",
    "b_passwd",
    "c_api_key",
    "d_private_key",
    "e_secret_key",
];

#[test]
fn keys_normalize_before_matching() {
    assert_eq!(normalize_key(" Thread-Id\t"), "thread_id");
    assert_eq!(normalize_key("session.thread id"), "session_thread_id");
    assert_eq!(normalize_key("\u{130}D"), "id");
    assert_eq!(normalize_key("\u{212a}EY"), "key");
}

#[test]
fn privacy_and_sensitive_keys_are_masked() {
    for key in MASKED {
        assert_eq!(KeyClass::of(key, POLICY), KeyClass::Masked, "key {key:?}");
    }
    let plain = [
        "room_id",
        "tokens",
        "monkey",
        "keys",
        "secrets",
        "token_count",
        "",
        "user",
    ];
    for key in plain {
        assert_eq!(KeyClass::of(key, POLICY), KeyClass::Plain, "key {key:?}");
    }
    for key in ["key", " KEY ", "\u{212a}ey"] {
        assert_eq!(KeyClass::of(key, POLICY), KeyClass::Broad, "key {key:?}");
    }
}

#[test]
fn broad_key_masks_only_secret_like_values() {
    let secret = [
        "access-token",
        " API_KEY ",
        "sk_x",
        "GHP_x",
        "xoxb-1",
        "AKIAx",
        "eyJx",
        "AAAAaaaa1111AAAAaaaa1111",
        "Aa1_-.+/=Aa1_-.+/=Aa1_-.",
    ];
    for value in secret {
        assert_eq!(KeyClass::Broad.sanitize(value), REDACTED, "value {value:?}");
    }
    let shown = [
        "status",
        "aaaaaaaaaaaaaaaaaaaaaaaa1",
        "AAAAaaaa1111AAAAaaaa111",
        "AAAAaaaa1111AAAAaaaa1111!",
    ];
    for value in shown {
        assert_eq!(KeyClass::Broad.sanitize(value), value, "value {value:?}");
    }
    assert_eq!(
        KeyClass::Broad.sanitize("x token=abc"),
        "x token=***REDACTED***"
    );
}

#[test]
fn diagnostics_redact_bearer_query_url_and_assignments() {
    let cases = [
        (
            "Authorization: Bearer abc.def",
            "Authorization: ***REDACTED***",
        ),
        ("call bearer\tq1 done", "call bearer\t***REDACTED*** done"),
        ("GET /x?key=v1&x=2", "GET /x?key=***REDACTED***&x=2"),
        (
            "dial postgres://u:x@db/app",
            "dial postgres://***REDACTED***@db/app",
        ),
        ("token=abc, next", "token=***REDACTED***, next"),
        ("api-key=\"k v\" rest", "api-key=***REDACTED*** rest"),
        ("\"password\": \"a\\\"b\"", "\"password\": ***REDACTED***"),
        ("cookie: a=b; c=d\r\nnext", "cookie: ***REDACTED***\r\nnext"),
        ("Cookie: ;sid=abc", "Cookie: ***REDACTED***"),
        (
            "authorization: , Basic abc\r\nnext",
            "authorization: ***REDACTED***\r\nnext",
        ),
        ("cookie=&sid=abc", "cookie=***REDACTED***"),
        ("Cookie:\r\nsid=abc", "Cookie:\r\nsid=abc"),
        ("token=;sid=abc", "token=;sid=abc"),
        ("plain text", "plain text"),
        ("\u{17f}ecret=x", "\u{17f}ecret=x"),
        ("BEARER \u{212a}", "BEARER ***REDACTED***"),
    ];
    for (input, expected) in cases {
        assert_eq!(redact_diagnostic(input), expected, "input {input:?}");
    }
}

#[test]
fn privacy_keys_come_from_the_policy() {
    for key in ["Room", " THREAD-ID ", "session.thread.id", "target.room"] {
        assert_eq!(KeyClass::of(key, CBGK), KeyClass::Masked, "{key:?}");
    }
    for key in ["Room-Name", "user.name", "chat_id"] {
        assert_eq!(KeyClass::of(key, CBGK), KeyClass::Plain, "{key:?}");
        assert_eq!(KeyClass::of(key, POLICY), KeyClass::Masked, "{key:?}");
    }
    let rendered = r#"{"session_thread_id": "s1"}"#;
    assert_eq!(
        redact_rendered(rendered, CBGK),
        format!(r#"{{"session_thread_id": {REDACTED}}}"#)
    );
    assert_eq!(redact_rendered(rendered, POLICY), rendered);
}
