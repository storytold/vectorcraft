//! Tests for the ports a cut job is sent through, on what this computer has without a cutter: a
//! file, a local socket and, on Linux, a pseudo-terminal.

use std::collections::VecDeque;
use std::sync::{Condvar, MutexGuard};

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

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
fn endpoint(address: u8, bulk: bool, out: bool) -> UsbEndpoint {
    UsbEndpoint { address, bulk, out }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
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

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
#[test]
fn a_usb_device_without_a_bulk_endpoint_each_way_is_refused() {
    let no_in = [endpoint(0x01, true, true), endpoint(0x81, false, false)];
    assert_eq!(bulk_pair(no_in).unwrap_err().kind(), io::ErrorKind::Unsupported);
    let no_out = [endpoint(0x81, true, false), endpoint(0x02, false, true)];
    assert_eq!(bulk_pair(no_out).unwrap_err().kind(), io::ErrorKind::Unsupported);
    assert!(bulk_pair([]).is_err());
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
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

/// Writes all of `bytes`, offering again what the port did not take.
fn write_whole(port: &mut impl Port, mut bytes: &[u8]) {
    while !bytes.is_empty() {
        let taken = port.write(bytes).unwrap();
        bytes = &bytes[taken..];
    }
}

/// Ends the job on `port` and waits for what it reports.
fn finished(port: &mut impl Port) -> Receipt {
    loop {
        if let Some(receipt) = port.finish().unwrap() {
            return receipt;
        }
    }
}

/// A limit that no test reaches unless the port hangs.
const LONG: Duration = Duration::from_secs(60);

/// The line of a serial port, which both handles of the port share. It sends what the system holds
/// each time it is asked how much that is.
#[derive(Clone, Default)]
struct Wire(Arc<(Mutex<WireState>, Condvar)>);

#[derive(Default)]
struct WireState {
    /// The plotter holds back data, so the system keeps what it is given.
    paused: bool,
    /// A write waits until the plotter goes on or the system drops what it holds.
    stuck: bool,
    /// Why the next writes take nothing.
    refuses: VecDeque<io::ErrorKind>,
    held: Vec<u8>,
    /// The most bytes the system held.
    most: usize,
    sent: Vec<u8>,
    replies: VecDeque<&'static [u8]>,
    flushed: bool,
}

impl Wire {
    fn lock(&self) -> MutexGuard<'_, WireState> {
        self.0.0.lock().unwrap()
    }

    /// The plotter takes data again.
    fn go_on(&self) {
        let mut state = self.lock();
        (state.paused, state.stuck) = (false, false);
        self.0.1.notify_all();
    }
}

impl io::Write for Wire {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut state = self.lock();
        if let Some(kind) = state.refuses.pop_front() {
            return Err(kind.into());
        }
        state.held.extend_from_slice(bytes);
        state.most = state.most.max(state.held.len());
        while state.stuck {
            state = self.0.1.wait(state).unwrap();
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut state = self.lock();
        assert!(state.held.is_empty(), "a flush that waits cannot be stopped");
        state.flushed = true;
        Ok(())
    }
}

impl io::Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let reply = self.lock().replies.pop_front().ok_or(io::ErrorKind::TimedOut)?;
        buf[..reply.len()].copy_from_slice(reply);
        Ok(reply.len())
    }
}

impl SerialHandle for Wire {
    fn queued(&self) -> u32 {
        let mut guard = self.lock();
        let state = &mut *guard;
        if !state.paused && !state.stuck {
            state.sent.append(&mut state.held);
        }
        u32::try_from(state.held.len()).unwrap()
    }

    fn discard(&self) {
        let mut state = self.lock();
        state.held.clear();
        state.stuck = false;
        self.0.1.notify_all();
    }

    fn discard_input(&self) -> io::Result<()> {
        self.lock().replies.clear();
        Ok(())
    }
}

/// A port on `wire` that is given `room` bytes ahead of the line, at a `path` of its own.
fn line(wire: &Wire, path: &str, room: usize) -> SerialPort<Wire> {
    let handles = (wire.clone(), wire.clone());
    SerialPort::open(path, room, LONG, &|| false, move || Ok(handles)).unwrap()
}

/// Waits until no send holds `path`.
fn until_free(path: &str) {
    let deadline = Instant::now() + LONG;
    while InUse::claim(Path::new(path)).is_err() {
        if Instant::now() >= deadline {
            panic!("{path} is still held");
        }
        std::thread::yield_now();
    }
}

#[test]
fn a_serial_port_is_given_what_the_line_sends_in_a_second_at_most() {
    for (baud, bytes) in [(300, 25), (9600, 800), (921_600, CHUNK_BYTES), (1, 1)] {
        assert_eq!(serial_room(baud), bytes, "{baud}");
    }
}

#[test]
fn a_serial_port_is_opened_with_the_flow_control_chosen() {
    use serialport::FlowControl;

    assert_eq!(Flow::default(), Flow::None);
    for (id, flow, control) in [
        ("none", Flow::None, FlowControl::None),
        ("software", Flow::Software, FlowControl::Software),
        ("hardware", Flow::Hardware, FlowControl::Hardware),
    ] {
        assert_eq!((Flow::from_id(id), flow.id()), (Some(flow), id));
        let expected = serialport::new("port", 19_200).flow_control(control).timeout(READ_TIMEOUT);
        assert_eq!(serial_settings("port", 19_200, flow), expected, "{id}");
    }
    for unknown in ["", "None", "xon"] {
        assert_eq!(Flow::from_id(unknown), None, "{unknown:?}");
    }
}

#[test]
fn a_serial_plotter_that_holds_back_data_gets_the_whole_job_once_it_goes_on() {
    let job: Vec<u8> = (0..700).map(|i| (i % 251) as u8).collect();
    let wire = Wire::default();
    {
        let mut state = wire.lock();
        state.paused = true;
        state.refuses.extend([io::ErrorKind::TimedOut, io::ErrorKind::WouldBlock, io::ErrorKind::Interrupted]);
    }
    let path = "no-such-folder/serial-port-that-holds-back";
    let mut port = line(&wire, path, 300);
    let mut taken = 0;
    while taken < 300 {
        taken += port.write(&job[taken..]).unwrap();
    }
    assert_eq!(port.write(&job[taken..]).unwrap(), 0, "the system has no room");
    assert!(!port.holds(), "a cancel need not wait for the plotter");
    assert_eq!((wire.lock().held.as_slice(), taken), (&job[..300], 300));
    wire.go_on();
    write_whole(&mut port, &job[taken..]);
    assert_eq!(finished(&mut port), Receipt::Written);
    let state = wire.lock();
    assert!(state.sent == job, "{} bytes", state.sent.len());
    assert_eq!((state.most, state.flushed), (300, true));
    drop(state);
    port.close();
    assert!(wire.lock().sent == job, "closing drops nothing of a job that was sent");
    until_free(path);
}

#[test]
fn giving_up_a_serial_port_drops_what_the_system_holds_and_frees_the_port() {
    // While a write waits for the plotter, and while the end of the job does.
    for (path, stuck) in [("no-such-folder/serial-port-stuck-in-a-write", true), ("no-such-folder/serial-port-stuck-at-the-end", false)] {
        let wire = Wire::default();
        wire.lock().stuck = stuck;
        wire.lock().paused = true;
        let mut port = line(&wire, path, 10);
        if stuck {
            assert_eq!(port.write(b"IN;PD;").unwrap(), 0, "{path}");
        } else {
            write_whole(&mut port, b"IN;PD;");
        }
        assert_eq!(port.finish().unwrap(), None, "{path}");
        assert_eq!(wire.lock().held, b"IN;PD;", "{path}");
        assert_eq!(InUse::claim(Path::new(path)).map(drop).map_err(|e| e.kind()), Err(io::ErrorKind::ResourceBusy), "{path}");
        port.close();
        until_free(path);
        wire.go_on();
        assert_eq!(wire.queued(), 0, "{path}");
        assert_eq!(wire.lock().sent, b"", "{path}: nothing goes out later");
        assert_eq!(port.write(b"SP0;").unwrap_err().kind(), io::ErrorKind::NotConnected, "{path}");
    }
}

#[test]
fn a_serial_port_answers_through_its_second_handle() {
    let wire = Wire::default();
    let mut port = line(&wire, "no-such-folder/serial-port-that-answers", 10);
    wire.lock().replies.extend([&b"old"[..], b"0\x03"]);
    let mut buf = [0u8; 8];
    assert_eq!((port.read(&mut buf).unwrap(), &buf[..3]), (3, &b"old"[..]));
    port.discard_input().unwrap();
    assert_eq!(port.read(&mut buf).unwrap(), 0, "a read that times out reads nothing");
    port.close();
    assert_eq!(port.read(&mut buf).unwrap_err().kind(), io::ErrorKind::NotConnected);
    assert_eq!(port.discard_input().unwrap_err().kind(), io::ErrorKind::NotConnected);
}

#[test]
fn a_cancel_ends_the_wait_for_a_serial_port_that_opens_late() {
    let path = "no-such-folder/serial-port-that-opens-late";
    let wire = Wire::default();
    let handles = (wire.clone(), wire.clone());
    let ((let_open, opens), (began, has_begun)) = (mpsc::channel::<()>(), mpsc::channel::<()>());
    let control = Control::default();
    // Canceled once the system is at work on the opening.
    let canceled = || {
        if has_begun.try_recv().is_ok() {
            control.cancel();
        }
        control.canceled()
    };
    let opened = SerialPort::open(path, 10, LONG, &canceled, move || {
        began.send(()).unwrap();
        let _ = opens.recv();
        Ok(handles)
    });
    assert_eq!(opened.err().map(|e| e.to_string()).as_deref(), Some("connecting was canceled"));
    assert_eq!(InUse::claim(Path::new(path)).map(drop).map_err(|e| e.kind()), Err(io::ErrorKind::ResourceBusy));
    let_open.send(()).unwrap();
    until_free(path);
    assert_eq!(wire.lock().sent, b"");
}

#[test]
fn a_usb_cutter_is_told_from_another_of_its_model_by_its_serial_number() {
    for (reported, serial) in
        [(Some("A1"), Some("0b4d:112f:A1")), (Some(" A1 "), Some("0b4d:112f:A1")), (Some("  "), None), (Some(""), None), (None, None)]
    {
        assert_eq!(usb_serial(0x0b4d, 0x112f, reported).as_deref(), serial, "{reported:?}");
    }
    assert_ne!(usb_serial(0x0b4d, 0x112f, Some("A1")), usb_serial(0x0b4d, 0x1137, Some("A1")), "another model");
}

#[test]
fn a_write_to_a_file_fails_only_past_its_limit() {
    // Any open file: the writes here are stand-ins, and nothing is written to it.
    let file = File::open(std::env::current_exe().unwrap()).unwrap();
    let port = |limit: Duration| {
        let (tell, done) = mpsc::channel();
        let writing = Some(FileWrite { done, len: 3, deadline: Instant::now() + limit });
        (FilePort { file: Some(file.try_clone().unwrap()), write_over: false, writing, limit, busy: None }, tell)
    };
    let (mut late, _tell) = port(Duration::ZERO);
    let failed = late.write(b"IN;").map_err(|e| e.to_string());
    assert_eq!(failed, Err(FILE_TIMED_OUT.to_string()));
    assert_eq!(late.write(b"IN;").map_err(|e| e.kind()), Err(io::ErrorKind::NotConnected), "the file is closed");

    let (mut slow, tell) = port(Duration::from_secs(3600));
    assert_eq!(slow.write(b"IN;").unwrap(), 0, "the write still runs");
    tell.send(Ok(())).unwrap();
    assert_eq!(slow.write(b"IN;").unwrap(), 3);
}

#[test]
fn a_network_address_is_read_the_same_way_on_every_system() {
    let address = |text: &str| Typed::Address(one(text));
    let name = |host: &str, port: u16| Typed::Name(host.to_string(), port);
    for (typed, read) in [
        ("192.168.1.20", address("192.168.1.20:9100")),
        ("192.168.001.020", address("192.168.1.20:9100")),
        (" 192.168.1.20 : 4000 ", address("192.168.1.20:4000")),
        ("tcp://192.168.1.20:4000", address("192.168.1.20:4000")),
        ("TCP://192.168.1.20/", address("192.168.1.20:9100")),
        ("plotter.local", name("plotter.local", 9100)),
        ("plotter2:4000", name("plotter2", 4000)),
        // A name can start with numbers, and four numbers with one more part are a name.
        ("10.0.0.1.example", name("10.0.0.1.example", 9100)),
        ("fe80::1%en0", name("fe80::1%en0", 9100)),
        ("[::1]:4000", name("::1", 4000)),
    ] {
        assert_eq!(typed_address(typed).unwrap(), read, "{typed:?}");
    }
    for typed in [
        "",
        "tcp://",
        "192.168.1",
        "3232235796",
        "0xC0A80114",
        "192.168.1.256",
        "192.168.1.0020",
        "0x1.2.3.4",
        "192.168.1.20.",
        "1.2.3.4.5",
        ":9100",
        "plotter:",
        "plotter:70000",
        "a:b:c",
        "[::1",
        "[::1]4000",
    ] {
        assert_eq!(typed_address(typed).map_err(|e| e.kind()), Err(io::ErrorKind::InvalidInput), "{typed:?}");
    }
}

#[test]
fn a_network_cutter_that_is_not_reached_says_what_to_check() {
    let unknown = looked_up(Err(io::Error::other("the system's reason"))).unwrap_err();
    assert_eq!(unknown.to_string(), "no device with this name was found on the network: the system's reason");
    assert_eq!(looked_up(Ok(Vec::new())).unwrap_err().kind(), io::ErrorKind::NotFound);
    for kind in [io::ErrorKind::ConnectionRefused, io::ErrorKind::TimedOut, io::ErrorKind::NotFound] {
        for macos in [false, true] {
            let shown = not_reached(io::Error::new(kind, "no answer"), macos);
            assert_eq!(shown.kind(), kind);
            let text = shown.to_string();
            assert!(text.starts_with("no answer. Check the address, and that the plotter is on"), "{text}");
            assert_eq!(text.contains("Local Network"), macos, "{text}");
        }
    }
    for kind in [io::ErrorKind::InvalidInput, io::ErrorKind::ResourceBusy] {
        assert_eq!(not_reached(io::Error::new(kind, "no answer"), true).to_string(), "no answer");
    }
}

#[test]
fn a_port_tells_when_it_holds_bytes_that_it_has_not_counted() {
    let wire = Wire::default();
    wire.lock().stuck = true;
    // The senders of a send hold the port in a box.
    let mut port: Box<dyn Port + Send> = Box::new(line(&wire, "no-such-folder/serial-port-that-holds-bytes", 10));
    assert_eq!(port.settle().unwrap(), Some(0), "nothing was offered yet");
    assert_eq!(port.write(b"IN;").unwrap(), 0);
    assert!(port.holds());
    assert_eq!(port.settle().unwrap(), None);
    assert!(port.holds());
    wire.go_on();
    let taken = loop {
        if let Some(taken) = port.settle().unwrap() {
            break taken;
        }
    };
    assert_eq!((taken, port.holds()), (3, false));
    wire.lock().refuses.push_back(io::ErrorKind::BrokenPipe);
    assert_eq!(port.write(b"SP1;").unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    assert!(!port.holds());
}

#[test]
fn a_flatpak_says_that_it_reaches_no_serial_port_or_usb_cutter() {
    let error = |kind: io::ErrorKind| io::Error::new(kind, "no such port");
    for (kind, flatpak, told) in [
        (io::ErrorKind::NotFound, true, true),
        (io::ErrorKind::PermissionDenied, true, true),
        (io::ErrorKind::NotFound, false, false),
        // A bad speed and a port that an earlier send holds have another cause.
        (io::ErrorKind::InvalidInput, true, false),
        (io::ErrorKind::ResourceBusy, true, false),
    ] {
        let shown = explained(error(kind), flatpak);
        assert_eq!(shown.kind(), kind);
        let suffix = if told { ". The Flatpak app cannot use serial ports or USB cutters. Use the Network connection instead" } else { "" };
        assert_eq!(shown.to_string(), format!("no such port{suffix}"), "{kind:?} {flatpak}");
    }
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
    let serial = Connection::Serial { path: "unused".into(), baud: 10, flow: Flow::None };
    assert_eq!(serial.open(&Control::default()).err().map(|e| e.kind()), Some(io::ErrorKind::InvalidInput));
    let file = Connection::File { path: PathBuf::new() };
    assert_eq!(file.open(&Control::default()).err().map(|e| e.kind()), Some(io::ErrorKind::InvalidInput));
}

#[test]
fn a_file_port_writes_over_the_file_and_answers_nothing() {
    let dir = std::env::temp_dir().join(format!("vectorcraft-cut-file-port-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("job.plt");
    std::fs::write(&path, b"an older and longer job").unwrap();
    // Opened and closed without a write, as when a job is refused: the file stays as it was.
    let mut port = Connection::File { path: path.clone() }.open(&Control::default()).unwrap();
    assert!(!port.answers());
    port.close();
    assert_eq!(std::fs::read(&path).unwrap(), b"an older and longer job");
    let mut port = Connection::File { path: path.clone() }.open(&Control::default()).unwrap();
    write_whole(&mut port, b"IN;");
    write_whole(&mut port, b"PU;");
    assert_eq!(finished(&mut port), Receipt::Written);
    port.close();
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
    let serial = || {
        Connection::Serial { path: path.to_string_lossy().into_owned(), baud: 9600, flow: Flow::None }
            .open(&Control::default())
            .map(drop)
            .map_err(|e| e.kind())
    };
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
    let open = || Connection::File { path: path.clone() }.open(&Control::default()).map(drop).map_err(|e| e.kind());
    let port = Connection::File { path: path.clone() }.open(&Control::default()).unwrap();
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
    let (mut peer, _) = listener.accept().unwrap();
    peer.write_all(b"late\x03").unwrap();
    // The handshake: the late reply has arrived before it is discarded.
    let mut first = [0u8; 1];
    stream.peek(&mut first).unwrap();
    let mut port = NetworkPort::new(stream, Connected::claim(&[]).unwrap()).unwrap();
    port.discard_input().unwrap();
    peer.write_all(b"now\x03").unwrap();
    let (mut buf, mut got) = ([0u8; 16], Vec::new());
    // A busy machine can need several reads, each of which waits for a second. A reply that never comes ends them.
    for _ in 0..60 {
        let n = port.read(&mut buf).unwrap();
        got.extend_from_slice(&buf[..n]);
        if got.contains(&0x03) {
            break;
        }
    }
    assert_eq!(got, b"now\x03");
}

/// A network port, and the cutter's side of its connection.
fn connected() -> (NetworkPort, TcpStream) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let port = open_network(CONNECT_TIMEOUT, move || Ok(vec![address])).unwrap();
    assert_eq!(port.peer(), Some(address.ip()));
    (port, listener.accept().unwrap().0)
}

/// A job longer than the buffers of a connection, whose bytes tell a lost or repeated piece.
fn long_job() -> Vec<u8> {
    (0..40_000u32).flat_map(|i| format!("PD{i};").into_bytes()).collect()
}

#[test]
fn a_network_cutter_that_sends_before_it_reads_gets_the_whole_job_and_confirms_it() {
    let (mut port, mut cutter) = connected();
    // Small buffers, which the job and the cutter's bytes both outgrow.
    socket2::SockRef::from(port.stream.as_ref().unwrap()).set_recv_buffer_size(SEND_BUFFER).unwrap();
    socket2::SockRef::from(&cutter).set_recv_buffer_size(SEND_BUFFER).unwrap();
    socket2::SockRef::from(&cutter).set_send_buffer_size(SEND_BUFFER).unwrap();
    // The cutter sends until the connection takes no more, so its next write waits for the port to read.
    cutter.set_nonblocking(true).unwrap();
    let full = loop {
        if let Err(e) = cutter.write(&[b'?'; 4096]) {
            break e.kind();
        }
    };
    assert_eq!(full, io::ErrorKind::WouldBlock);
    cutter.set_nonblocking(false).unwrap();
    // A port that does not read fails the cutter's write, and with it the test, instead of holding it.
    cutter.set_write_timeout(Some(WRITE_TIMEOUT)).unwrap();
    let job = long_job();
    let reader = std::thread::spawn(move || {
        cutter.write_all(&[b'?'; 200_000]).unwrap();
        let mut got = Vec::new();
        cutter.read_to_end(&mut got).unwrap();
        // The cutter closes its side here, once it has read the end of the job.
        got
    });
    write_whole(&mut port, &job);
    assert_eq!(finished(&mut port), Receipt::Confirmed);
    port.close();
    assert!(reader.join().unwrap() == job, "the cutter got the whole job");
}

#[test]
fn a_network_cutter_that_leaves_its_side_open_does_not_confirm_the_job() {
    let (mut port, mut cutter) = connected();
    write_whole(&mut port, b"IN;PU0,0;");
    // However often it is asked, the port does not give up by itself.
    for _ in 0..3 {
        assert_eq!(port.finish().unwrap(), None);
    }
    let control = crate::send::Control::default();
    control.stop_waiting();
    assert_eq!(crate::send::finish(&mut port, &control, None).unwrap(), Receipt::Unconfirmed);
    let mut got = Vec::new();
    // The read ends because the port has ended the job.
    cutter.read_to_end(&mut got).unwrap();
    assert_eq!(got, b"IN;PU0,0;");

    // A cutter that never stops sending does not hold the send.
    let (mut port, mut cutter) = connected();
    let flood = std::thread::spawn(move || while cutter.write_all(&[b'?'; 4096]).is_ok() {});
    write_whole(&mut port, b"IN;");
    assert_eq!(finished(&mut port), Receipt::Unconfirmed);
    assert_eq!(port.dropped, CLOSING_BYTES);
    drop(port);
    flood.join().unwrap();
}

#[test]
fn a_network_cutter_that_closed_its_side_before_the_job_does_not_confirm_it() {
    for sent_first in [&b""[..], b"ready"] {
        let (mut port, mut cutter) = connected();
        cutter.write_all(sent_first).unwrap();
        cutter.shutdown(Shutdown::Write).unwrap();
        // The handshake: the end of the cutter's side has arrived.
        let stream = port.stream.as_mut().unwrap();
        stream.set_nonblocking(false).unwrap();
        let mut first = vec![0u8; sent_first.len()];
        stream.read_exact(&mut first).unwrap();
        assert_eq!(stream.peek(&mut [0u8; 1]).unwrap(), 0);
        stream.set_nonblocking(true).unwrap();
        write_whole(&mut port, b"IN;");
        assert_eq!(finished(&mut port), Receipt::Unconfirmed);
        port.close();
        let mut got = Vec::new();
        cutter.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"IN;", "the cutter still gets the job");
    }
}

#[test]
fn a_paused_network_cutter_holds_the_job_and_gets_the_rest_once_it_goes_on() {
    let (mut port, mut cutter) = connected();
    let stream = port.stream.as_ref().unwrap();
    let buffer = socket2::SockRef::from(stream).send_buffer_size().unwrap();
    // Linux reports twice the size asked for.
    assert!(buffer <= 2 * SEND_BUFFER, "the system holds {buffer} bytes of the job");

    // Paused: the job goes out until the buffers of both sides are full, and then a write takes
    // nothing and is no error.
    let job: Vec<u8> = long_job().repeat(64);
    let mut sent = 0;
    loop {
        let taken = port.write(&job[sent..][..CHUNK_BYTES]).unwrap();
        if taken == 0 {
            break;
        }
        sent += taken;
    }
    let end = sent + 50_000;
    let reader = std::thread::spawn(move || {
        let mut got = Vec::new();
        cutter.read_to_end(&mut got).unwrap();
        got
    });
    write_whole(&mut port, &job[sent..end]);
    assert_eq!(finished(&mut port), Receipt::Confirmed);
    assert!(reader.join().unwrap() == job[..end], "no byte is lost or sent twice");
}

#[test]
fn a_broken_network_connection_ends_the_send_with_the_reason() {
    let (mut port, cutter) = connected();
    write_whole(&mut port, b"IN;");
    // The handshake: the bytes have arrived. Closing with them unread breaks the connection off.
    cutter.peek(&mut [0u8; 1]).unwrap();
    drop(cutter);
    let failed = (0..1000).find_map(|_| port.write(&[b' '; CHUNK_BYTES]).err()).expect("the writes fail");
    let kinds = [io::ErrorKind::ConnectionReset, io::ErrorKind::BrokenPipe, io::ErrorKind::ConnectionAborted];
    assert!(kinds.contains(&failed.kind()), "{failed:?}");

    // Broken off after the last byte, the job is not confirmed.
    let (mut port, cutter) = connected();
    write_whole(&mut port, b"IN;");
    cutter.peek(&mut [0u8; 1]).unwrap();
    drop(cutter);
    assert_eq!(finished(&mut port), Receipt::Unconfirmed);
}

#[test]
fn a_network_address_stays_taken_while_a_port_to_it_is_open() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let open = || Connection::Network { address: address.clone() }.open(&Control::default()).map_err(|e| e.kind());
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
    let open = |p: &Path| Connection::File { path: p.to_path_buf() }.open(&Control::default()).map(drop).map_err(|e| e.kind());
    let port = Connection::File { path: path.clone() }.open(&Control::default()).unwrap();
    for other in [&link, &hard, &folder.join("job.plt"), &dir.join(".").join("job.plt")] {
        assert_eq!(open(other), Err(io::ErrorKind::ResourceBusy), "{}", other.display());
    }
    drop(port);
    assert_eq!(open(&link), Ok(()));
    // A file not yet made is taken by where it goes, and once made, by the file itself.
    let new = dir.join("new.plt");
    let port = Connection::File { path: new.clone() }.open(&Control::default()).unwrap();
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
    let port = Connection::File { path: path.clone() }.open(&Control::default()).unwrap();
    let other = Connection::File { path: hard.clone() }.open(&Control::default()).map(drop).map_err(|e| e.kind());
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
    let port = Connection::File { path: path.clone() }.open(&Control::default()).unwrap();
    let second = Connection::File { path: hard.clone() }.open(&Control::default()).map(drop).map_err(|e| e.kind());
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
    let mut port = Connection::Serial { path: path.clone(), baud: 9600, flow: Flow::None }.open(&Control::default()).unwrap();
    write_whole(&mut port, b"IN;");
    // After a chunk has gone out, another program still cannot open the port, and a send to it
    // as a file waits for this one.
    let other = OpenOptions::new().read(true).write(true).open(&path).map(drop).map_err(|e| e.raw_os_error());
    assert_eq!(other, Err(Some(16)), "EBUSY");
    assert_eq!(InUse::claim(Path::new(&path)).map(drop).map_err(|e| e.kind()), Err(io::ErrorKind::ResourceBusy));
    port.close();
    drop(port);
    until_free(&path);
}
