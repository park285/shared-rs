use aws_lc_rs::digest::{SHA256, digest};
use subtle::ConstantTimeEq;

#[cfg(test)]
mod tests;

pub fn constant_time_eq(left: &str, right: &str) -> bool {
    let left_digest = digest(&SHA256, left.as_bytes());
    let right_digest = digest(&SHA256, right.as_bytes());
    left_digest.as_ref().ct_eq(right_digest.as_ref()).into()
}
