use std::sync::OnceLock;

use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::hmac::{HMAC_SHA256, Key, sign};
use aws_lc_rs::rand::{SecureRandom, SystemRandom};

#[cfg(test)]
mod tests;

static BLINDING_KEY: OnceLock<Key> = OnceLock::new();

fn blinding_key() -> &'static Key {
    BLINDING_KEY.get_or_init(|| {
        let mut key = [0u8; 32];
        SystemRandom::new()
            .fill(&mut key)
            .expect("system random failed to generate HMAC key");
        Key::new(HMAC_SHA256, &key)
    })
}

pub fn constant_time_eq(
    left: &(impl AsRef<[u8]> + ?Sized),
    right: &(impl AsRef<[u8]> + ?Sized),
) -> bool {
    let key = blinding_key();
    let left_tag = sign(key, left.as_ref());
    let right_tag = sign(key, right.as_ref());
    verify_slices_are_equal(left_tag.as_ref(), right_tag.as_ref()).is_ok()
}
