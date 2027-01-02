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
use std::sync::atomic::{AtomicU64, Ordering};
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

use crate::send::Port;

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
/// How long a write, or opening a file or device, may take before it fails.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long resolving and connecting to a network address may take in total.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// The USB transfer size.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
const USB_BUFFER: usize = 4096;
/// The most bits a serial port sends per byte: a start bit, 8 data bits, a parity bit and 2 stop
/// bits.
const SERIAL_BITS_PER_BYTE: u64 = 12;
/// The most unread input dropped before a status query.
const DISCARD_BYTES: usize = 64 * 1024;

/// Where a cut job is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connection {
    /// A USB cutter: the one at `location` (`bus-address`, as [`usb_cutters`] lists it), or, with no
    /// location, the one connected cutter that [`default_usb_cutter`] picks for `machine` (a
    /// [`crate::MACHINES`] id).
    Usb { location: Option<String>, machine: Option<String> },
    /// A serial port at `baud` bits per second.
    Serial { path: String, baud: u32 },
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
}

impl Connection {
    /// Opens the port.
    pub fn open(&self) -> io::Result<Box<dyn Port + Send>> {
        match self {
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
            Self::Usb { location, machine } => Ok(Box::new(UsbPort::open(location.as_deref(), machine.as_deref())?)),
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd")))]
            Self::Usb { .. } => Err(no_usb()),
            Self::Serial { path, baud } => {
                check_baud(*baud)?;
                // Held until the port and every drain it started have ended: a drain that timed
                // out keeps the port sending, so a second send to it is refused until it ends.
                let busy = Arc::new(InUse::claim(Path::new(path))?);
                let port = serialport::new(path, *baud).timeout(READ_TIMEOUT).open().map_err(io::Error::from)?;
                Ok(Box::new(SerialPort { port: Some(port), baud: *baud, busy: Some(busy) }))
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
                Ok(Box::new(FilePort { file: Some(file), write_over, busy: Some(busy) }))
            }
        }
    }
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
    wait_for_io(limit, "the file or device did not take the job in time", "writing to the file or device stopped", io)
}

/// Waits at most `limit`. The worker retains the resources passed to `io` until the OS returns.
fn wait_for_io<T: Send + 'static>(
    limit: Duration,
    timeout: &str,
    disconnected: &str,
    io: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let (tell, done) = mpsc::channel();
    std::thread::Builder::new().name("vectorcraft-cut-io".into()).spawn(move || {
        // The send may have stopped waiting, and the receiver with it.
        let _ = tell.send(io());
    })?;
    match done.recv_timeout(limit) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => Err(io::Error::new(io::ErrorKind::TimedOut, timeout.to_owned())),
        Err(RecvTimeoutError::Disconnected) => Err(io::Error::other(disconnected.to_owned())),
    }
}

fn check_baud(baud: u32) -> io::Result<()> {
    if BAUDS.contains(&baud) { Ok(()) } else { Err(invalid("the serial speed must be from 300 to 921,600 bits per second")) }
}

/// The socket addresses `host` or `host:port` resolves to, with [`NETWORK_PORT`] when no port is
/// given.
pub fn socket_addresses(address: &str) -> io::Result<Vec<SocketAddr>> {
    let address = address.trim();
    if address.is_empty() {
        return Err(invalid("no network address was given"));
    }
    let resolve = |a: &str| a.to_socket_addrs().map(Iterator::collect::<Vec<_>>).unwrap_or_default();
    // An IPv6 address without brackets holds colons but no port, and one in brackets with nothing
    // after them has no port either.
    let bracketed_alone = address.starts_with('[') && address.ends_with(']');
    let bare = !address.contains(':') || (address.matches(':').count() > 1 && !address.starts_with('[')) || bracketed_alone;
    let found = if bare { resolve(&format!("{}:{NETWORK_PORT}", bracketed(address))) } else { resolve(address) };
    if found.is_empty() { Err(invalid("the network address is not a host or a host:port")) } else { Ok(found) }
}

/// Resolve on a worker that owns no cutter connection. A late DNS result has no side effects.
fn open_network(limit: Duration, resolve: impl FnOnce() -> io::Result<Vec<SocketAddr>> + Send + 'static) -> io::Result<NetworkPort> {
    let deadline = Instant::now() + limit;
    let addresses = wait_for_io(limit, "resolving the network cutter address timed out", "resolving the network cutter address stopped", resolve)?;
    let busy = Connected::claim(&addresses)?;
    let stream = connect(&addresses, || deadline.saturating_duration_since(Instant::now()), TcpStream::connect_timeout)?;
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    Ok(NetworkPort { stream: Some(stream), _busy: busy })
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

fn bracketed(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() }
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
            Found { name: format!("{product} (USB {location})"), connection: Connection::Usb { location: Some(location), machine: None } }
        })
        .collect())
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

/// The serial ports on this computer, at `baud`.
pub fn serial_ports(baud: u32) -> io::Result<Vec<Found>> {
    let ports = serialport::available_ports().map_err(io::Error::from)?;
    Ok(ports.into_iter().map(|p| Found { name: p.port_name.clone(), connection: Connection::Serial { path: p.port_name, baud } }).collect())
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn location(d: &nusb::DeviceInfo) -> String {
    usb_location(d.bus_id(), d.device_address())
}

/// Bulk out and in on interface 0 of a USB cutter.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
struct UsbPort {
    pipes: Option<(EndpointWrite<Bulk>, EndpointRead<Bulk>)>,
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
        let writer = interface.endpoint::<Bulk, Out>(out).map_err(io::Error::from)?.writer(USB_BUFFER).with_write_timeout(WRITE_TIMEOUT);
        let reader = interface.endpoint::<Bulk, In>(inward).map_err(io::Error::from)?.reader(USB_BUFFER).with_read_timeout(READ_TIMEOUT);
        Ok(Self { pipes: Some((writer, reader)) })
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
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        let (writer, _) = self.pipes()?;
        writer.write_all(bytes)?;
        writer.flush()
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
    fn close(&mut self) -> io::Result<()> {
        let Some((mut writer, reader)) = self.pipes.take() else { return Ok(()) };
        let flushed = writer.flush();
        drop((writer, reader));
        flushed
    }
}

struct SerialPort {
    port: Option<Box<dyn serialport::SerialPort>>,
    /// The speed, bits per second.
    baud: u32,
    /// The port's claim, shared with a drain still running on it; `None` once closed.
    busy: Option<Arc<InUse>>,
}

impl SerialPort {
    /// Waits up to `limit` for the port to send its queued bytes. The drain takes the port and
    /// returns it on success. Dropping a cloned port would release exclusive access on Linux.
    /// After a timeout, the drain keeps the port and its claim until the system returns.
    fn drain(&mut self, limit: Duration) -> io::Result<()> {
        let mut port = self.port.take().ok_or_else(closed)?;
        let held = self.busy.clone();
        let drained = bounded(limit, move || {
            let flushed = port.flush();
            Ok((port, flushed, held))
        });
        match drained {
            Ok((port, Ok(()), _)) => {
                self.port = Some(port);
                Ok(())
            }
            Ok((port, Err(e), _held)) => {
                drop(port);
                self.busy = None;
                Err(e)
            }
            Err(e) => {
                self.busy = None;
                Err(e)
            }
        }
    }
}

impl Port for SerialPort {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        let port = self.port.as_mut().ok_or_else(closed)?;
        port.write_all(bytes)?;
        self.drain(drain_limit(bytes.len(), self.baud))
    }
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let port = self.port.as_mut().ok_or_else(closed)?;
        timed_out_is_empty(port.read(buf))
    }
    fn discard_input(&mut self) -> io::Result<()> {
        self.port.as_mut().ok_or_else(closed)?.clear(serialport::ClearBuffer::Input).map_err(io::Error::from)
    }
    fn close(&mut self) -> io::Result<()> {
        if self.port.is_none() {
            return Ok(());
        }
        let drained = self.drain(WRITE_TIMEOUT);
        // The port is closed before its claim is let go.
        self.port = None;
        self.busy = None;
        drained
    }
}

/// How long a serial port at `baud` may take to send `bytes` it holds queued: [`WRITE_TIMEOUT`]
/// beyond the time the bytes take on the line, so that a slow speed does not fail a port that is
/// still sending.
fn drain_limit(bytes: usize, baud: u32) -> Duration {
    let bits = u64::try_from(bytes).unwrap_or(u64::MAX).saturating_mul(SERIAL_BITS_PER_BYTE);
    let on_line = Duration::from_millis(bits.saturating_mul(1000).div_ceil(u64::from(baud.max(1))));
    WRITE_TIMEOUT.saturating_add(on_line)
}

struct NetworkPort {
    stream: Option<TcpStream>,
    /// The cutter's addresses, taken until the port is dropped.
    _busy: Connected,
}

impl Port for NetworkPort {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.as_mut().ok_or_else(closed)?.write_all(bytes)
    }
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let stream = self.stream.as_mut().ok_or_else(closed)?;
        timed_out_is_empty(stream.read(buf))
    }
    fn discard_input(&mut self) -> io::Result<()> {
        let stream = self.stream.as_mut().ok_or_else(closed)?;
        stream.set_nonblocking(true)?;
        let mut buf = [0u8; 512];
        let drained = drain(|| timed_out_is_empty(stream.read(&mut buf)));
        let blocking = stream.set_nonblocking(false);
        drained.and(blocking)
    }
    fn close(&mut self) -> io::Result<()> {
        let Some(stream) = self.stream.take() else { return Ok(()) };
        match stream.shutdown(Shutdown::Both) {
            Err(e) if e.kind() == io::ErrorKind::NotConnected => Ok(()),
            other => other,
        }
    }
}

struct FilePort {
    file: Option<File>,
    /// A regular file not yet emptied: the first write empties it.
    write_over: bool,
    /// The file's claim, shared with every open or write still running on it; `None` once closed.
    busy: Option<Arc<InUse>>,
}

impl Port for FilePort {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut file = self.file.as_ref().ok_or_else(closed)?.try_clone()?;
        let write_over = std::mem::take(&mut self.write_over);
        let bytes = bytes.to_vec();
        let held = self.busy.clone();
        let written = bounded(WRITE_TIMEOUT, move || {
            let _held = held;
            if write_over {
                file.set_len(0)?;
            }
            file.write_all(&bytes)
        });
        if written.is_err() {
            // A write still held up keeps its own copy of the file; this one is closed now.
            self.file = None;
        }
        written
    }
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Ok(0)
    }
    fn answers(&self) -> bool {
        false
    }
    fn close(&mut self) -> io::Result<()> {
        // The claim covers the handle until it is closed; a write still running keeps its own share.
        let flushed = self.file.take().map_or(Ok(()), |mut file| file.flush());
        self.busy = None;
        flushed
    }
}

#[cfg(test)]
mod tests;
