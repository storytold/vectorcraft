//! The ports a cut job is sent through (the `device` feature, desktop only): a USB cutter of
//! Graphtec's vendor id, or whose vendor and product ids the machine table or the GCC module lists
//! ([`is_usb_cutter`]), a serial port, a raw network socket (port 9100 by default), or a file such
//! as a printer device. USB goes through nusb on Linux, macOS and Windows, and through the system's
//! libusb on FreeBSD (`device/libusb.rs`); on other systems a USB connection fails with an error.
//!
//! A stopgap, as [`crate::send`] is: the craft-libs pin bump that brings the shared machine layer
//! (<https://github.com/storytold/stencilcraft/issues/216>) replaces this module.

use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs as _};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

// nusb lists devices on these systems only (crates/cut/Cargo.toml); FreeBSD goes through `libusb`.
// Every `cfg` on USB code here repeats one of these lists.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use nusb::{
    MaybeFuture as _,
    descriptors::TransferType,
    io::{EndpointRead, EndpointWrite},
    transfer::{Bulk, Direction, In, Out},
};

use crate::send::{CHUNK_BYTES, Control, PORT_WAIT, Port, Receipt};

mod serial;

#[cfg(target_os = "freebsd")]
mod libusb;
#[cfg(target_os = "freebsd")]
use libusb::UsbPort;
#[cfg(target_os = "freebsd")]
pub use libusb::usb_cutters;

/// Whether this build sends to USB cutters: on Linux, macOS and Windows through nusb, and
/// on FreeBSD through the system's libusb. Elsewhere [`usb_cutters`] and a [`Connection::Usb`] send
/// fail with [`io::ErrorKind::Unsupported`].
pub const USB: bool = cfg!(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"));
/// The USB vendor id of Graphtec, whose cutters Silhouette's are built on.
pub const USB_VENDOR: u16 = 0x0B4D;
/// The network port when an address gives none: the raw printing port.
pub const NETWORK_PORT: u16 = 9100;
/// The serial speeds taken, bits per second.
pub const BAUDS: RangeInclusive<u32> = 300..=921_600;
/// How long a read waits for a reply.
pub const READ_TIMEOUT: Duration = Duration::from_secs(1);
/// How long opening a file or device, or writing a piece to it, may take before it fails. A write to
/// a USB cutter, a serial port or a network socket has no limit while the connection is up.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// The send buffer asked for a network connection, in bytes. The system keeps the bytes written in
/// it until the cutter takes them, so a small one lets the progress follow the cutter.
const SEND_BUFFER: usize = 16 * 1024;
/// The most bytes read and dropped while a network cutter closes its side.
const CLOSING_BYTES: usize = 1024 * 1024;
/// How long to wait before a network connection or a serial port that was not ready is tried again.
const RETRY_WAIT: Duration = Duration::from_millis(10);
/// How long opening a serial port may take. A paired Bluetooth device connects only then.
pub const SERIAL_OPEN_TIMEOUT: Duration = Duration::from_secs(20);
/// How often a serial port that is given up is told to drop the bytes it holds, and how long each
/// time waits for its thread to close it.
const GIVE_UP_TRIES: usize = 5;
const GIVE_UP_WAIT: Duration = Duration::from_millis(50);
/// How long resolving and connecting to a network address may take in total.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// The USB transfer size.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
const USB_BUFFER: usize = 4096;
/// The most bits a serial port sends per byte: a start bit, 8 data bits, a parity bit and 2 stop
/// bits.
const SERIAL_BITS_PER_BYTE: u32 = 12;
/// The most unread input dropped before a status query.
const DISCARD_BYTES: usize = 64 * 1024;

/// How a serial plotter says that its buffer is full, so that the computer waits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Flow {
    /// It does not.
    #[default]
    None,
    /// With the XON and XOFF characters.
    Software,
    /// With the RTS and CTS lines.
    Hardware,
}

impl Flow {
    pub const ALL: [Self; 3] = [Self::None, Self::Software, Self::Hardware];

    pub fn id(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Software => "software",
            Self::Hardware => "hardware",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.id() == s)
    }
}

/// Where a cut job is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connection {
    /// A USB cutter: the one at `location` (`bus-address`, as [`usb_cutters`] lists it), or, with no
    /// location, the one connected cutter that [`default_usb_cutter`] picks for `machine` (a
    /// [`crate::MACHINES`] id).
    Usb { location: Option<String>, machine: Option<String> },
    /// A serial port at `baud` bits per second.
    Serial { path: String, baud: u32, flow: Flow },
    /// A raw socket at `host` or `host:port`.
    Network { address: String },
    /// A file, written over, or a device file.
    File { path: PathBuf },
}

/// A connection found on this computer, with a name to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub connection: Connection,
    pub name: String,
    /// What tells a USB cutter from another of its model, as [`usb_serial`] gives it; `None` for one
    /// that reports no serial number, and for a serial port.
    pub serial: Option<String>,
}

/// Whether the app runs in a Flatpak, which reaches no serial port and no USB cutter.
pub fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

impl Connection {
    /// Opens the port for the send or panel request of `control`. A cancel ends the wait for a serial
    /// port that takes long to open.
    pub fn open(&self, control: &Control) -> io::Result<Box<dyn Port + Send>> {
        self.open_port(control).map_err(|e| match self {
            Self::Usb { .. } | Self::Serial { .. } => explained(e, in_flatpak()),
            Self::Network { .. } => not_reached(e, cfg!(target_os = "macos")),
            Self::File { .. } => e,
        })
    }

    fn open_port(&self, control: &Control) -> io::Result<Box<dyn Port + Send>> {
        match self {
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
            Self::Usb { location, machine } => Ok(Box::new(UsbPort::open(location.as_deref(), machine.as_deref())?)),
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd")))]
            Self::Usb { .. } => Err(no_usb()),
            Self::Serial { path, baud, flow } => {
                check_baud(*baud)?;
                let settings = serial_settings(path, *baud, *flow);
                let canceled = || control.canceled();
                Ok(Box::new(SerialPort::open(path, serial_room(*baud), SERIAL_OPEN_TIMEOUT, &canceled, move || {
                    let port = settings.open()?;
                    let second = port.try_clone()?;
                    Ok((port, second))
                })?))
            }
            Self::Network { address } => {
                let address = address.clone();
                Ok(Box::new(open_network(CONNECT_TIMEOUT, move || socket_addresses(&address))?))
            }
            Self::File { path } => {
                if path.as_os_str().is_empty() {
                    return Err(invalid("no file was given"));
                }
                // Resolved, taken and opened within the time limit, so a folder on a mount that
                // does not answer fails the send. The claim is held until the port and every open
                // or write it started have ended. A device file is opened as it is; a regular file
                // is written over, from the first write on, so that a job refused before then
                // leaves it as it was.
                let path = path.clone();
                let (file, write_over, busy) = bounded(WRITE_TIMEOUT, move || {
                    let busy = Arc::new(InUse::claim(&path)?);
                    let regular = std::fs::metadata(&path).map_or(true, |m| m.is_file());
                    let file = OpenOptions::new().write(true).create(regular).open(&path)?;
                    busy.opened(&file)?;
                    // The file opened decides, should the path have changed kind since it was looked at.
                    let write_over = file.metadata()?.is_file();
                    Ok((file, write_over, busy))
                })?;
                Ok(Box::new(FilePort { file: Some(file), write_over, writing: None, limit: WRITE_TIMEOUT, busy: Some(busy) }))
            }
        }
    }
}

/// The error `e` of opening a USB cutter or a serial port. In a Flatpak (`flatpak`) it also says that
/// the app reaches neither and which connection works there, unless `e` is about a value the
/// connection was given or an earlier send.
fn explained(e: io::Error, flatpak: bool) -> io::Error {
    if !flatpak || matches!(e.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::ResourceBusy) {
        return e;
    }
    io::Error::new(e.kind(), format!("{e}. The Flatpak app cannot use serial ports or USB cutters. Use the Network connection instead"))
}

/// The error `e` of connecting to a network cutter, with what to check, unless `e` is about the
/// address as typed or an earlier send. On macOS (`macos`) the app also needs a permission.
fn not_reached(e: io::Error, macos: bool) -> io::Error {
    if matches!(e.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::ResourceBusy) {
        return e;
    }
    let permission = if macos { " Allow the app under System Settings > Privacy & Security > Local Network, then press Send again." } else { "" };
    let check = "Check the address, and that the plotter is on and not in a menu. It may be busy with another computer.";
    io::Error::new(e.kind(), format!("{e}. {check}{permission}"))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.to_string())
}

/// The files and devices a send has open, or an open or write that timed out still holds, each
/// with the number of its claim.
static IN_USE: Mutex<Vec<(u64, Target)>> = Mutex::new(Vec::new());
/// The number of the next claim.
static NEXT_CLAIM: AtomicU64 = AtomicU64::new(0);

/// What a send to a path writes to: the path with its links resolved, and the file itself (its
/// device and inode) once it exists, so that a symbolic or hard link to a file that is taken is
/// taken too.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    path: PathBuf,
    file: Option<(u64, u64)>,
}

impl Target {
    /// The target of `path`. A file not yet made is placed by its folder with links resolved.
    fn of(path: &Path) -> Self {
        let resolved = std::fs::canonicalize(path).ok().or_else(|| {
            let folder = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
            Some(std::fs::canonicalize(folder).ok()?.join(path.file_name()?))
        });
        Self { path: resolved.unwrap_or_else(|| path.to_path_buf()), file: path_identity(path) }
    }

    fn same(&self, other: &Self) -> bool {
        self.path == other.path || (self.file.is_some() && self.file == other.file)
    }
}

/// The device and inode of the file at `path`, where the system gives them.
#[cfg(unix)]
fn path_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(path).ok().map(|meta| (meta.dev(), meta.ino()))
}

/// The device and inode of `file`, where the system gives them.
#[cfg(unix)]
fn file_identity(file: &File) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    file.metadata().ok().map(|meta| (meta.dev(), meta.ino()))
}

/// The volume serial number and file index of the regular file at `path`, which two hard links to
/// one file share. Only a regular file is opened for them, and with no read or write access, so
/// that looking up a device such as a serial port does not open it.
#[cfg(windows)]
fn path_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::windows::fs::OpenOptionsExt as _;
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return None;
    }
    file_identity(&OpenOptions::new().access_mode(0).open(path).ok()?)
}

/// The volume serial number and file index of `file`, where the system gives them.
#[cfg(windows)]
fn file_identity(file: &File) -> Option<(u64, u64)> {
    let info = winapi_util::file::information(file).ok()?;
    Some((info.volume_serial_number(), info.file_index()))
}

#[cfg(not(any(unix, windows)))]
fn path_identity(_: &Path) -> Option<(u64, u64)> {
    None
}

#[cfg(not(any(unix, windows)))]
fn file_identity(_: &File) -> Option<(u64, u64)> {
    None
}

/// A file or device taken for one send: another send to it, by any path that leads to it, is
/// refused until this is dropped.
#[derive(Debug)]
struct InUse(u64);

impl InUse {
    /// Takes `path`, or an error when a send, or an open or write that timed out, still holds it.
    fn claim(path: &Path) -> io::Result<Self> {
        let target = Target::of(path);
        let mut held = IN_USE.lock().unwrap_or_else(PoisonError::into_inner);
        if held.iter().any(|(_, t)| t.same(&target)) {
            return Err(busy("file or device"));
        }
        let claim = NEXT_CLAIM.fetch_add(1, Ordering::Relaxed);
        held.push((claim, target));
        Ok(Self(claim))
    }

    /// Records the file `file` opened for this claim, for a file the open made, or an error when
    /// another claim holds that file: two paths that were not files yet, such as a dangling link
    /// and the file it names, can lead to one file once it is made.
    fn opened(&self, file: &File) -> io::Result<()> {
        let Some(id) = file_identity(file) else { return Ok(()) };
        let mut held = IN_USE.lock().unwrap_or_else(PoisonError::into_inner);
        if held.iter().any(|(c, t)| *c != self.0 && t.file == Some(id)) {
            return Err(busy("file or device"));
        }
        if let Some((_, target)) = held.iter_mut().find(|(c, _)| *c == self.0) {
            target.file = Some(id);
        }
        Ok(())
    }
}

/// The error for a `what` an earlier send still holds.
fn busy(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::ResourceBusy, format!("an earlier send to this {what} has not finished: try again once it has"))
}

/// The network addresses a send has a connection open to, or is connecting to, each with the
/// number of its claim.
static CONNECTED: Mutex<Vec<(u64, Vec<SocketAddr>)>> = Mutex::new(Vec::new());

/// The addresses taken for one network send: another send to any of them is refused until this is
/// dropped, so a cutter never takes two jobs at once, as when Cut reopens while a canceled send's
/// last write or status read has not returned.
#[derive(Debug)]
struct Connected(u64);

impl Connected {
    fn claim(addresses: &[SocketAddr]) -> io::Result<Self> {
        let mut held = CONNECTED.lock().unwrap_or_else(PoisonError::into_inner);
        if held.iter().any(|(_, taken)| taken.iter().any(|a| addresses.contains(a))) {
            return Err(busy("network address"));
        }
        let claim = NEXT_CLAIM.fetch_add(1, Ordering::Relaxed);
        held.push((claim, addresses.to_vec()));
        Ok(Self(claim))
    }
}

impl Drop for Connected {
    fn drop(&mut self) {
        CONNECTED.lock().unwrap_or_else(PoisonError::into_inner).retain(|(c, _)| *c != self.0);
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        IN_USE.lock().unwrap_or_else(PoisonError::into_inner).retain(|(c, _)| *c != self.0);
    }
}

/// Runs `io` on another thread and waits for it at most [`WRITE_TIMEOUT`], as opening a file destination does: for a
/// check of the destination before [`Connection::open`], which can block on a mount that does not answer.
pub fn within_write_timeout<T: Send + 'static>(io: impl FnOnce() -> io::Result<T> + Send + 'static) -> io::Result<T> {
    bounded(WRITE_TIMEOUT, io)
}

fn bounded<T: Send + 'static>(limit: Duration, io: impl FnOnce() -> io::Result<T> + Send + 'static) -> io::Result<T> {
    wait_for_io(limit, FILE_TIMED_OUT, FILE_STOPPED, io)
}

const FILE_TIMED_OUT: &str = "the file or device did not take the job in time";
const FILE_STOPPED: &str = "writing to the file or device stopped";

/// Waits at most `limit`. The worker retains the resources passed to `io` until the OS returns.
fn wait_for_io<T: Send + 'static>(
    limit: Duration,
    timeout: &str,
    disconnected: &str,
    io: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    ended_within(limit, disconnected, &start_io(io)?)?.ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, timeout.to_owned()))
}

/// Runs `io` on another thread. Its result comes through the receiver, and is dropped on that thread
/// when the receiver is gone.
fn start_io<T: Send + 'static>(io: impl FnOnce() -> io::Result<T> + Send + 'static) -> io::Result<mpsc::Receiver<io::Result<T>>> {
    let (tell, done) = mpsc::channel();
    std::thread::Builder::new().name("vectorcraft-cut-io".into()).spawn(move || {
        // The send may have stopped waiting, and the receiver with it.
        let _ = tell.send(io());
    })?;
    Ok(done)
}

/// The result of an operation that [`start_io`] started, or `None` when it still runs after `limit`.
fn ended_within<T>(limit: Duration, disconnected: &str, done: &mpsc::Receiver<io::Result<T>>) -> io::Result<Option<T>> {
    match done.recv_timeout(limit) {
        Ok(result) => result.map(Some),
        Err(RecvTimeoutError::Timeout) => Ok(None),
        Err(RecvTimeoutError::Disconnected) => Err(io::Error::other(disconnected.to_owned())),
    }
}

fn check_baud(baud: u32) -> io::Result<()> {
    if BAUDS.contains(&baud) { Ok(()) } else { Err(invalid("the serial speed must be from 300 to 921,600 bits per second")) }
}

/// The socket addresses `host` or `host:port` resolves to, with [`NETWORK_PORT`] when no port is
/// given. Only a name is looked up.
pub fn socket_addresses(address: &str) -> io::Result<Vec<SocketAddr>> {
    match typed_address(address)? {
        Typed::Address(address) => Ok(vec![address]),
        Typed::Name(host, port) => looked_up((host.as_str(), port).to_socket_addrs().map(Iterator::collect)),
    }
}

/// The addresses a name was `found` at, or why it has none.
fn looked_up(found: io::Result<Vec<SocketAddr>>) -> io::Result<Vec<SocketAddr>> {
    const NO_DEVICE: &str = "no device with this name was found on the network";
    match found {
        Ok(found) if found.is_empty() => Err(io::Error::new(io::ErrorKind::NotFound, NO_DEVICE)),
        Ok(found) => Ok(found),
        Err(e) => Err(io::Error::new(io::ErrorKind::NotFound, format!("{NO_DEVICE}: {e}"))),
    }
}

/// A network address as it was typed.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Typed {
    /// Four decimal numbers, and the port.
    Address(SocketAddr),
    /// A name or an IPv6 address, and the port.
    Name(String, u16),
}

/// Reads `host` or `host:port`, with spaces around either and `tcp://` before them left out. A host
/// of numbers alone is an IPv4 address and needs all four, which are decimal whatever zeros they
/// start with.
fn typed_address(address: &str) -> io::Result<Typed> {
    const WRONG: &str = "the network address is not a host or a host:port";
    let address = address.trim();
    let address = match address.split_at_checked("tcp://".len()) {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("tcp://") => rest.trim_end_matches('/').trim(),
        _ => address,
    };
    if address.is_empty() {
        return Err(invalid("no network address was given"));
    }
    let (host, port) = if let Some(rest) = address.strip_prefix('[') {
        let (host, after) = rest.split_once(']').ok_or_else(|| invalid(WRONG))?;
        match after.trim() {
            "" => (host, None),
            after => (host, Some(after.strip_prefix(':').ok_or_else(|| invalid(WRONG))?)),
        }
    } else if address.matches(':').count() > 1 {
        // An IPv6 address without brackets holds colons but no port.
        (address, None)
    } else {
        address.split_once(':').map_or((address, None), |(host, port)| (host, Some(port)))
    };
    let port = match port {
        Some(port) => port.trim().parse::<u16>().map_err(|_| invalid(WRONG))?,
        None => NETWORK_PORT,
    };
    let host = host.trim();
    let ipv6 = host.split('%').next().unwrap_or_default();
    if host.is_empty() || (host.contains(':') && ipv6.parse::<std::net::Ipv6Addr>().is_err()) {
        return Err(invalid(WRONG));
    }
    let parts: Vec<&str> = host.strip_suffix('.').unwrap_or(host).split('.').collect();
    let number = |part: &&str| match part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
        Some(digits) => digits.bytes().all(|b| b.is_ascii_hexdigit()),
        None => !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()),
    };
    if !parts.iter().all(number) {
        return Ok(Typed::Name(host.to_string(), port));
    }
    let bytes: Option<Vec<u8>> = parts.iter().map(|part| part.parse().ok().filter(|_| part.len() <= 3)).collect();
    match bytes.as_deref() {
        Some(&[a, b, c, d]) if !host.ends_with('.') => Ok(Typed::Address(SocketAddr::from(([a, b, c, d], port)))),
        _ => Err(invalid("the network address needs four numbers from 0 to 255, such as 192.168.1.20")),
    }
}

/// Resolve on a worker that owns no cutter connection. A late DNS result has no side effects.
fn open_network(limit: Duration, resolve: impl FnOnce() -> io::Result<Vec<SocketAddr>> + Send + 'static) -> io::Result<NetworkPort> {
    let deadline = Instant::now() + limit;
    let addresses = wait_for_io(limit, "resolving the network cutter address timed out", "resolving the network cutter address stopped", resolve)?;
    let busy = Connected::claim(&addresses)?;
    let stream = connect(&addresses, || deadline.saturating_duration_since(Instant::now()), TcpStream::connect_timeout)?;
    // A system that refuses the size keeps its own, and the progress runs ahead of the cutter.
    let _ = socket2::SockRef::from(&stream).set_send_buffer_size(SEND_BUFFER);
    NetworkPort::new(stream, busy)
}

/// A connection to the first address that takes one, within the deadline shared with the lookup.
fn connect<T>(
    addresses: &[SocketAddr],
    mut remaining: impl FnMut() -> Duration,
    mut dial: impl FnMut(&SocketAddr, Duration) -> io::Result<T>,
) -> io::Result<T> {
    let mut last = invalid("the network address is not a host or a host:port");
    for (index, address) in addresses.iter().enumerate() {
        // Leave time for alternate addresses when the first address silently drops connections.
        let timeout = remaining().div_f64((addresses.len() - index) as f64);
        if timeout.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "connecting to the network cutter timed out"));
        }
        match dial(address, timeout) {
            Ok(stream) => return Ok(stream),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Whether a USB device of `vendor` and `product` is listed as a cutter: any device of
/// [`USB_VENDOR`], the vendor and product ids of a machine in [`crate::MACHINES`], or the ids
/// [`crate::gcc::is_usb_cutter`] takes as a GCC cutter's. The CAMEO 5 Alpha line, Roland DG and GCC
/// have vendor ids of their own, which those makers' printers and other devices also carry, so a
/// device of those vendors counts only when its product id is listed.
pub fn is_usb_cutter(vendor: u16, product: u16) -> bool {
    vendor == USB_VENDOR || crate::MACHINES.iter().any(|m| m.usb == Some((vendor, product))) || crate::gcc::is_usb_cutter(vendor, product)
}

/// How an error asks for the cutter to be chosen by its location.
const CHOOSE_THE_CUTTER: &str = "choose the cutter to send to (reopen Cut to list a cutter connected since it opened)";

/// The cutter a USB send with no location goes to, of `cutters` (the vendor id, product id and
/// device of each connected cutter): for `machine` (a [`crate::MACHINES`] id) the cutter with the
/// machine's USB ids, and with no machine any cutter. An error when `machine` is not in the table,
/// when the table gives it no USB ids (a Graphtec CE or FC, a GCC or a generic cutter), or when no
/// cutter, or more than one, matches, so that the cutter is chosen by its location instead.
pub fn default_usb_cutter<T>(machine: Option<&str>, cutters: impl IntoIterator<Item = (u16, u16, T)>) -> io::Result<T> {
    let machine = match machine {
        Some(id) => Some(crate::machine(id).ok_or_else(|| invalid(&format!("unknown machine {id:?}")))?),
        None => None,
    };
    let mut connected = false;
    let mut matching = Vec::new();
    for (vendor, product, device) in cutters {
        connected = true;
        if machine.is_none_or(|m| m.usb == Some((vendor, product))) {
            matching.push(device);
        }
    }
    if !connected {
        return Err(io::Error::new(io::ErrorKind::NotFound, "no cutter is connected by USB"));
    }
    if let Some(m) = machine.filter(|m| m.usb.is_none()) {
        return Err(invalid(&format!("the machine list gives no USB ids for the {}: {CHOOSE_THE_CUTTER}", m.name)));
    }
    let name = machine.map_or_else(|| "the job".to_string(), |m| format!("the {}", m.name));
    let count = matching.len();
    let mut matching = matching.into_iter();
    match (matching.next(), count) {
        (Some(one), 1) => Ok(one),
        (None, _) => Err(io::Error::new(io::ErrorKind::NotFound, format!("no cutter connected by USB matches {name}: {CHOOSE_THE_CUTTER}"))),
        _ => Err(invalid(&format!("{count} cutters connected by USB match {name}: {CHOOSE_THE_CUTTER}"))),
    }
}

/// The error for a USB connection on a system this build has no USB support for.
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd")))]
fn no_usb() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "USB cutters are not available on this system: connect the cutter by serial port or network")
}

/// The USB cutters connected, of the ids [`is_usb_cutter`] takes; an error on a system this
/// build has no USB support for.
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd")))]
pub fn usb_cutters() -> io::Result<Vec<Found>> {
    Err(no_usb())
}

/// An endpoint of a USB interface, as a backend reads it from the interface's descriptor.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct UsbEndpoint {
    address: u8,
    bulk: bool,
    out: bool,
}

/// The addresses of the first bulk OUT and the first bulk IN endpoint of `endpoints`, or an error
/// when the interface lacks either.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
fn bulk_pair(endpoints: impl IntoIterator<Item = UsbEndpoint>) -> io::Result<(u8, u8)> {
    let (mut out, mut inward) = (None, None);
    for ep in endpoints.into_iter().filter(|ep| ep.bulk) {
        if ep.out {
            out = out.or(Some(ep.address));
        } else {
            inward = inward.or(Some(ep.address));
        }
    }
    match (out, inward) {
        (Some(out), Some(inward)) => Ok((out, inward)),
        _ => Err(io::Error::new(io::ErrorKind::Unsupported, "the USB device has no bulk endpoints to send a job through")),
    }
}

/// The location of a USB device, as [`Connection::Usb`] holds it: `bus-address`.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
fn usb_location(bus: impl std::fmt::Display, address: u8) -> String {
    format!("{bus}-{address}")
}

/// The USB cutters connected, of the ids [`is_usb_cutter`] takes.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub fn usb_cutters() -> io::Result<Vec<Found>> {
    let devices = nusb::list_devices().wait().map_err(io::Error::from)?;
    Ok(devices
        .filter(|d| is_usb_cutter(d.vendor_id(), d.product_id()))
        .map(|d| {
            let location = location(&d);
            let product = usb_name(d.vendor_id(), d.product_id(), d.product_string());
            let serial = usb_serial(d.vendor_id(), d.product_id(), d.serial_number());
            Found { name: format!("{product} (USB {location})"), connection: Connection::Usb { location: Some(location), machine: None }, serial }
        })
        .collect())
}

/// What tells a USB cutter from another of its model, wherever it is plugged in: its vendor and product
/// ids in hexadecimal and the serial number it `reported`. `None` when it reported none.
pub fn usb_serial(vendor: u16, product: u16, reported: Option<&str>) -> Option<String> {
    let serial = reported.map(str::trim).filter(|s| !s.is_empty())?;
    Some(format!("{vendor:04x}:{product:04x}:{serial}"))
}

/// The name a USB cutter is listed by: the product name it reports, else the name of the machine
/// with its vendor and product ids, else the ids in hexadecimal.
pub fn usb_name(vendor: u16, product: u16, reported: Option<&str>) -> String {
    if let Some(name) = reported.map(str::trim).filter(|n| !n.is_empty()) {
        return name.to_string();
    }
    match crate::MACHINES.iter().find(|m| m.usb == Some((vendor, product))) {
        Some(machine) => machine.name.to_string(),
        None => format!("{vendor:04x}:{product:04x}"),
    }
}

/// The serial ports on this computer, at `baud` and with no flow control.
pub fn serial_ports(baud: u32) -> io::Result<Vec<Found>> {
    let ports = serialport::available_ports().map_err(io::Error::from)?;
    let found = |path: String| Found { name: path.clone(), connection: Connection::Serial { path, baud, flow: Flow::None }, serial: None };
    Ok(ports.into_iter().map(|p| found(p.port_name)).collect())
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn location(d: &nusb::DeviceInfo) -> String {
    usb_location(d.bus_id(), d.device_address())
}

/// Bulk out and in on interface 0 of a USB cutter.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
struct UsbPort {
    pipes: Option<(EndpointWrite<Bulk>, EndpointRead<Bulk>)>,
    /// The bytes handed to the system that the cutter has not taken yet.
    queued: usize,
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
impl UsbPort {
    fn open(at: Option<&str>, machine: Option<&str>) -> io::Result<Self> {
        let mut cutters = nusb::list_devices().wait().map_err(io::Error::from)?.filter(|d| is_usb_cutter(d.vendor_id(), d.product_id()));
        let info = match at {
            Some(at) => {
                cutters.find(|d| location(d) == at).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no cutter is connected by USB"))?
            }
            // The device that matched is the one opened: two devices can share a location string.
            None => default_usb_cutter(machine, cutters.map(|d| (d.vendor_id(), d.product_id(), d)))?,
        };
        let device = info.open().wait().map_err(io::Error::from)?;
        // The system may have bound a printer driver to the interface.
        let interface = device.detach_and_claim_interface(0).wait().map_err(io::Error::from)?;
        let endpoints = interface.descriptor().into_iter().flat_map(|d| d.endpoints().collect::<Vec<_>>()).map(|ep| UsbEndpoint {
            address: ep.address(),
            bulk: ep.transfer_type() == TransferType::Bulk,
            out: ep.direction() == Direction::Out,
        });
        let (out, inward) = bulk_pair(endpoints)?;
        let writer = interface.endpoint::<Bulk, Out>(out).map_err(io::Error::from)?.writer(USB_BUFFER).with_write_timeout(PORT_WAIT);
        let reader = interface.endpoint::<Bulk, In>(inward).map_err(io::Error::from)?.reader(USB_BUFFER).with_read_timeout(READ_TIMEOUT);
        Ok(Self { pipes: Some((writer, reader)), queued: 0 })
    }

    fn pipes(&mut self) -> io::Result<&mut (EndpointWrite<Bulk>, EndpointRead<Bulk>)> {
        self.pipes.as_mut().ok_or_else(closed)
    }
}

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "the connection is closed")
}

/// Reads with `read` until it reads nothing. More than [`DISCARD_BYTES`] still arriving is an
/// error, so that a peer that never stops sending cannot hold the send.
fn drain(mut read: impl FnMut() -> io::Result<usize>) -> io::Result<()> {
    let mut dropped = 0usize;
    loop {
        let n = read()?;
        if n == 0 {
            return Ok(());
        }
        dropped = dropped.saturating_add(n);
        if dropped > DISCARD_BYTES {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the cutter keeps sending data that is not a status reply"));
        }
    }
}

/// A read that timed out reads nothing.
fn timed_out_is_empty(read: io::Result<usize>) -> io::Result<usize> {
    match read {
        Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => Ok(0),
        other => other,
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
impl Port for UsbPort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let (writer, _) = self.pipes.as_mut().ok_or_else(closed)?;
        if self.queued == 0 {
            // One transfer's worth, which the writer takes without waiting.
            let piece = bytes.get(..USB_BUFFER).unwrap_or(bytes);
            writer.write_all(piece)?;
            self.queued = piece.len();
        }
        match writer.flush() {
            Ok(()) => Ok(std::mem::take(&mut self.queued)),
            // The transfer goes on, and the next flush waits for it again.
            Err(e) if e.kind() == io::ErrorKind::TimedOut => Ok(0),
            Err(e) => Err(e),
        }
    }
    fn holds(&self) -> bool {
        self.queued > 0
    }
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let (_, reader) = self.pipes()?;
        timed_out_is_empty(reader.read(buf))
    }
    fn discard_input(&mut self) -> io::Result<()> {
        let (_, reader) = self.pipes()?;
        reader.set_read_timeout(Duration::ZERO);
        let mut buf = [0u8; USB_BUFFER];
        let drained = drain(|| timed_out_is_empty(reader.read(&mut buf)));
        reader.set_read_timeout(READ_TIMEOUT);
        drained
    }
    fn finish(&mut self) -> io::Result<Option<Receipt>> {
        // Each write has finished its transfer, so nothing is left to flush.
        Ok(Some(Receipt::Written))
    }
    fn close(&mut self) {
        // Dropping the writer cancels a transfer the cutter has not taken.
        self.pipes = None;
    }
}

/// The settings a serial port is opened with.
fn serial_settings(path: &str, baud: u32, flow: Flow) -> serialport::SerialPortBuilder {
    let flow = match flow {
        Flow::None => serialport::FlowControl::None,
        Flow::Software => serialport::FlowControl::Software,
        Flow::Hardware => serialport::FlowControl::Hardware,
    };
    serialport::new(path, baud).flow_control(flow).timeout(READ_TIMEOUT)
}

/// A serial port. A thread of its own opens it, writes to it and closes it, so that a port the system
/// holds up does not hold up the send.
struct SerialPort<H: SerialHandle> {
    /// The thread's work, until the port is closed.
    worker: Option<serial::Worker>,
    /// Another handle of the same port. It reads, and it drops the bytes the system holds while the
    /// thread waits for them to go out.
    second: Option<H>,
    /// Tells the thread to send no more.
    given_up: Arc<AtomicBool>,
    /// Whether the thread is at work on bytes that were not counted yet.
    held: bool,
    /// Whether the system has sent the whole job out.
    ended: bool,
    /// The port's claim, shared with the thread.
    busy: Option<Arc<InUse>>,
}

/// A handle of an open serial port.
trait SerialHandle: io::Read + io::Write + Send + 'static {
    /// The bytes written that the system still holds, 0 when it does not tell.
    fn queued(&self) -> u32;
    /// Drops the bytes written that have not been sent.
    fn discard(&self);
    /// Drops the bytes that have arrived and not been read.
    fn discard_input(&self) -> io::Result<()>;
}

impl SerialHandle for Box<dyn serialport::SerialPort> {
    fn queued(&self) -> u32 {
        // A port that is gone fails the flush that follows.
        self.bytes_to_write().unwrap_or(0)
    }
    fn discard(&self) {
        // The port is given up, and a failure changes nothing about that.
        let _ = self.clear(serialport::ClearBuffer::Output);
    }
    fn discard_input(&self) -> io::Result<()> {
        self.clear(serialport::ClearBuffer::Input).map_err(io::Error::from)
    }
}

/// The handle that the thread of a serial port writes to. It gives the system few bytes ahead of the
/// line, and drops them when the port is given up.
struct SerialLine<H: SerialHandle> {
    // The fields are dropped in this order, so the port is closed before its claim is let go.
    port: H,
    /// The most bytes the system holds.
    room: usize,
    given_up: Arc<AtomicBool>,
    _busy: Arc<InUse>,
}

impl<H: SerialHandle> io::Write for SerialLine<H> {
    /// Writes as many of `bytes` as the system has room for, without waiting for room.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.given_up.load(Ordering::SeqCst) {
            return Err(closed());
        }
        let queued = usize::try_from(self.port.queued()).unwrap_or(usize::MAX);
        match self.room.saturating_sub(queued) {
            0 => Err(io::ErrorKind::WouldBlock.into()),
            room => self.port.write(bytes.get(..room).unwrap_or(bytes)),
        }
    }

    /// Waits until the line has sent every byte, or the port is given up.
    fn flush(&mut self) -> io::Result<()> {
        // The system's own flush cannot be stopped, so it starts once the system holds nothing more.
        while self.port.queued() > 0 {
            if self.given_up.load(Ordering::SeqCst) {
                return Err(closed());
            }
            std::thread::sleep(RETRY_WAIT);
        }
        self.port.flush()
    }
}

impl<H: SerialHandle> Drop for SerialLine<H> {
    fn drop(&mut self) {
        // Closing a port can wait for the bytes it still holds.
        if self.given_up.load(Ordering::SeqCst) {
            self.port.discard();
        }
    }
}

/// The most bytes the system is given ahead of a serial line at `baud`: what the line sends in one
/// second, so that the progress follows the plotter and a cancel reaches it soon.
fn serial_room(baud: u32) -> usize {
    usize::try_from(baud / SERIAL_BITS_PER_BYTE).unwrap_or(usize::MAX).clamp(1, CHUNK_BYTES)
}

impl<H: SerialHandle> SerialPort<H> {
    /// Opens the port at `path`, which is given `room` bytes ahead of the line at most. `open` gives two
    /// handles of it. Waits at most `limit`, or until `canceled` says so.
    fn open(
        path: &str,
        room: usize,
        limit: Duration,
        canceled: &dyn Fn() -> bool,
        open: impl FnOnce() -> io::Result<(H, H)> + Send + 'static,
    ) -> io::Result<Self> {
        let given_up = Arc::new(AtomicBool::new(false));
        let (tell, opened) = mpsc::channel();
        let (claimed, stop) = (path.to_owned(), Arc::clone(&given_up));
        let worker = serial::Worker::open(path, limit, canceled, move || {
            // Held until the thread has closed the port, so a second send to a port that the system
            // still holds up is refused. Finding what the path leads to can block like the opening.
            let claim = Arc::new(InUse::claim(Path::new(&claimed))?);
            if stop.load(Ordering::SeqCst) {
                return Err(closed());
            }
            let (port, second) = open()?;
            // The send may have stopped waiting, and the receiver with it.
            let _ = tell.send((second, Arc::clone(&claim)));
            Ok(SerialLine { port, room, given_up: stop, _busy: claim })
        })
        .inspect_err(|_| given_up.store(true, Ordering::SeqCst))?;
        let (second, busy) = opened.try_recv().map_err(|_| closed())?;
        Ok(Self { worker: Some(worker), second: Some(second), given_up, held: false, ended: false, busy: Some(busy) })
    }
}

impl<H: SerialHandle> Drop for SerialPort<H> {
    fn drop(&mut self) {
        self.close();
    }
}

impl<H: SerialHandle> Port for SerialPort<H> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.held = false;
        let worker = self.worker.as_mut().ok_or_else(closed)?;
        let taken = worker.write(bytes, PORT_WAIT)?;
        if taken > 0 {
            return Ok(taken);
        }
        // Nothing was taken, or it is not known yet.
        let settled = worker.settle(Duration::ZERO)?;
        self.held = settled.is_none();
        Ok(settled.unwrap_or(0))
    }
    fn holds(&self) -> bool {
        self.held
    }
    fn settle(&mut self) -> io::Result<Option<usize>> {
        self.held = false;
        let settled = self.worker.as_mut().ok_or_else(closed)?.settle(PORT_WAIT)?;
        self.held = settled.is_none();
        Ok(settled)
    }
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        timed_out_is_empty(self.second.as_mut().ok_or_else(closed)?.read(buf))
    }
    fn discard_input(&mut self) -> io::Result<()> {
        self.second.as_ref().ok_or_else(closed)?.discard_input()
    }
    fn finish(&mut self) -> io::Result<Option<Receipt>> {
        self.ended = self.worker.as_mut().ok_or_else(closed)?.finish(PORT_WAIT)?;
        Ok(self.ended.then_some(Receipt::Written))
    }
    /// Closes the port. Bytes that the system still holds are dropped, which ends a write or a flush
    /// that waits for the plotter. A thread that the system does not let go of keeps the claim.
    fn close(&mut self) {
        let Some(mut worker) = self.worker.take() else { return };
        self.held = false;
        if !self.ended {
            self.given_up.store(true, Ordering::SeqCst);
            for _ in 0..GIVE_UP_TRIES {
                if let Some(second) = &self.second {
                    second.discard();
                }
                if matches!(worker.finish(GIVE_UP_WAIT), Ok(true)) {
                    break;
                }
            }
        }
        self.second = None;
        self.busy = None;
    }
}

/// Repeats `io`, which does not block, until it is ready or `deadline` has passed; `None` when it
/// was not ready by then. It is tried at least once.
fn ready_by<T>(deadline: Instant, mut io: impl FnMut() -> io::Result<T>) -> io::Result<Option<T>> {
    loop {
        match io() {
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
            other => return other.map(Some),
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        std::thread::sleep(left.min(RETRY_WAIT));
    }
}

/// The bytes a `read` that does not block got, 0 when none had arrived. Unlike in
/// [`timed_out_is_empty`], a timeout is an error: the system gave the connection up.
fn arrived(read: io::Result<usize>) -> io::Result<usize> {
    match read {
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(0),
        other => other,
    }
}

/// A raw socket that does not block: a write that would block has sent nothing, so it can be tried
/// again, while one that ran into a timeout of the socket may have sent a part of its bytes.
struct NetworkPort {
    stream: Option<TcpStream>,
    /// Whether this side of the connection has ended, after the last byte of the job.
    ended: bool,
    /// The bytes read and dropped since the job ended.
    dropped: usize,
    /// The cutter's addresses, taken until the port is dropped.
    _busy: Connected,
}

impl NetworkPort {
    fn new(stream: TcpStream, busy: Connected) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self { stream: Some(stream), ended: false, dropped: 0, _busy: busy })
    }
}

impl Port for NetworkPort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let stream = self.stream.as_mut().ok_or_else(closed)?;
        let mut input = [0u8; 4096];
        let taken = ready_by(Instant::now() + PORT_WAIT, || {
            let written = stream.write(bytes);
            if matches!(&written, Err(e) if e.kind() == io::ErrorKind::WouldBlock) {
                // Input left unread can keep a cutter that waits to send it from taking the job.
                arrived(stream.read(&mut input))?;
            }
            written
        })?;
        Ok(taken.unwrap_or(0))
    }
    fn peer(&self) -> Option<std::net::IpAddr> {
        self.stream.as_ref()?.peer_addr().ok().map(|address| address.ip())
    }
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let stream = self.stream.as_mut().ok_or_else(closed)?;
        Ok(ready_by(Instant::now() + READ_TIMEOUT, || stream.read(buf))?.unwrap_or(0))
    }
    fn discard_input(&mut self) -> io::Result<()> {
        let stream = self.stream.as_mut().ok_or_else(closed)?;
        let mut buf = [0u8; 512];
        drain(|| arrived(stream.read(&mut buf)))
    }
    /// Shuts down the writing side, then reads and drops what the cutter sends until it closes its
    /// side: closing a socket with unread input can cut off the end of the job. A side that the cutter
    /// closed before the end of the job tells nothing about the job.
    fn finish(&mut self) -> io::Result<Option<Receipt>> {
        let stream = self.stream.as_mut().ok_or_else(closed)?;
        let mut input = [0u8; 4096];
        if !self.ended {
            let mut open = true;
            while open && self.dropped < CLOSING_BYTES {
                let room = input.len().min(CLOSING_BYTES - self.dropped);
                match stream.read(input.get_mut(..room).unwrap_or_default()) {
                    Ok(0) => open = false,
                    Ok(n) => self.dropped += n,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    // The cutter broke the connection off after the last write.
                    Err(_) => open = false,
                }
            }
            if stream.shutdown(Shutdown::Write).is_err() || !open {
                return Ok(Some(Receipt::Unconfirmed));
            }
            self.ended = true;
        }
        let until = Instant::now() + PORT_WAIT;
        while self.dropped < CLOSING_BYTES {
            let room = input.len().min(CLOSING_BYTES - self.dropped);
            match ready_by(until, || stream.read(input.get_mut(..room).unwrap_or_default())) {
                Ok(Some(0)) => return Ok(Some(Receipt::Confirmed)),
                Ok(Some(n)) => self.dropped += n,
                Ok(None) => {}
                Err(_) => break,
            }
            if Instant::now() >= until {
                return Ok(None);
            }
        }
        Ok(Some(Receipt::Unconfirmed))
    }
    fn close(&mut self) {
        self.stream = None;
    }
}

/// A write to a file that runs on a thread of its own.
struct FileWrite {
    done: mpsc::Receiver<io::Result<()>>,
    /// The bytes it writes.
    len: usize,
    /// When it fails.
    deadline: Instant,
}

struct FilePort {
    file: Option<File>,
    /// A regular file not yet emptied: the first write empties it.
    write_over: bool,
    writing: Option<FileWrite>,
    /// How long one write may take.
    limit: Duration,
    /// The file's claim, shared with every open or write still running on it; `None` once closed.
    busy: Option<Arc<InUse>>,
}

impl FilePort {
    /// Starts writing `bytes` on a thread of its own, which keeps the file and its claim until the
    /// system returns.
    fn start(&mut self, bytes: &[u8]) -> io::Result<FileWrite> {
        let mut file = self.file.as_ref().ok_or_else(closed)?.try_clone()?;
        let write_over = std::mem::take(&mut self.write_over);
        let (bytes, len) = (bytes.to_vec(), bytes.len());
        let held = self.busy.clone();
        let done = start_io(move || {
            let _held = held;
            if write_over {
                file.set_len(0)?;
            }
            file.write_all(&bytes)
        })?;
        Ok(FileWrite { done, len, deadline: Instant::now() + self.limit })
    }
}

impl Port for FilePort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let writing = match self.writing.take() {
            Some(writing) => writing,
            None => self.start(bytes)?,
        };
        let wait = writing.deadline.saturating_duration_since(Instant::now()).min(PORT_WAIT);
        let failed = match ended_within(wait, FILE_STOPPED, &writing.done) {
            Ok(Some(())) => return Ok(writing.len),
            Ok(None) if Instant::now() < writing.deadline => {
                self.writing = Some(writing);
                return Ok(0);
            }
            Ok(None) => io::Error::new(io::ErrorKind::TimedOut, FILE_TIMED_OUT),
            Err(e) => e,
        };
        // A write still held up keeps its own copy of the file; this one is closed now.
        self.file = None;
        Err(failed)
    }
    fn holds(&self) -> bool {
        self.writing.is_some()
    }
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Ok(0)
    }
    fn answers(&self) -> bool {
        false
    }
    fn finish(&mut self) -> io::Result<Option<Receipt>> {
        self.file.as_mut().ok_or_else(closed)?.flush()?;
        Ok(Some(Receipt::Written))
    }
    fn close(&mut self) {
        // The claim covers the handle until it is closed; a write still running keeps its own share.
        self.writing = None;
        self.file = None;
        self.busy = None;
    }
}

#[cfg(test)]
mod tests;
