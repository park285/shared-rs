use super::parse_roots;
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
    let roots = parse_roots(bundle.as_bytes()).expect("two certificates");
    assert_eq!(roots.len(), 2);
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
        with_headers,
        "-----BEGIN CERTIFICATE-----\naW52YWxpZA==\n-----END CERTIFICATE-----\n".to_owned(),
        "-----BEGIN CERTIFICATE-----\nnot base64\n".to_owned(),
        " \n\t\n".to_owned(),
    ];
    for pem in cases {
        let error = parse_roots(pem.as_bytes()).expect_err(&pem);
        assert_eq!(error.kind(), Kind::Config, "{error}");
        assert!(
            error.to_string().starts_with("parse H3 CA cert file: "),
            "{error}"
        );
    }
}
