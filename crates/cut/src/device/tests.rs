//! Tests for the ports a cut job is sent through, on what this computer has without a cutter: a
//! file, a local socket and, on Linux, a pseudo-terminal.

use super::*;

fn one(address: &str) -> SocketAddr {
    address.parse().unwrap()
}

#[test]
fn a_usb_device_with_the_ids_of_a_machine_in_the_table_is_taken_as_a_cutter() {
    let alpha = crate::machine("silhouette-cameo-5-alpha").and_then(|m| m.usb);
    assert_eq!(alpha, Some((0x3844, 0x0001)));
    assert!(is_usb_cutter(0x3844, 0x0001));
    assert!(is_usb_cutter(0x3844, 0x0002));
    // Any device of Graphtec's vendor id is taken, listed or not.
    assert!(is_usb_cutter(USB_VENDOR, 0x1137));
    assert!(is_usb_cutter(USB_VENDOR, 0xffff));
    assert!(!is_usb_cutter(0x1234, 0x0001));
}

#[test]
fn a_usb_device_of_a_machine_vendor_with_an_unlisted_product_is_not_a_cutter() {
    // A Roland DG or CAMEO 5 Alpha vendor id alone does not make a device a cutter: the
    // maker's printers and scanners carry it too.
    assert!(!is_usb_cutter(crate::ROLAND_USB_VENDOR, 0x0001));
    assert!(!is_usb_cutter(0x3844, 0x0003));
    // Every Roland machine in the table is still taken.
    let roland: Vec<_> = crate::MACHINES.iter().filter_map(|m| m.usb).filter(|&(vendor, _)| vendor == crate::ROLAND_USB_VENDOR).collect();
    assert!(!roland.is_empty());
    for (vendor, product) in roland {
        assert!(is_usb_cutter(vendor, product), "{vendor:04x}:{product:04x}");
    }
}

#[test]
fn a_usb_device_with_gccs_ids_is_taken_as_a_cutter() {
    // Both ends of both of GCC's product ranges, which the machine table gives no USB ids for.
    for range in crate::gcc::USB_PRODUCTS {
        for product in [*range.start(), *range.end()] {
            assert!(is_usb_cutter(crate::gcc::USB_VENDOR, product), "{product:04x}");
        }
    }
    // GCC's vendor id alone does not make a device a cutter.
    assert!(!is_usb_cutter(crate::gcc::USB_VENDOR, 0x8001));
    assert!(!is_usb_cutter(crate::gcc::USB_VENDOR, 0x8060));
    assert!(!is_usb_cutter(crate::gcc::USB_VENDOR, 0x0001));
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
fn endpoint(address: u8, bulk: bool, out: bool) -> UsbEndpoint {
    UsbEndpoint { address, bulk, out }
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
#[test]
fn a_usb_cutter_is_sent_to_through_its_first_bulk_endpoints() {
    // An interrupt endpoint comes first, and a second bulk pair after the first.
    let endpoints = [
        endpoint(0x83, false, false),
        endpoint(0x01, true, true),
        endpoint(0x82, true, false),
        endpoint(0x03, true, true),
        endpoint(0x84, true, false),
    ];
    assert_eq!(bulk_pair(endpoints).unwrap(), (0x01, 0x82));
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
#[test]
fn a_usb_device_without_a_bulk_endpoint_each_way_is_refused() {
    let no_in = [endpoint(0x01, true, true), endpoint(0x81, false, false)];
    assert_eq!(bulk_pair(no_in).unwrap_err().kind(), io::ErrorKind::Unsupported);
    let no_out = [endpoint(0x81, true, false), endpoint(0x02, false, true)];
    assert_eq!(bulk_pair(no_out).unwrap_err().kind(), io::ErrorKind::Unsupported);
    assert!(bulk_pair([]).is_err());
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
#[test]
fn a_usb_location_is_the_bus_and_the_address() {
    assert_eq!(usb_location(3, 12), "3-12");
}

#[test]
fn a_network_address_takes_the_raw_port_when_it_gives_none() {
    assert_eq!(socket_addresses("127.0.0.1").unwrap(), [one("127.0.0.1:9100")]);
    assert_eq!(socket_addresses(" 127.0.0.1:4000 ").unwrap(), [one("127.0.0.1:4000")]);
    assert_eq!(socket_addresses("::1").unwrap(), [one("[::1]:9100")]);
    assert_eq!(socket_addresses("[::1]:4000").unwrap(), [one("[::1]:4000")]);
    assert_eq!(socket_addresses("[::1]").unwrap(), [one("[::1]:9100")]);
    assert!(socket_addresses("").is_err());
    assert!(socket_addresses("127.0.0.1:port").is_err());
}

#[test]
fn a_roland_usb_cutter_is_found_and_named_from_the_machine_table() {
    assert!(is_usb_cutter(0x0b75, 0x017d));
    assert!(is_usb_cutter(0x0b4d, 0x017d));
    assert!(!is_usb_cutter(0x05ac, 0x017d));
    // A device that reports no product name takes the name of the machine with its ids.
    assert_eq!(usb_name(0x0b75, 0x017d, None), "Roland GX-24");
    assert_eq!(usb_name(0x0b75, 0x0163, Some("  ")), "Roland GX-640");
    assert_eq!(usb_name(0x0b75, 0x017d, Some("CAMM-1 GX-24")), "CAMM-1 GX-24");
    assert_eq!(usb_name(0x0b75, 0x0001, None), "0b75:0001");
}

/// A Silhouette CAMEO 4 and a Roland GX-24, both connected, the Silhouette found first.
fn silhouette_and_roland() -> [(u16, u16, String); 2] {
    [(0x0b4d, 0x1137, "1-4".to_string()), (0x0b75, 0x017d, "1-7".to_string())]
}

#[test]
fn a_usb_send_with_no_cutter_chosen_goes_to_the_cutter_of_the_machine() {
    assert_eq!(crate::machine("silhouette-cameo-4").and_then(|m| m.usb), Some((0x0b4d, 0x1137)));
    assert_eq!(crate::machine("roland-gx-24").and_then(|m| m.usb), Some((0x0b75, 0x017d)));
    // The Roland is found second, yet a Roland job goes to it, and a Silhouette job to the Silhouette.
    assert_eq!(default_usb_cutter(Some("roland-gx-24"), silhouette_and_roland()).unwrap(), "1-7");
    assert_eq!(default_usb_cutter(Some("silhouette-cameo-4"), silhouette_and_roland()).unwrap(), "1-4");
    // A job for a machine with USB ids goes to the cutter with those ids only.
    let e = default_usb_cutter(Some("roland-gx-640"), silhouette_and_roland()).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::NotFound);
    assert_eq!(
        e.to_string(),
        "no cutter connected by USB matches the Roland GX-640: choose the cutter to send to (reopen Cut to list a cutter connected since it opened)"
    );
}

#[test]
fn a_usb_send_with_no_cutter_chosen_asks_for_it_when_the_machine_has_no_usb_ids() {
    // An unlisted Graphtec device does not show which model it is, so a CE job is not sent to it.
    let unlisted = [(0x0b4d, 0x2001, "1-4".to_string())];
    assert!(crate::MACHINES.iter().all(|m| m.usb != Some((0x0b4d, 0x2001))), "the Graphtec ids must be unlisted");
    for id in ["graphtec-ce6000-60", "gcc-expert-ii-24", "generic-hpgl"] {
        let e = default_usb_cutter(Some(id), unlisted.clone()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{id}");
        assert!(e.to_string().starts_with("the machine list gives no USB ids for the "), "{id}: {e}");
    }
}

#[test]
fn a_usb_send_with_no_cutter_chosen_asks_for_it_when_several_match() {
    let e = default_usb_cutter(None, silhouette_and_roland()).unwrap_err();
    assert!(e.to_string().starts_with("2 cutters connected by USB match the job: choose the cutter to send to"), "{e}");
    let two = [(0x0b75, 0x017d, "1-2".to_string()), (0x0b75, 0x017d, "1-3".to_string())];
    let e = default_usb_cutter(Some("roland-gx-24"), two.clone()).unwrap_err();
    assert!(e.to_string().starts_with("2 cutters connected by USB match the Roland GX-24: choose the cutter to send to"), "{e}");
    assert_eq!(default_usb_cutter(None, two[..1].to_vec()).unwrap(), "1-2");
    let no_cutters: [(u16, u16, String); 0] = [];
    assert_eq!(default_usb_cutter(Some("roland-gx-24"), no_cutters).unwrap_err().to_string(), "no cutter is connected by USB");
    assert_eq!(default_usb_cutter(Some("no-such-machine"), two).unwrap_err().kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn a_serial_port_has_time_to_send_a_whole_piece_at_its_speed() {
    // 1,000 bytes at 300 bits per second, 8N1, take 33.3 s on the line.
    let slow = drain_limit(crate::send::CHUNK_BYTES, 300);
    assert!(slow >= WRITE_TIMEOUT + Duration::from_millis(33_334), "{slow:?}");
    assert_eq!(drain_limit(0, 300), WRITE_TIMEOUT);
    assert!(drain_limit(crate::send::CHUNK_BYTES, 115_200) < WRITE_TIMEOUT + Duration::from_millis(200));
}

#[test]
fn connecting_tries_each_address_in_turn() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let refused = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let nobody = refused.local_addr().unwrap();
    drop(refused);
    // The first address takes no connection; the second does.
    let live = listener.local_addr().unwrap();
    assert!(open_network(CONNECT_TIMEOUT, move || Ok(vec![nobody, live])).is_ok());
    assert!(open_network(CONNECT_TIMEOUT, move || Ok(vec![nobody])).is_err());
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
fn a_file_or_device_that_does_not_take_the_job_fails_instead_of_holding_the_send() {
    // The write is held until `release` is dropped, after the wait for it has ended.
    let (release, held) = std::sync::mpsc::channel::<()>();
    let stuck = bounded(Duration::from_millis(1), move || {
        let _ = held.recv();
        Ok(())
    });
    assert_eq!(stuck.err().map(|e| e.kind()), Some(io::ErrorKind::TimedOut));
    drop(release);
    assert_eq!(bounded(WRITE_TIMEOUT, || Ok(7)).unwrap(), 7);
}

#[test]
fn a_serial_port_stays_taken_while_a_send_or_its_drain_holds_it() {
    let path = std::env::temp_dir().join(format!("vectorcraft-cut-serial-taken-{}", std::process::id()));
    let serial = || Connection::Serial { path: path.to_string_lossy().into_owned(), baud: 9600 }.open().map(drop).map_err(|e| e.kind());
    // A drain that timed out holds the claim, so the port is refused before it is opened again.
    let busy = Arc::new(InUse::claim(&path).unwrap());
    assert_eq!(serial(), Err(io::ErrorKind::ResourceBusy));
    drop(busy);
    assert_ne!(serial(), Err(io::ErrorKind::ResourceBusy), "the claim ended with the drain");
}

#[test]
fn a_file_stays_taken_while_its_port_or_a_timed_out_write_holds_it() {
    let dir = std::env::temp_dir().join(format!("vectorcraft-cut-file-taken-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("job.plt");
    let open = || Connection::File { path: path.clone() }.open().map(drop).map_err(|e| e.kind());
    let port = Connection::File { path: path.clone() }.open().unwrap();
    assert_eq!(open(), Err(io::ErrorKind::ResourceBusy), "a second send while the first port is open");
    drop(port);
    // A write that timed out holds the claim until the system returns from it.
    let busy = Arc::new(InUse::claim(&path).unwrap());
    let (release, held) = std::sync::mpsc::channel::<()>();
    let (ended, end) = std::sync::mpsc::channel::<()>();
    let worker = Arc::clone(&busy);
    let stuck = bounded(Duration::from_millis(1), move || {
        let _ = held.recv();
        drop(worker);
        let _ = ended.send(());
        Ok(())
    });
    assert_eq!(stuck.err().map(|e| e.kind()), Some(io::ErrorKind::TimedOut));
    drop(busy);
    assert_eq!(open(), Err(io::ErrorKind::ResourceBusy), "the timed-out write still runs");
    drop(release);
    end.recv().unwrap();
    assert_eq!(open(), Ok(()));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn opening_a_network_cutter_times_out_during_address_resolution() {
    let (release, held) = mpsc::channel::<()>();
    let result = open_network(Duration::from_millis(10), move || {
        // A lookup that cannot finish within the connection budget. The fallback prevents a
        // broken deadline from hanging the test.
        let _ = held.recv_timeout(Duration::from_secs(2));
        Err(io::Error::other("lookup returned after the deadline"))
    });
    drop(release);
    assert_eq!(result.map(drop).unwrap_err().kind(), io::ErrorKind::TimedOut);
}

#[test]
fn opening_a_network_cutter_gives_later_addresses_time_to_connect() {
    let addresses = [one("127.0.0.1:4000"), one("[::1]:4000")];
    let mut attempts = Vec::new();
    let remaining = Duration::from_secs(3);
    let mut budgets = [CONNECT_TIMEOUT, remaining].into_iter();
    let connection = connect(
        &addresses,
        || budgets.next().unwrap(),
        |address, timeout| {
            attempts.push((*address, timeout));
            if *address == addresses[0] { Err(io::ErrorKind::TimedOut.into()) } else { Ok(*address) }
        },
    );
    assert_eq!(connection.unwrap(), addresses[1]);
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0], (addresses[0], CONNECT_TIMEOUT / 2));
    assert_eq!(attempts[1], (addresses[1], remaining));
}

#[test]
fn opening_a_network_cutter_does_not_dial_after_the_deadline() {
    let error = connect(
        &[one("127.0.0.1:4000")],
        || Duration::ZERO,
        |_, _| -> io::Result<()> {
            panic!("a TCP attempt would run after the full connection budget was spent");
        },
    );
    assert_eq!(error.unwrap_err().kind(), io::ErrorKind::TimedOut);
}

#[test]
fn a_network_port_discards_a_late_reply_and_reads_the_next_one() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    // A reply that never comes fails the read. A busy machine can need longer than READ_TIMEOUT for one that does.
    stream.set_read_timeout(Some(WRITE_TIMEOUT)).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    peer.write_all(b"late\x03").unwrap();
    // The handshake: the late reply has arrived before it is discarded.
    let mut first = [0u8; 1];
    stream.peek(&mut first).unwrap();
    let mut port = NetworkPort { stream: Some(stream), _busy: Connected::claim(&[]).unwrap() };
    port.discard_input().unwrap();
    peer.write_all(b"now\x03").unwrap();
    let (mut buf, mut got) = ([0u8; 16], Vec::new());
    while !got.contains(&0x03) {
        let n = port.read(&mut buf).unwrap();
        assert!(n > 0, "the reply came within the read timeout");
        got.extend_from_slice(&buf[..n]);
    }
    assert_eq!(got, b"now\x03");
}

#[test]
fn a_network_port_sends_the_bytes_and_closes() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let mut port = Connection::Network { address }.open().unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    port.write_all(b"IN;PU0,0;").unwrap();
    port.close().unwrap();
    // A port left open fails the read instead of holding the test.
    peer.set_read_timeout(Some(WRITE_TIMEOUT)).unwrap();
    let mut got = Vec::new();
    // The read ends only once the port has closed.
    peer.read_to_end(&mut got).unwrap();
    assert_eq!(got, b"IN;PU0,0;");
}

#[test]
fn a_network_address_stays_taken_while_a_port_to_it_is_open() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let open = || Connection::Network { address: address.clone() }.open().map_err(|e| e.kind());
    let port = open().unwrap();
    assert_eq!(open().map(drop), Err(io::ErrorKind::ResourceBusy), "a second send while the first port is open");
    drop(port);
    assert!(open().is_ok());
}

#[test]
fn discarding_input_stops_when_the_peer_keeps_sending() {
    // A peer that sends 512 bytes at every read for 1,000 reads, then nothing.
    let mut reads = 0;
    let flood = drain(|| {
        reads += 1;
        Ok(if reads <= 1000 { 512 } else { 0 })
    });
    assert_eq!(flood.err().map(|e| e.kind()), Some(io::ErrorKind::InvalidData));
    assert!(reads <= DISCARD_BYTES / 512 + 1, "stopped after {reads} reads");
    // A few bytes left over are dropped.
    let mut left = [3usize, 0].into_iter();
    assert!(drain(|| Ok(left.next().unwrap_or(0))).is_ok());
}

#[cfg(unix)]
#[test]
fn a_file_is_taken_by_every_path_that_leads_to_it() {
    let dir = std::env::temp_dir().join(format!("vectorcraft-cut-file-links-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("job.plt");
    std::fs::write(&path, b"").unwrap();
    let (link, hard, folder) = (dir.join("link.plt"), dir.join("hard.plt"), dir.join("folder"));
    std::os::unix::fs::symlink(&path, &link).unwrap();
    std::fs::hard_link(&path, &hard).unwrap();
    std::os::unix::fs::symlink(&dir, &folder).unwrap();
    let open = |p: &Path| Connection::File { path: p.to_path_buf() }.open().map(drop).map_err(|e| e.kind());
    let port = Connection::File { path: path.clone() }.open().unwrap();
    for other in [&link, &hard, &folder.join("job.plt"), &dir.join(".").join("job.plt")] {
        assert_eq!(open(other), Err(io::ErrorKind::ResourceBusy), "{}", other.display());
    }
    drop(port);
    assert_eq!(open(&link), Ok(()));
    // A file not yet made is taken by where it goes, and once made, by the file itself.
    let new = dir.join("new.plt");
    let port = Connection::File { path: new.clone() }.open().unwrap();
    assert_eq!(open(&folder.join("new.plt")), Err(io::ErrorKind::ResourceBusy));
    std::fs::hard_link(&new, dir.join("new-hard.plt")).unwrap();
    assert_eq!(open(&dir.join("new-hard.plt")), Err(io::ErrorKind::ResourceBusy));
    drop(port);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn two_hard_links_to_one_file_do_not_both_open_it() {
    let dir = std::env::temp_dir().join(format!("vectorcraft-cut-file-hard-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (path, hard) = (dir.join("job.plt"), dir.join("hard.plt"));
    std::fs::write(&path, b"kept").unwrap();
    std::fs::hard_link(&path, &hard).unwrap();
    let port = Connection::File { path: path.clone() }.open().unwrap();
    let other = Connection::File { path: hard.clone() }.open().map(drop).map_err(|e| e.kind());
    assert_eq!(other, Err(io::ErrorKind::ResourceBusy));
    drop(port);
    assert_eq!(std::fs::read(&hard).unwrap(), b"kept");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn two_paths_that_lead_to_one_new_file_do_not_both_open_it() {
    let dir = std::env::temp_dir().join(format!("vectorcraft-cut-file-dangling-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (path, link) = (dir.join("job.plt"), dir.join("link.plt"));
    // A link to a file not made yet: the two paths are taken as different places.
    std::os::unix::fs::symlink(&path, &link).unwrap();
    let (by_link, by_path) = (InUse::claim(&link).unwrap(), InUse::claim(&path).unwrap());
    let made = OpenOptions::new().write(true).create(true).truncate(false).open(&link).unwrap();
    by_link.opened(&made).unwrap();
    let same = OpenOptions::new().write(true).open(&path).unwrap();
    assert_eq!(by_path.opened(&same).map_err(|e| e.kind()), Err(io::ErrorKind::ResourceBusy));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_hard_link_to_a_file_in_use_is_refused() {
    let dir = std::env::temp_dir().join(format!("vectorcraft-cut-file-in-use-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (path, hard) = (dir.join("job.plt"), dir.join("hard.plt"));
    std::fs::write(&path, b"").unwrap();
    std::fs::hard_link(&path, &hard).unwrap();
    assert_eq!(path_identity(&path), path_identity(&hard));
    assert!(path_identity(&path).is_some());
    let port = Connection::File { path: path.clone() }.open().unwrap();
    let second = Connection::File { path: hard.clone() }.open().map(drop).map_err(|e| e.kind());
    assert_eq!(second, Err(io::ErrorKind::ResourceBusy));
    drop(port);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A serial port on a pseudo-terminal, as a cutter on a USB serial adapter shows up.
#[cfg(target_os = "linux")]
#[test]
fn a_serial_port_stays_exclusive_and_taken_while_a_job_runs() {
    use serialport::SerialPort as _;

    let (_cutter, terminal) = serialport::TTYPort::pair().unwrap();
    let path = terminal.name().unwrap();
    let mut port = Connection::Serial { path: path.clone(), baud: 9600 }.open().unwrap();
    port.write_all(b"IN;").unwrap();
    // After a chunk has gone out, another program still cannot open the port, and a send to it
    // as a file waits for this one.
    let other = OpenOptions::new().read(true).write(true).open(&path).map(drop).map_err(|e| e.raw_os_error());
    assert_eq!(other, Err(Some(16)), "EBUSY");
    assert_eq!(InUse::claim(Path::new(&path)).map(drop).map_err(|e| e.kind()), Err(io::ErrorKind::ResourceBusy));
    port.close().unwrap();
    drop(port);
    let as_file = InUse::claim(Path::new(&path)).map(drop).map_err(|e| e.kind());
    assert_eq!(as_file, Ok(()));
}
