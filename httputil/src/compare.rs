use aws_lc_rs::digest::{SHA256, digest};
use subtle::ConstantTimeEq;

#[cfg(test)]
mod tests;

pub fn constant_time_eq(
    left: &(impl AsRef<[u8]> + ?Sized),
    right: &(impl AsRef<[u8]> + ?Sized),
) -> bool {
    let left_digest = digest(&SHA256, left.as_ref());
    let right_digest = digest(&SHA256, right.as_ref());
    left_digest.as_ref().ct_eq(right_digest.as_ref()).into()
}
