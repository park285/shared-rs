#![recursion_limit = "40"]

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use http_body_util::Full;
    use iris_h3::{Client, ClientOptions, QuicSettings, TrustAnchors, client_config};

    const LARGEST_FUTURE: usize = 2 << 10;

    fn require_send<F: Future + Send>(future: F) -> F {
        future
    }

    #[test]
    fn request_futures_stay_small_and_send_within_a_bounded_type_depth() {
        let anchors = TrustAnchors::webpki(rustls::RootCertStore::empty().into());
        let config = client_config(&anchors, QuicSettings::STACK).expect("client config");
        let client = Client::new(config, ClientOptions::new("localhost", 443));
        let request = http::Request::new(Full::new(Bytes::from_static(b"body")));
        let request = require_send(client.send(request));
        assert!(
            size_of_val(&request) <= LARGEST_FUTURE,
            "{}",
            size_of_val(&request)
        );
    }
}
