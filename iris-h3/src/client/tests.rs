use std::net::SocketAddr;

use super::select_address;

#[test]
fn dial_addresses_prefer_the_requested_family() {
    let v4: SocketAddr = "192.0.2.1:443".parse().expect("v4");
    let v6: SocketAddr = "[2001:db8::1]:443".parse().expect("v6");
    assert_eq!(select_address(&[v4, v6], true), Some(v6));
    assert_eq!(select_address(&[v6, v4], false), Some(v4));
    assert_eq!(select_address(&[v4], true), Some(v4));
    assert_eq!(select_address(&[], false), None);
}
