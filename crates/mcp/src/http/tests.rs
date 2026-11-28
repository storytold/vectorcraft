use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::*;

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

struct Fake(Arc<AtomicUsize>);
impl Backend for Fake {
    /// Count desktop dispatches and return a successful fake backend response.
    fn call(&mut self, _method: &str, _params: Value) -> Result<Value, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(json!({"ok":true}))
    }
    /// Advertise desktop support so transport tests exercise the native tool definitions.
    fn has_ui(&self) -> bool {
        true
    }
    /// Identify the fake desktop backend without contacting an editor.
    fn describe(&self) -> String {
        "test desktop".into()
    }
}

/// Start a loopback test endpoint that handles a fixed request count and records backend calls.
fn fixture(count: usize) -> (String, Arc<AtomicUsize>, std::thread::JoinHandle<()>) {
    let endpoint = Endpoint::bind(Options { address: "127.0.0.1:0".parse().unwrap(), token: TOKEN.into() }).unwrap();
    let address = endpoint.address().to_string();
    let calls = Arc::new(AtomicUsize::new(0));
    let backend = calls.clone();
    let worker = std::thread::spawn(move || {
        let mut mcp = Server::new(Box::new(Fake(backend)));
        for _ in 0..count {
            let (socket, peer) = endpoint.transport.accept().unwrap();
            endpoint.handle_socket(socket, peer, &mut mcp);
        }
    });
    (address, calls, worker)
}

/// Send one raw HTTP test request and return its status and wire response.
fn raw(address: &str, method: &str, path: &str, headers: &str, body: &str) -> (u16, String) {
    let mut socket = TcpStream::connect(address).unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(socket, "{method} {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}", body.len())
        .unwrap();
    socket.shutdown(Shutdown::Write).unwrap();
    let mut response = String::new();
    match socket.read_to_string(&mut response) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset && response.starts_with("HTTP/1.1 ") && response.contains("\r\n\r\n") => {}
        Err(e) => panic!("HTTP response was lost before completion: {e}: {response:?}"),
    }
    let status = response.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, response)
}

/// Build valid test authentication and content headers with optional extra fields.
fn headers(extra: &str) -> String {
    format!("Authorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\n{extra}")
}

/// Send a JSON-RPC test call and decode either fixed-length or chunked response framing.
fn rpc(address: &str, method: &str, params: Value, extra: &str) -> (u16, Value) {
    let body = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string();
    let (status, response) = raw(address, "POST", "/mcp", &headers(extra), &body);
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let bytes = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        // The native catalogue exceeds the HTTP library's chunk threshold. Test the real wire
        // framing instead of assuming every valid JSON response uses Content-Length.
        let mut remaining = body.as_bytes();
        let mut decoded = Vec::new();
        loop {
            let end = remaining.windows(2).position(|w| w == b"\r\n").unwrap();
            let length = usize::from_str_radix(std::str::from_utf8(&remaining[..end]).unwrap(), 16).unwrap();
            remaining = &remaining[end + 2..];
            if length == 0 {
                break;
            }
            assert!(remaining.len() >= length + 2);
            decoded.extend_from_slice(&remaining[..length]);
            remaining = &remaining[length + 2..];
        }
        decoded
    } else {
        body.as_bytes().to_vec()
    };
    (status, serde_json::from_slice(&bytes).unwrap())
}

/// Each rejected method advertises the supported method for that route.
#[test]
fn method_rejection_advertises_the_route_method() {
    let (address, _, worker) = fixture(2);
    for (method, path, allow) in [("POST", "/health", "GET"), ("GET", "/mcp", "POST")] {
        let (status, response) = raw(&address, method, path, &headers(""), "");
        assert_eq!(status, 405, "{response}");
        assert!(response.contains(&format!("\r\nAllow: {allow}\r\n")), "{response}");
    }
    worker.join().unwrap();
}

/// Verify that every local endpoint requires authentication before backend dispatch.
#[test]
fn authentication_is_required_for_every_request() {
    let (address, calls, worker) = fixture(4);
    assert_eq!(raw(&address, "GET", "/health", "", "").0, 401);
    assert_eq!(raw(&address, "POST", "/mcp", "Authorization: Bearer wrong\r\n", "{}").0, 401);
    assert_eq!(rpc(&address, "tools/list", json!({}), "").0, 200);
    assert_eq!(raw(&address, "POST", "/mcp", "", "{}").0, 401);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    worker.join().unwrap();
}

/// Verify rejection of unexpected Host/Origin values and ambiguous authentication headers.
#[test]
fn host_origin_and_duplicate_auth_are_rejected() {
    let (address, calls, worker) = fixture(4);
    assert_eq!(rpc(&address, "tools/list", json!({}), "Origin: https://untrusted.example\r\n").0, 403);
    assert_eq!(rpc(&address, "tools/list", json!({}), "Host: untrusted.example\r\n").0, 400);
    assert_eq!(rpc(&address, "tools/list", json!({}), "Authorization: Bearer wrong\r\n").0, 400);
    assert_eq!(rpc(&address, "tools/list", json!({}), &format!("Origin: http://{address}\r\n")).0, 200);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    worker.join().unwrap();
}

/// Verify that tool discovery uses the native catalog without opening or contacting the editor.
#[test]
fn discovery_reuses_native_definitions_without_contacting_the_desktop() {
    let (address, calls, worker) = fixture(5);
    let (status, initialized) = rpc(&address, "initialize", json!({"protocolVersion":"2025-06-18"}), "");
    assert_eq!(status, 200);
    assert_eq!(initialized["result"]["serverInfo"]["name"], "vectorcraft");
    assert!(initialized["result"]["capabilities"].get("logging").is_none());
    let (_, tools) = rpc(&address, "tools/list", json!({}), "");
    assert_eq!(tools["result"]["tools"], json!(crate::tool_definitions()));
    for method in ["resources/list", "resources/templates/list", "prompts/list"] {
        let (status, response) = rpc(&address, method, json!({}), "");
        assert_eq!(status, 200);
        assert!(response.get("error").is_none(), "{response}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    worker.join().unwrap();
}

/// Verify malformed HTTP or JSON-RPC requests cannot reach the desktop backend.
#[test]
fn invalid_http_and_json_do_not_dispatch() {
    let (address, calls, worker) = fixture(8);
    assert_eq!(raw(&address, "GET", "/mcp", &headers(""), "").0, 405);
    assert_eq!(raw(&address, "DELETE", "/mcp", &headers(""), "").0, 405);
    assert_eq!(raw(&address, "POST", "/wrong", &headers(""), "{}").0, 404);
    assert_eq!(raw(&address, "POST", "/mcp", &headers(""), "{").0, 400);
    assert_eq!(raw(&address, "POST", "/mcp", &headers(""), "[]").0, 400);
    let no_accept = format!("Authorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\n");
    assert_eq!(raw(&address, "POST", "/mcp", &no_accept, "{}").0, 406);
    let wrong_type = format!("Authorization: Bearer {TOKEN}\r\nContent-Type: text/plain\r\n");
    assert_eq!(raw(&address, "POST", "/mcp", &wrong_type, "{}").0, 415);
    assert_eq!(rpc(&address, "tools/list", json!({}), "MCP-Protocol-Version: 2099-01-01\r\n").0, 400);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    worker.join().unwrap();
}

/// Verify notifications receive empty accepted replies without dispatching artwork changes.
#[test]
fn notifications_have_empty_accepted_responses_and_never_edit() {
    let (address, calls, worker) = fixture(2);
    for method in ["notifications/initialized", "tools/call"] {
        let body = json!({"jsonrpc":"2.0","method":method,"params":{}}).to_string();
        let (status, response) = raw(&address, "POST", "/mcp", &headers(""), &body);
        assert_eq!(status, 202);
        assert!(response.split_once("\r\n\r\n").unwrap().1.is_empty());
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    worker.join().unwrap();
}

/// Verify that one HTTP client's selected protocol revision cannot affect another client.
#[test]
fn per_request_protocol_revisions_do_not_leak_between_clients() {
    let (address, _, worker) = fixture(3);
    let (_, init) = rpc(&address, "initialize", json!({"protocolVersion":"2026-07-28"}), "");
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    let (_, old) = rpc(&address, "tools/list", json!({}), "MCP-Protocol-Version: 2025-06-18\r\n");
    let (status, _) = rpc(&address, "tools/list", json!({}), "MCP-Protocol-Version: 2026-07-28\r\n");
    assert_eq!(old["result"]["tools"], json!(crate::tool_definitions()));
    assert_eq!(status, 400, "Do not claim a modern transport without discovery/metadata support");
    worker.join().unwrap();
}

/// Distinguish per-connection errors, resource exhaustion and fatal listener errors.
#[test]
fn accept_retry_is_limited_to_known_recoverable_errors() {
    for kind in [io::ErrorKind::Interrupted, io::ErrorKind::ConnectionAborted] {
        assert_eq!(accept_retry(&io::Error::from(kind)), Some(Duration::ZERO));
    }
    assert_eq!(accept_retry(&io::Error::from(io::ErrorKind::Other)), None);
    assert_eq!(accept_retry(&io::Error::from(io::ErrorKind::PermissionDenied)), None);

    #[cfg(unix)]
    for code in [libc::EMFILE, libc::ENFILE] {
        assert_eq!(accept_retry(&io::Error::from_raw_os_error(code)), Some(ACCEPT_BACKOFF));
    }
    #[cfg(target_os = "linux")]
    assert_eq!(accept_retry(&io::Error::from_raw_os_error(libc::EPROTO)), Some(Duration::ZERO));
    #[cfg(windows)]
    {
        use windows_sys::Win32::Networking::WinSock::{WSAECONNRESET, WSAEMFILE, WSAENETDOWN};
        assert_eq!(accept_retry(&io::Error::from_raw_os_error(WSAECONNRESET)), Some(Duration::ZERO));
        assert_eq!(accept_retry(&io::Error::from_raw_os_error(WSAEMFILE)), Some(ACCEPT_BACKOFF));
        assert_eq!(accept_retry(&io::Error::from_raw_os_error(WSAENETDOWN)), None);
    }
}

/// Verify loopback-only binding and strict token-file validation before startup.
#[test]
fn public_bind_and_invalid_tokens_are_refused() {
    let missing = Path::new("does-not-exist-http-token");
    let err = Options::from_file("0.0.0.0:7979", missing).err().unwrap();
    assert!(err.contains("loopback"));
    assert!(Options::from_file("127.0.0.1:0", missing).is_err());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("token");
    std::fs::write(&path, format!("{TOKEN}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Options::from_file("127.0.0.1:0", &path).err().unwrap().contains("group or other"));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(Options::from_file("127.0.0.1:0", &path).is_ok());
    for (text, message) in [("too-short", "64 random hexadecimal"), (&"x".repeat(64), "64 random hexadecimal"), (&"0".repeat(300), "too large")] {
        std::fs::write(&path, text).unwrap();
        assert!(Options::from_file("127.0.0.1:0", &path).err().unwrap().contains(message));
    }
}

/// A FIFO without a writer must be rejected without blocking startup.
#[cfg(unix)]
#[test]
fn fifo_token_path_is_rejected_without_waiting_for_a_writer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("token");
    assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let result = Options::from_file("127.0.0.1:0", &path);
        tx.send(result.err()).unwrap();
    });
    let error = rx.recv_timeout(Duration::from_secs(3)).expect("FIFO open waited for a writer").unwrap();
    assert!(error.contains("regular file"), "{error}");
    reader.join().unwrap();
}

/// Verify discovery succeeds with a deferred backend while the editor is closed.
#[test]
fn deferred_remote_discovery_works_while_desktop_is_closed() {
    let endpoint = Endpoint::bind(Options { address: "127.0.0.1:0".parse().unwrap(), token: TOKEN.into() }).unwrap();
    let address = endpoint.address().to_string();
    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let unused = socket.local_addr().unwrap();
    drop(socket);
    let worker = std::thread::spawn(move || {
        let temp = tempfile::tempdir().unwrap();
        let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[temp.path()], &[temp.path()]).unwrap().unwrap();
        let mut server = Server::new(Box::new(crate::Remote::deferred(unused, TOKEN, &roots).unwrap()));
        for _ in 0..2 {
            let (socket, peer) = endpoint.transport.accept().unwrap();
            endpoint.handle_socket(socket, peer, &mut server);
        }
    });
    assert_eq!(rpc(&address, "tools/list", json!({}), "").0, 200);
    let (_, response) = rpc(&address, "tools/call", json!({"name":"ui_inspect","arguments":{}}), "");
    assert_eq!(response["result"]["isError"], true, "{response}");
    worker.join().unwrap();
}

/// Verify a lost HTTP reply cannot cause a native operation to run twice.
#[test]
fn native_tool_calls_are_dispatched_once_and_http_disconnect_does_not_replay() {
    let (address, calls, worker) = fixture(2);
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":"command_run","arguments":{"id":"file.new","params":{}}}})
    .to_string();
    let mut socket = TcpStream::connect(&address).unwrap();
    write!(socket, "POST /mcp HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nContent-Length: {}\r\n{}\r\n{body}", body.len(), headers(""))
        .unwrap();
    socket.flush().unwrap();
    for _ in 0..100 {
        if calls.load(Ordering::SeqCst) == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    drop(socket);
    let (_, response) = rpc(&address, "tools/list", json!({}), "");
    assert!(response["result"]["tools"].is_array());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    worker.join().unwrap();
}

/// Verify declared oversized bodies are rejected before backend dispatch.
#[test]
fn oversized_requests_are_rejected_before_reading_or_dispatch() {
    let (address, calls, worker) = fixture(1);
    let mut socket = TcpStream::connect(&address).unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(socket, "POST /mcp HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nContent-Length: {}\r\n{}\r\n", MAX_BODY + 1, headers("")).unwrap();
    socket.shutdown(Shutdown::Write).unwrap();
    let mut response = String::new();
    socket.read_to_string(&mut response).unwrap();
    assert_eq!(response.split_whitespace().nth(1), Some("413"));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    worker.join().unwrap();
}

/// Reject unauthenticated requests before attempting to drain unread bodies.
#[test]
fn unauthorized_incomplete_body_does_not_block_next_request() {
    let (address, calls, worker) = fixture(2);
    let mut stalled = TcpStream::connect(&address).unwrap();
    stalled.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    write!(stalled, "POST /mcp HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nAuthorization: Bearer wrong\r\nContent-Length: 900000\r\n\r\nx")
        .unwrap();
    stalled.flush().unwrap();
    let began = std::time::Instant::now();
    let mut wire = String::new();
    let _ = stalled.read_to_string(&mut wire);
    assert!(began.elapsed() < Duration::from_secs(3), "rejected bodies must not be drained");
    let (status, response) = rpc(&address, "tools/list", json!({}), "");
    assert_eq!(status, 200, "{response}");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    worker.join().unwrap();
}

/// A partial authorized upload must expire rather than pin the serial MCP server.
#[test]
fn incomplete_authenticated_body_has_deadline_and_releases_server() {
    let (address, calls, worker) = fixture(2);
    let mut stalled = TcpStream::connect(&address).unwrap();
    stalled.set_read_timeout(Some(REQUEST_DEADLINE + Duration::from_secs(4))).unwrap();
    write!(stalled, "POST /mcp HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nContent-Length: 5000\r\n{}\r\nx", headers("")).unwrap();
    stalled.flush().unwrap();
    let began = std::time::Instant::now();
    let mut response = String::new();
    let _ = stalled.read_to_string(&mut response);
    assert!(began.elapsed() < REQUEST_DEADLINE + Duration::from_secs(3));
    assert!(response.contains(" 408 ") || response.is_empty(), "unexpected timeout response: {response}");
    let (status, _) = rpc(&address, "tools/list", json!({}), "");
    assert_eq!(status, 200);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    worker.join().unwrap();
}

/// Ambiguous lengths or transfer encoding never reach the MCP server.
#[test]
fn duplicate_length_and_transfer_encoding_are_rejected() {
    let (address, calls, worker) = fixture(2);
    assert_eq!(raw(&address, "POST", "/mcp", &headers("Content-Length: 2\r\n"), "{}").0, 400);
    assert_eq!(raw(&address, "POST", "/mcp", &headers("Transfer-Encoding: chunked\r\n"), "{}").0, 400);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    worker.join().unwrap();
}

/// Incomplete request headers cannot hold the server open forever.
#[test]
fn incomplete_headers_are_bounded_by_deadline() {
    let (address, calls, worker) = fixture(2);
    let mut stalled = TcpStream::connect(&address).unwrap();
    stalled.set_read_timeout(Some(REQUEST_DEADLINE + Duration::from_secs(4))).unwrap();
    stalled.write_all(b"POST /mcp HTTP/1.1\r\nHost: ").unwrap();
    let began = std::time::Instant::now();
    let mut response = Vec::new();
    let _ = stalled.read_to_end(&mut response);
    assert!(began.elapsed() < REQUEST_DEADLINE + Duration::from_secs(3));
    let (status, _) = rpc(&address, "tools/list", json!({}), "");
    assert_eq!(status, 200);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    worker.join().unwrap();
}
