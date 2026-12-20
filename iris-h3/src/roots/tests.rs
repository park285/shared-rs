use std::assert_matches;

use super::{
    TrustAnchors, load_pinned_trust_anchors, load_trust_anchors, parse_pinned_trust_anchors,
    parse_trust_anchors,
};
use crate::Kind;

fn certificate() -> String {
    let key = rcgen::KeyPair::generate().expect("CA key");
    let mut params =
        rcgen::CertificateParams::new(vec!["localhost".to_owned()]).expect("CA params");
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
    params.self_signed(&key).expect("CA cert").pem()
}

fn non_ca_certificate() -> String {
    let key = rcgen::KeyPair::generate().expect("leaf key");
    let mut params = rcgen::CertificateParams::new(vec!["localhost".to_owned()]).expect("leaf");
    params.is_ca = rcgen::IsCa::ExplicitNoCa;
    params.self_signed(&key).expect("leaf cert").pem()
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
    let pinned_error =
        load_pinned_trust_anchors(&directory.path().join("missing.pem")).expect_err("missing");
    let pinned_source = std::error::Error::source(&pinned_error)
        .and_then(|source| source.downcast_ref::<std::io::Error>());
    assert_matches!(
        pinned_source.map(std::io::Error::kind),
        Some(std::io::ErrorKind::NotFound)
    );
}

#[test]
fn default_loaders_return_webpki_and_pinned_loaders_opt_in() {
    let pem = certificate();
    let default_parsed = parse_trust_anchors(pem.as_bytes()).expect("default parsed");
    assert_matches!(default_parsed, TrustAnchors::WebPki(_));
    let pinned_parsed = parse_pinned_trust_anchors(pem.as_bytes()).expect("pinned parsed");
    assert_matches!(pinned_parsed, TrustAnchors::PinnedLeaves { .. });

    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("ca.pem");
    std::fs::write(&path, pem.as_bytes()).expect("write");
    assert_matches!(
        load_trust_anchors(&path).expect("default loaded"),
        TrustAnchors::WebPki(_)
    );
    assert_matches!(
        load_pinned_trust_anchors(&path).expect("pinned loaded"),
        TrustAnchors::PinnedLeaves { .. }
    );
}

#[test]
fn pinned_trust_anchors_keep_non_ca_leaves_out_of_root_store() {
    let ca_key = rcgen::KeyPair::generate().expect("CA key");
    let mut ca = rcgen::CertificateParams::new(Vec::<String>::new()).expect("CA params");
    ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca_cert = ca.self_signed(&ca_key).expect("CA cert");

    let mut leaf = rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned()]).expect("leaf");
    leaf.is_ca = rcgen::IsCa::ExplicitNoCa;
    let issuer = rcgen::Issuer::new(ca, ca_key);
    let leaf_cert = leaf
        .signed_by(&rcgen::KeyPair::generate().expect("leaf key"), &issuer)
        .expect("leaf cert");

    let leaf_only_pem = leaf_cert.pem();
    let leaf_only = parse_pinned_trust_anchors(leaf_only_pem.as_bytes()).expect("leaf only");
    assert!(leaf_only.store().is_empty());
    assert_eq!(leaf_only.len(), 1);
    assert!(!leaf_only.is_empty());

    let mixed_pem = format!("{}{}", ca_cert.pem(), leaf_cert.pem());
    let mixed = parse_pinned_trust_anchors(mixed_pem.as_bytes()).expect("mixed");
    assert_eq!(mixed.store().len(), 1);
    assert_eq!(mixed.len(), 2);

    let from_der =
        TrustAnchors::pinned_leaves_from_der(vec![leaf_cert.der().clone()]).expect("from der");
    assert!(from_der.store().is_empty());
    assert_eq!(from_der.len(), 1);
}

#[test]
fn pinned_bundle_validates_every_leaf_and_preserves_only_ca_anchors_in_order() {
    let first = certificate();
    let second = certificate();
    let leaf = non_ca_certificate();
    let mixed = format!("{leaf}{first}{leaf}{second}{leaf}");
    let pinned = parse_pinned_trust_anchors(mixed.as_bytes()).expect("mixed bundle");
    let authorities = parse_trust_anchors(format!("{first}{second}").as_bytes()).expect("CAs");
    assert_eq!(pinned.len(), 5);
    assert_eq!(pinned.store().roots, authorities.store().roots);
    let invalid =
        format!("{mixed}-----BEGIN CERTIFICATE-----\naW52YWxpZA==\n-----END CERTIFICATE-----\n");
    assert_eq!(
        parse_pinned_trust_anchors(invalid.as_bytes())
            .expect_err("invalid DER")
            .kind(),
        Kind::Config
    );
}

#[test]
fn webpki_loaders_reject_non_ca_and_non_cert_sign_certificates() {
    let leaf_pem = non_ca_certificate();
    let err = parse_trust_anchors(leaf_pem.as_bytes()).expect_err("non-CA leaf");
    assert_eq!(err.kind(), Kind::Config);

    let key = rcgen::KeyPair::generate().expect("CA key");
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).expect("CA params");
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
    let no_cert_sign = params.self_signed(&key).expect("CA without keyCertSign");
    let ku_err =
        parse_trust_anchors(no_cert_sign.pem().as_bytes()).expect_err("missing keyCertSign");
    assert_eq!(ku_err.kind(), Kind::Config);

    let der_err = TrustAnchors::from_der(std::slice::from_ref(no_cert_sign.der()))
        .expect_err("from_der rejects missing keyCertSign");
    assert_eq!(der_err.kind(), Kind::Config);
}
