//! Tests for the network port against a printer that the test plays on this computer.

use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
use std::thread;

use super::*;
use crate::send::{Control, Sent, send};
use crate::{Gray, Layout, Options, Turn};

/// A printer on this computer: what it does with the one connection it takes, on its own thread.
fn printer<T: Send + 'static>(act: impl FnOnce(TcpStream) -> T + Send + 'static) -> (String, thread::JoinHandle<T>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap().to_string();
    (address, thread::spawn(move || act(listener.accept().unwrap().0)))
}

/// A connection to `address`.
fn connected(address: &str) -> NetworkPort {
    let address = address.to_string();
    open_network(CONNECT_TIMEOUT, &|| false, move || socket_addresses(&address)).unwrap()
}

/// Ends the job of `port` and waits until the printer has answered: whether it took the whole job.
fn finished(port: &mut NetworkPort) -> bool {
    loop {
        if let Some(confirmed) = port.finish().unwrap() {
            return confirmed;
        }
    }
}

#[test]
fn a_network_printer_gets_the_job_also_when_it_talks_first() {
    let art = Gray::new(400, 240, vec![0; 400 * 240]).unwrap();
    let label = crate::picture(&art, &Layout { width: 400, length: 240, scale: 1.0 }, Turn::None, 128);
    let job = crate::job(&label, &Options::default()).unwrap();
    for status in [0usize, 5000] {
        let (address, printer) = printer(move |mut stream| {
            stream.write_all(&vec![0x55; status]).unwrap();
            let mut got = Vec::new();
            stream.read_to_end(&mut got).unwrap();
            got
        });
        let control = Control::default();
        let sent = send(|| Connection::Network { address }.open(&control), &job, &control);
        assert_eq!(sent.unwrap(), Sent { bytes: job.bytes().len(), confirmed: true });
        assert_eq!(printer.join().unwrap(), job.bytes(), "with {status} bytes of status");
    }
}

/// The bytes sent to the slow printer, from `start` on. Their period is no divisor of a piece.
fn pattern(start: usize, len: usize) -> Vec<u8> {
    (start..start + len).map(|i| (i % 251) as u8).collect()
}

#[test]
fn a_write_that_waits_for_a_slow_printer_loses_and_repeats_no_byte() {
    let (start_reading, reads) = mpsc::channel::<()>();
    let (address, printer) = printer(move |mut stream| {
        // Takes nothing until the sender has seen a write that the printer took nothing of.
        reads.recv().unwrap();
        let (mut total, mut piece) = (0, vec![0; 4096]);
        loop {
            let n = stream.read(&mut piece).unwrap();
            if n == 0 {
                return total;
            }
            assert_eq!(piece[..n], pattern(total, n), "after {total} bytes");
            total += n;
        }
    });
    let mut port = NetworkPort { write_wait: Duration::ZERO, ..connected(&address) };
    let mut sent = 0;
    loop {
        match port.write(&pattern(sent, 65_536)).unwrap() {
            0 => break,
            n => sent += n,
        }
    }
    start_reading.send(()).unwrap();
    port.write_wait = CONNECT_TIMEOUT;
    let mut rest = 200_000;
    while rest > 0 {
        let n = port.write(&pattern(sent, rest.min(1000))).unwrap();
        (sent, rest) = (sent + n, rest - n);
    }
    assert!(finished(&mut port), "the printer closed its side");
    assert_eq!(printer.join().unwrap(), sent);
}

#[test]
fn a_printer_that_reads_only_once_its_answers_are_taken_gets_the_whole_job() {
    // Each side writes more than the system holds for the two of them.
    const MANY: usize = 32 * 1024 * 1024;
    let (address, printer) = printer(|mut stream| {
        let status = vec![0x55; 65_536];
        for _ in 0..MANY / status.len() {
            stream.write_all(&status).unwrap();
        }
        io::copy(&mut stream, &mut io::sink()).unwrap()
    });
    let mut port = connected(&address);
    let piece = pattern(0, 65_536);
    let (mut sent, mut idle) = (0, 0);
    while sent < MANY {
        let n = port.write(&piece).unwrap();
        idle = if n == 0 { idle + 1 } else { 0 };
        assert!(idle < crate::send::IDLE_WRITES, "the printer took nothing after {sent} bytes");
        sent += n;
    }
    // How much of the answers is left for the end differs, and with it whether the job is confirmed.
    finished(&mut port);
    assert_eq!(printer.join().unwrap(), sent as u64);
}

#[test]
fn the_connection_stays_until_a_printer_that_reads_late_has_the_whole_job() {
    let (start_reading, reads) = mpsc::channel::<()>();
    let (address, printer) = printer(move |mut stream| {
        // A status byte that the sender leaves unread would reset the connection if it closed now.
        stream.write_all(&[0x55]).unwrap();
        reads.recv().unwrap();
        let mut got = Vec::new();
        stream.read_to_end(&mut got).unwrap();
        got
    });
    let mut port = connected(&address);
    let job = pattern(0, 60_000);
    let mut sent = 0;
    while sent < job.len() {
        sent += port.write(&job[sent..]).unwrap();
    }
    for _ in 0..3 {
        assert_eq!(port.finish().unwrap(), None, "the printer has read nothing");
    }
    start_reading.send(()).unwrap();
    assert!(finished(&mut port));
    assert_eq!(printer.join().unwrap(), job);
}

#[test]
fn a_printer_that_closed_its_side_before_the_end_has_not_confirmed_the_job() {
    let (finish, wait) = mpsc::channel::<()>();
    let (address, printer) = printer(move |mut stream| {
        stream.shutdown(Shutdown::Write).unwrap();
        wait.recv().unwrap();
        let mut got = Vec::new();
        stream.read_to_end(&mut got).unwrap();
        got
    });
    let mut port = connected(&address);
    assert_eq!(port.write(b"job").unwrap(), 3);
    // Waits for the end of the printer's side, and leaves it unread.
    let stream = port.stream.as_ref().unwrap();
    stream.set_nonblocking(false).unwrap();
    assert_eq!(stream.peek(&mut [0]).unwrap(), 0);
    stream.set_nonblocking(true).unwrap();
    assert_eq!(port.finish().unwrap(), Some(false));
    drop(port);
    finish.send(()).unwrap();
    assert_eq!(printer.join().unwrap(), b"job", "the job still arrives");
}

#[test]
fn a_closed_side_is_seen_behind_the_bytes_that_came_before_it() {
    /// Gives a byte, and then the end or nothing more for now.
    struct Input(Vec<io::Result<usize>>);
    impl io::Read for Input {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            self.0.remove(0)
        }
    }
    for closed in [true, false] {
        let end = if closed { Ok(0) } else { Err(io::ErrorKind::WouldBlock.into()) };
        let mut dropped = 0;
        let mut input = Input(vec![Ok(1), Err(io::ErrorKind::Interrupted.into()), end]);
        assert_eq!(drain(&mut input, &mut dropped).unwrap(), closed);
        assert_eq!(dropped, 1);
    }
}

#[test]
fn a_printer_that_never_stops_talking_leaves_the_job_unconfirmed() {
    // Only the limit on the bytes dropped can end the wait.
    let (address, talker) = printer(|mut stream| while stream.write_all(&[0x55; 1024]).is_ok() {});
    let mut port = connected(&address);
    assert!(!finished(&mut port));
    assert_eq!(port.write(b"job").unwrap_err().kind(), io::ErrorKind::NotConnected);
    drop(port);
    talker.join().unwrap();
}

#[test]
fn a_printer_that_cannot_be_reached_says_what_to_check() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap().to_string();
    drop(listener);
    let control = Control::default();
    let error = Connection::Network { address }.open(&control).err().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);
    assert!(error.to_string().ends_with(UNREACHABLE), "{error}");
    let empty = Connection::Network { address: " ".into() }.open(&control).err().unwrap();
    assert_eq!(empty.to_string(), "no network address was given");
    for baud in [0, 1199, 921_601] {
        let error = Connection::Serial { path: "no-such-port".into(), baud, flow: Flow::None }.open(&control).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{baud}");
    }
    for flatpak in [false, true] {
        let error = serial_error(io::ErrorKind::NotFound.into(), flatpak);
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(error.to_string().contains("not available in the Flatpak"), flatpak, "{error}");
    }
}

#[test]
fn a_lookup_that_hangs_ends_at_the_limit_or_with_a_cancel() {
    for (limit, canceled) in [(Duration::from_millis(1), false), (Duration::from_secs(60), true)] {
        let (_held, never) = mpsc::channel::<()>();
        let error = open_network(limit, &|| canceled, move || {
            let _ = never.recv();
            Ok(Vec::new())
        });
        let error = error.err().unwrap();
        assert_eq!(error.kind() == io::ErrorKind::TimedOut, !canceled, "{error}");
    }
}

#[test]
fn a_cancel_after_the_lookup_ends_the_connecting() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let control = std::sync::Arc::new(Control::default());
    let looked_up = std::sync::Arc::clone(&control);
    let error = open_network(CONNECT_TIMEOUT, &|| control.canceled(), move || {
        looked_up.cancel();
        Ok(vec![address, address])
    });
    assert_eq!(error.err().unwrap().to_string(), "connecting was canceled");
}

#[test]
fn an_address_may_name_a_port_and_be_ipv6() {
    let (v4, v6) = (Ipv4Addr::LOCALHOST, Ipv6Addr::LOCALHOST);
    let rows: [(&str, SocketAddr); _] = [
        ("127.0.0.1", (v4, NETWORK_PORT).into()),
        (" 127.0.0.1 ", (v4, NETWORK_PORT).into()),
        ("127.0.0.1:6101", (v4, 6101).into()),
        ("::1", (v6, NETWORK_PORT).into()),
        ("[::1]", (v6, NETWORK_PORT).into()),
        ("[::1]:6101", (v6, 6101).into()),
    ];
    for (address, expected) in rows {
        assert_eq!(socket_addresses(address).unwrap(), [expected], "{address}");
    }
    for address in ["", "  ", "127.0.0.1:99999", "127.0.0.1:port"] {
        assert_eq!(socket_addresses(address).unwrap_err().kind(), io::ErrorKind::InvalidInput, "{address:?}");
    }
}
