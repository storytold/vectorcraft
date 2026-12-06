//! Tests for the ports a cut job is sent through, on what this computer has without a cutter: a
//! file and a local socket.

use super::*;

fn one(address: &str) -> SocketAddr {
    address.parse().unwrap()
}

#[test]
fn a_network_address_takes_the_raw_port_when_it_gives_none() {
    assert_eq!(socket_addresses("127.0.0.1").unwrap(), [one("127.0.0.1:9100")]);
    assert_eq!(socket_addresses(" 127.0.0.1:4000 ").unwrap(), [one("127.0.0.1:4000")]);
    assert_eq!(socket_addresses("::1").unwrap(), [one("[::1]:9100")]);
    assert_eq!(socket_addresses("[::1]:4000").unwrap(), [one("[::1]:4000")]);
    assert!(socket_addresses("").is_err());
    assert!(socket_addresses("127.0.0.1:port").is_err());
}

#[test]
fn connecting_tries_each_address_in_turn() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let refused = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let nobody = refused.local_addr().unwrap();
    drop(refused);
    // The first address takes no connection; the second does.
    assert!(connect(&[nobody, listener.local_addr().unwrap()]).is_ok());
    assert!(connect(&[nobody]).is_err());
}

#[test]
fn a_bad_serial_speed_or_an_empty_file_is_refused_before_opening() {
    let serial = Connection::Serial { path: "unused".into(), baud: 10 };
    assert_eq!(serial.open().err().map(|e| e.kind()), Some(io::ErrorKind::InvalidInput));
    let file = Connection::File { path: PathBuf::new() };
    assert_eq!(file.open().err().map(|e| e.kind()), Some(io::ErrorKind::InvalidInput));
}

#[test]
fn a_file_port_writes_over_the_file_and_answers_nothing() {
    let dir = std::env::temp_dir().join(format!("vectorcraft-cut-file-port-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("job.plt");
    std::fs::write(&path, b"an older and longer job").unwrap();
    // Opened and closed without a write, as when a job is refused: the file stays as it was.
    let mut port = Connection::File { path: path.clone() }.open().unwrap();
    assert!(!port.answers());
    port.close().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"an older and longer job");
    let mut port = Connection::File { path: path.clone() }.open().unwrap();
    port.write_all(b"IN;").unwrap();
    port.write_all(b"PU;").unwrap();
    port.close().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"IN;PU;");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_network_port_sends_the_bytes_and_closes() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let mut port = Connection::Network { address }.open().unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    port.write_all(b"IN;PU0,0;").unwrap();
    port.close().unwrap();
    let mut got = Vec::new();
    // The read ends only once the port has closed.
    peer.read_to_end(&mut got).unwrap();
    assert_eq!(got, b"IN;PU0,0;");
}
