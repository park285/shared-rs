use std::sync::{Arc, PoisonError};

use rustls::sign::CertifiedKey;

use super::Certificates;
use crate::testing::{files, pair};

fn current(certificates: &Certificates) -> Arc<CertifiedKey> {
    Arc::clone(
        &certificates
            .current
            .read()
            .unwrap_or_else(PoisonError::into_inner),
    )
}

#[test]
fn reload_keeps_the_previous_pair_until_a_valid_pair_appears() {
    let directory = tempfile::tempdir().expect("tempdir");
    let paths = files(directory.path());
    let first = pair();
    let second = pair();
    paths.write(&first.certificate, &first.key);
    let certificates = Certificates::load(&paths.cert, &paths.key).expect("load");
    let original = current(&certificates);

    paths.write(&second.certificate, &first.key);
    certificates.reload();
    assert!(Arc::ptr_eq(&current(&certificates), &original));

    let half = &second.certificate[..second.certificate.len() / 2];
    paths.write(half, &second.key);
    certificates.reload();
    assert!(Arc::ptr_eq(&current(&certificates), &original));

    paths.write(&second.certificate, &second.key);
    certificates.reload();
    let replaced = current(&certificates);
    assert!(!Arc::ptr_eq(&replaced, &original));
    assert_ne!(replaced.cert, original.cert);
}

#[test]
fn load_rejects_a_mismatched_or_missing_pair() {
    let directory = tempfile::tempdir().expect("tempdir");
    let paths = files(directory.path());
    let first = pair();
    let second = pair();
    paths.write(&first.certificate, &second.key);
    let mismatched = Certificates::load(&paths.cert, &paths.key).expect_err("mismatch");
    assert!(
        mismatched.to_string() == "parse h3 certificate pair"
            && std::error::Error::source(&mismatched).is_some(),
        "{mismatched}"
    );
    let missing =
        Certificates::load(&directory.path().join("absent"), &paths.key).expect_err("missing");
    assert!(
        missing.to_string() == "read h3 certificate file"
            && std::error::Error::source(&missing).is_some(),
        "{missing}"
    );
}
