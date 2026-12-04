use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::thread;

use super::run_main;

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

#[test]
fn run_main_checks_live_targets_and_reports_usage() {
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    assert_eq!(
        run_main(&strings(&["healthcheck"]), &mut stdout, &mut stderr),
        2
    );
    assert!(String::from_utf8_lossy(&stderr).starts_with("usage: healthcheck "));
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("listen");
    let url = format!("http://{}/health", listener.local_addr().expect("address"));
    let server = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).expect("read");
                assert!(read > 0, "request ended early");
                request.extend_from_slice(&buffer[..read]);
            }
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .expect("write");
        }
    });
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = run_main(
        &strings(&["healthcheck", &url, &url]),
        &mut stdout,
        &mut stderr,
    );
    assert_eq!(
        (code, stdout.as_slice(), String::from_utf8_lossy(&stderr)),
        (0, &b""[..], "".into())
    );
    server.join().expect("server");
}
