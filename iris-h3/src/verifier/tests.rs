use std::sync::Arc;

use rcgen::{
    BasicConstraints, CertificateParams, CustomExtension, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose,
};
use rustls::CertificateError;
use rustls::client::danger::ServerCertVerifier;
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};

use super::Verifier;
use crate::{
    Kind, QuicSettings, TrustAnchors, client_config, parse_pinned_trust_anchors,
    parse_trust_anchors,
};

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
        &parse_pinned_trust_anchors(listed.as_bytes()).expect("anchors"),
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
    let ca_key = KeyPair::generate().expect("CA key");
    let mut ca = CertificateParams::new(Vec::<String>::new()).expect("CA params");
    ca.distinguished_name
        .push(DnType::CommonName, "unrelated-bare-store-ca");
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let ca_cert = ca.self_signed(&ca_key).expect("CA cert");
    let (_, leaf_der) = issued(&leaf_params("127.0.0.1"));
    let store = Arc::clone(
        parse_trust_anchors(ca_cert.pem().as_bytes())
            .expect("anchors")
            .store(),
    );
    let anchors = TrustAnchors::from(store);
    assert_eq!(anchors.len(), 1);
    assert_eq!(
        rejected(verify_with(&anchors, &leaf_der, "127.0.0.1").expect_err("unrelated leaf")),
        CertificateError::UnknownIssuer
    );
    assert!(client_config(&anchors, QuicSettings::STACK).is_ok());
}

#[test]
fn trust_anchors_from_der_defaults_to_webpki_and_rejects_non_ca_leaf() {
    let (_, der) = issued(&leaf_params("127.0.0.1"));
    let non_ca = TrustAnchors::from_der(std::slice::from_ref(&der)).expect_err("non-CA leaf");
    assert_eq!(non_ca.kind(), Kind::Config);
    let ca_key = KeyPair::generate().expect("CA key");
    let mut ca = CertificateParams::new(Vec::<String>::new()).expect("CA params");
    ca.distinguished_name
        .push(DnType::CommonName, "unrelated-webpki-ca");
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca_cert = ca.self_signed(&ca_key).expect("CA cert");
    let default_anchors =
        TrustAnchors::from_der(std::slice::from_ref(ca_cert.der())).expect("default anchors");
    assert!(matches!(default_anchors, TrustAnchors::WebPki(_)));
    let error = verify_with(&default_anchors, &der, "127.0.0.1").expect_err("unrelated leaf");
    assert_eq!(rejected(error), CertificateError::UnknownIssuer);
    let empty = TrustAnchors::from_der(&[]).map(|anchors| anchors.len());
    assert!(
        matches!(&empty, Err(error) if error.kind() == Kind::Config),
        "{empty:?}"
    );
}

#[test]
fn verifier_rejects_empty_roots_and_leaves() {
    let empty_verifier = Verifier::new(
        Arc::new(rustls::RootCertStore::empty()),
        Vec::new(),
        Arc::new(rustls::crypto::aws_lc_rs::default_provider()),
    );
    assert!(matches!(
        empty_verifier,
        Err(rustls::client::VerifierBuilderError::NoRootAnchors)
    ));
}

#[test]
fn trust_anchors_pinned_leaves_from_der_trusts_listed_leaf() {
    let (_, der) = issued(&leaf_params("127.0.0.1"));
    let pinned = TrustAnchors::pinned_leaves_from_der(vec![der.clone()]).expect("pinned anchors");
    verify_with(&pinned, &der, "127.0.0.1").expect("listed leaf from DER");
    let empty_pinned =
        TrustAnchors::pinned_leaves_from_der(Vec::new()).map(|anchors| anchors.len());
    assert!(
        matches!(&empty_pinned, Err(error) if error.kind() == Kind::Config),
        "{empty_pinned:?}"
    );
}

#[test]
fn a_listed_leaf_rejects_ca_only_key_usage_and_unhandled_critical_extension() {
    let mut ca_only = leaf_params("127.0.0.1");
    ca_only.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let (pem, der) = issued(&ca_only);
    assert_eq!(
        rejected(verify(&pem, &der, "127.0.0.1").expect_err("keyCertSign only")),
        CertificateError::InvalidPurpose
    );

    let mut encipherment_only = leaf_params("127.0.0.1");
    encipherment_only.key_usages = vec![KeyUsagePurpose::KeyEncipherment];
    let (pem, der) = issued(&encipherment_only);
    assert_eq!(
        rejected(
            verify(&pem, &der, "127.0.0.1").expect_err("keyEncipherment without digitalSignature")
        ),
        CertificateError::InvalidPurpose
    );

    let mut unknown_critical = leaf_params("127.0.0.1");
    let mut ext =
        CustomExtension::from_oid_content(&[1, 3, 6, 1, 4, 1, 99999, 1], vec![0x05, 0x00]);
    ext.set_criticality(true);
    unknown_critical.custom_extensions = vec![ext];
    let (pem, der) = issued(&unknown_critical);
    assert!(matches!(
        rejected(verify(&pem, &der, "127.0.0.1").expect_err("unhandled critical extension")),
        CertificateError::UnhandledCriticalExtension | CertificateError::Other(_)
    ));

    let mut policy_critical = leaf_params("127.0.0.1");
    let mut policy_ext = CustomExtension::from_oid_content(&[2, 5, 29, 32], vec![0x30, 0x00]);
    policy_ext.set_criticality(true);
    policy_critical.custom_extensions = vec![policy_ext];
    let (pem, der) = issued(&policy_critical);
    assert!(matches!(
        rejected(verify(&pem, &der, "127.0.0.1").expect_err("critical certificatePolicies")),
        CertificateError::UnhandledCriticalExtension | CertificateError::Other(_)
    ));
}

#[test]
fn pinned_non_ca_leaf_works_without_root_anchors_and_does_not_act_as_ca() {
    let mut intermediate_leaf = leaf_params("127.0.0.1");
    intermediate_leaf.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyCertSign,
    ];
    let pinned_key = KeyPair::generate().expect("pinned key");
    let ca_key = KeyPair::generate().expect("CA key");
    let mut ca = CertificateParams::new(Vec::<String>::new()).expect("CA params");
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca_issuer = Issuer::new(ca, ca_key);
    let pinned_cert = intermediate_leaf
        .signed_by(&pinned_key, &ca_issuer)
        .expect("pinned non-CA leaf");

    let anchors = TrustAnchors::pinned_leaves_from_der(vec![pinned_cert.der().clone()])
        .expect("pinned anchors");
    assert!(anchors.store().is_empty());
    verify_with(&anchors, pinned_cert.der(), "127.0.0.1").expect("listed non-CA leaf succeeds");
    assert!(client_config(&anchors, QuicSettings::STACK).is_ok());

    let forged_issuer = Issuer::new(intermediate_leaf, pinned_key);
    let child_leaf = leaf_params("127.0.0.1")
        .signed_by(&KeyPair::generate().expect("child key"), &forged_issuer)
        .expect("child leaf");
    assert_eq!(
        rejected(
            verify_with(&anchors, child_leaf.der(), "127.0.0.1")
                .expect_err("pinned non-CA leaf must not act as CA")
        ),
        CertificateError::UnknownIssuer
    );
}
