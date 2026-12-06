use std::sync::Arc;

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
};
use rustls::CertificateError;
use rustls::client::danger::ServerCertVerifier;
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};

use super::Verifier;
use crate::{Kind, QuicSettings, TrustAnchors, client_config, parse_trust_anchors};

fn leaf_params(name: &str) -> CertificateParams {
    let mut params = CertificateParams::new(vec![name.to_owned()]).expect("leaf params");
    params.distinguished_name.push(DnType::CommonName, "leaf");
    params.is_ca = IsCa::ExplicitNoCa;
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params
}

fn issued(params: &CertificateParams) -> (String, CertificateDer<'static>) {
    let ca_key = KeyPair::generate().expect("CA key");
    let mut ca = CertificateParams::new(Vec::<String>::new()).expect("CA params");
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let issuer = Issuer::new(ca, ca_key);
    let certificate = params
        .signed_by(&KeyPair::generate().expect("leaf key"), &issuer)
        .expect("leaf");
    (certificate.pem(), certificate.der().clone())
}

fn verify(listed: &str, presented: &CertificateDer<'_>, name: &str) -> Result<(), rustls::Error> {
    verify_with(
        &parse_trust_anchors(listed.as_bytes()).expect("anchors"),
        presented,
        name,
    )
}

fn verify_with(
    anchors: &TrustAnchors,
    presented: &CertificateDer<'_>,
    name: &str,
) -> Result<(), rustls::Error> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let leaves = match anchors {
        TrustAnchors::WebPki(_) => Vec::new(),
        TrustAnchors::PinnedLeaves { leaves, .. } => leaves.clone(),
    };
    let verifier = Verifier::new(Arc::clone(anchors.store()), leaves, provider).expect("verifier");
    let name = ServerName::try_from(name.to_owned()).expect("server name");
    verifier
        .verify_server_cert(presented, &[], &name, &[], UnixTime::now())
        .map(|_| ())
}

fn rejected(error: rustls::Error) -> CertificateError {
    match error {
        rustls::Error::InvalidCertificate(error) => error,
        other => panic!("unexpected error {other:?}"),
    }
}

#[test]
fn a_listed_leaf_is_trusted_like_go_roots() {
    let (pem, der) = issued(&leaf_params("127.0.0.1"));
    verify(&pem, &der, "127.0.0.1").expect("CA-issued leaf listed as root");
    let mut params = leaf_params("127.0.0.1");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let key = KeyPair::generate().expect("key");
    let self_signed = params.self_signed(&key).expect("self-signed");
    verify(&self_signed.pem(), self_signed.der(), "127.0.0.1")
        .expect("self-signed CA:TRUE leaf listed as root");
}

#[test]
fn a_listed_leaf_still_needs_its_name_validity_and_server_purpose() {
    let (pem, der) = issued(&leaf_params("127.0.0.1"));
    assert!(matches!(
        rejected(verify(&pem, &der, "127.0.0.2").expect_err("other IP")),
        CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. }
    ));
    let mut expired = leaf_params("127.0.0.1");
    expired.not_before = rcgen::date_time_ymd(2000, 1, 1);
    expired.not_after = rcgen::date_time_ymd(2001, 1, 1);
    let (pem, der) = issued(&expired);
    assert_eq!(
        rejected(verify(&pem, &der, "127.0.0.1").expect_err("expired")),
        CertificateError::Expired
    );
    let mut client_only = leaf_params("127.0.0.1");
    client_only.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    let (pem, der) = issued(&client_only);
    assert_eq!(
        rejected(verify(&pem, &der, "127.0.0.1").expect_err("client-only purpose")),
        CertificateError::InvalidPurpose
    );
}

#[test]
fn an_unlisted_leaf_needs_a_listed_issuer() {
    let (listed, _) = issued(&leaf_params("127.0.0.1"));
    let (_, other) = issued(&leaf_params("127.0.0.1"));
    assert_eq!(
        rejected(verify(&listed, &other, "127.0.0.1").expect_err("unrelated leaf")),
        CertificateError::UnknownIssuer
    );
}

#[test]
fn a_bare_store_trusts_only_webpki_chains() {
    let (pem, der) = issued(&leaf_params("127.0.0.1"));
    let store = Arc::clone(
        parse_trust_anchors(pem.as_bytes())
            .expect("anchors")
            .store(),
    );
    let anchors = TrustAnchors::from(store);
    assert_eq!(anchors.len(), 1);
    assert_eq!(
        rejected(verify_with(&anchors, &der, "127.0.0.1").expect_err("leaf only in store")),
        CertificateError::UnknownIssuer
    );
    assert!(client_config(&anchors, QuicSettings::STACK).is_ok());
}

#[test]
fn trust_anchors_from_der_trust_a_listed_leaf_like_pem_roots() {
    let (_, der) = issued(&leaf_params("127.0.0.1"));
    let anchors = TrustAnchors::from_der(vec![der.clone()]).expect("anchors");
    verify_with(&anchors, &der, "127.0.0.1").expect("listed leaf from DER");
    let empty = TrustAnchors::from_der(Vec::new()).map(|anchors| anchors.len());
    assert!(
        matches!(&empty, Err(error) if error.kind() == Kind::Config),
        "{empty:?}"
    );
}
