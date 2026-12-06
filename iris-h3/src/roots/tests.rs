use std::assert_matches;

use super::{load_trust_anchors, parse_trust_anchors};
use crate::Kind;

fn certificate() -> String {
    rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])
        .expect("certificate")
        .cert
        .pem()
}

#[test]
fn ca_bundle_accepts_certificate_blocks_with_blank_lines() {
    let bundle = format!("\n{}\n\n{}\n", certificate(), certificate());
    let anchors = parse_trust_anchors(bundle.as_bytes()).expect("two certificates");
    assert_eq!(anchors.len(), 2);
}

#[test]
fn ca_bundle_accepts_crlf_and_trailing_whitespace() {
    let crlf = format!("{}{}", certificate(), certificate()).replace('\n', "\r\n");
    let padded = certificate().replace('\n', " \t\n");
    for bundle in [crlf, padded] {
        let anchors = parse_trust_anchors(bundle.as_bytes()).expect(&bundle);
        assert!(!anchors.is_empty(), "{bundle}");
    }
}

#[test]
fn ca_bundle_rejects_anything_but_plain_certificates() {
    let first = certificate();
    let with_headers = first.replacen(
        "-----BEGIN CERTIFICATE-----\n",
        "-----BEGIN CERTIFICATE-----\nProc-Type: 4,ENCRYPTED\n\n",
        1,
    );
    let cases = [
        format!("leading\n{first}"),
        format!("{first}trailing"),
        format!("{first}-----BEGIN PRIVATE KEY-----\naW52YWxpZA==\n-----END PRIVATE KEY-----\n"),
        format!("-----BEGIN FOO-----\naW52YWxpZA==\n-----END FOO-----\n{first}"),
        format!("{first}-----BEGIN CERTIFICATE-----\n"),
        with_headers,
        "-----BEGIN CERTIFICATE-----\naW52YWxpZA==\n-----END CERTIFICATE-----\n".to_owned(),
        "-----BEGIN CERTIFICATE-----\nnot base64\n".to_owned(),
        " \n\t\n".to_owned(),
    ];
    for pem in cases {
        let error = parse_trust_anchors(pem.as_bytes()).expect_err(&pem);
        assert_eq!(error.kind(), Kind::Config, "{error}");
        assert!(
            error.to_string().starts_with("parse H3 CA cert file: "),
            "{error}"
        );
    }
}

#[test]
fn load_trust_anchors_keeps_the_io_error_as_source() {
    let directory = tempfile::tempdir().expect("tempdir");
    let error = load_trust_anchors(&directory.path().join("missing.pem")).expect_err("missing");
    let source = std::error::Error::source(&error)
        .and_then(|source| source.downcast_ref::<std::io::Error>());
    assert_matches!(
        source.map(std::io::Error::kind),
        Some(std::io::ErrorKind::NotFound)
    );
}
