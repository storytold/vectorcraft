//! The ports a label job is sent through (the `device` feature, desktop only): a raw network socket
//! (port 9100 by default) and a serial port, which a Bluetooth printer that the system paired as a
//! serial port also is.

use std::io::{self, Read as _, Write as _};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs as _};
use std::ops::RangeInclusive;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::send::{FINISH_WAIT, Port};

/// The network port when an address gives none: the raw printing port.
pub const NETWORK_PORT: u16 = 9100;
/// The serial speeds taken, bits per second.
pub const BAUDS: RangeInclusive<u32> = 1200..=921_600;
/// How long resolving and connecting to a network address may take in total.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long one write waits for the printer to take data.
const WRITE_WAIT: Duration = Duration::from_millis(500);
/// The most bytes read and dropped while a network printer closes its side.
const CLOSING_BYTES: usize = 1024 * 1024;
/// How long to wait before a network connection that was not ready is tried again.
const RETRY_WAIT: Duration = Duration::from_millis(10);
/// Why a serial port does not open while it still sends the end of a job.
const STILL_DRAINING: &str = "this serial port is still sending the end of the label before. Make the printer ready so that it takes the rest, or unplug it, and then send again";
/// What to do when a network printer cannot be reached.
#[cfg(not(target_os = "macos"))]
const UNREACHABLE: &str = "Check the address and that the printer is on. It may be busy with another computer.";
#[cfg(target_os = "macos")]
const UNREACHABLE: &str = "Check the address and that the printer is on. It may be busy with another computer. If the system asks, or under System Settings > Privacy & Security > Local Network, allow VectorCraft, then send again.";

/// How a serial printer says that its buffer is full.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Flow {
    /// It does not.
    None,
    /// With the XON and XOFF characters.
    #[default]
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

/// Where a label job is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connection {
    /// A raw socket at `host` or `host:port`.
    Network { address: String },
    /// A serial port at `baud` bits per second.
    Serial { path: String, baud: u32, flow: Flow },
}

impl Connection {
    /// Opens the port.
    pub fn open(&self) -> io::Result<Box<dyn Port + Send>> {
        match self {
            Self::Network { address } => {
                let address = address.clone();
                let port = open_network(CONNECT_TIMEOUT, move || socket_addresses(&address)).map_err(|e| match e.kind() {
                    io::ErrorKind::InvalidInput => e,
                    kind => io::Error::new(kind, format!("{e}. {UNREACHABLE}")),
                })?;
                Ok(Box::new(port))
            }
            Self::Serial { path, baud, flow } => {
                if !BAUDS.contains(baud) {
                    return Err(invalid("the serial speed must be from 1,200 to 921,600 bits per second"));
                }
                let flow = match flow {
                    Flow::None => serialport::FlowControl::None,
                    Flow::Software => serialport::FlowControl::Software,
                    Flow::Hardware => serialport::FlowControl::Hardware,
                };
                if Draining::holds(path) {
                    return Err(io::Error::new(io::ErrorKind::ResourceBusy, STILL_DRAINING));
                }
                let port = serialport::new(path, *baud).flow_control(flow).timeout(WRITE_WAIT).open();
                let port = port.map_err(|e| serial_error(e.into(), std::path::Path::new("/.flatpak-info").exists()))?;
                Ok(Box::new(SerialPort { path: path.clone(), port: Some(port), flushed: None }))
            }
        }
    }
}

/// The names of the serial ports on this computer.
pub fn serial_ports() -> io::Result<Vec<String>> {
    Ok(serialport::available_ports().map_err(io::Error::from)?.into_iter().map(|p| p.port_name).collect())
}

/// The error `e` of a serial port that did not open, which inside the Flatpak also says that the
/// sandbox has no serial ports.
fn serial_error(e: io::Error, flatpak: bool) -> io::Error {
    if flatpak { io::Error::new(e.kind(), format!("{e}. Serial ports are not available in the Flatpak.")) } else { e }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.to_string())
}

/// Runs `io` on another thread, which keeps what `io` holds until the system returns, and gives
/// where its result arrives.
fn in_background<T: Send + 'static>(io: impl FnOnce() -> io::Result<T> + Send + 'static) -> io::Result<mpsc::Receiver<io::Result<T>>> {
    let (tell, done) = mpsc::channel();
    std::thread::Builder::new().name("vectorcraft-label-io".into()).spawn(move || {
        // The send may have stopped waiting, and the receiver with it.
        let _ = tell.send(io());
    })?;
    Ok(done)
}

/// The error of a thread that ended without a result.
fn stopped() -> io::Error {
    io::Error::other("the connection stopped")
}

/// Runs `io` [`in_background`] and waits for it at most `limit`; past it, the error is `timeout`.
fn bounded<T: Send + 'static>(limit: Duration, timeout: &str, io: impl FnOnce() -> io::Result<T> + Send + 'static) -> io::Result<T> {
    match in_background(io)?.recv_timeout(limit) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => Err(io::Error::new(io::ErrorKind::TimedOut, timeout.to_owned())),
        Err(RecvTimeoutError::Disconnected) => Err(stopped()),
    }
}

/// The socket addresses `host` or `host:port` resolves to, with [`NETWORK_PORT`] when no port is
/// given. An IPv6 address with a port is in brackets.
fn socket_addresses(address: &str) -> io::Result<Vec<SocketAddr>> {
    let address = address.trim();
    if address.is_empty() {
        return Err(invalid("no network address was given"));
    }
    let bare_v6 = address.matches(':').count() > 1 && !address.starts_with('[');
    let no_port = !address.contains(':') || bare_v6 || (address.starts_with('[') && address.ends_with(']'));
    let full = match (no_port, bare_v6) {
        (false, _) => address.to_string(),
        (true, true) => format!("[{address}]:{NETWORK_PORT}"),
        (true, false) => format!("{address}:{NETWORK_PORT}"),
    };
    let found: Vec<SocketAddr> = full.to_socket_addrs()?.collect();
    if found.is_empty() { Err(invalid("the network address has no printer behind it")) } else { Ok(found) }
}

/// Resolves the address and connects to the first one that answers, both within `limit`.
fn open_network(limit: Duration, resolve: impl FnOnce() -> io::Result<Vec<SocketAddr>> + Send + 'static) -> io::Result<NetworkPort> {
    let deadline = Instant::now() + limit;
    let addresses = bounded(limit, "looking up the network address took too long", resolve)?;
    let mut last = invalid("the network address has no printer behind it");
    for (index, address) in addresses.iter().enumerate() {
        // Leaves time for the other addresses when one drops connections silently.
        let wait = deadline.saturating_duration_since(Instant::now()).div_f64((addresses.len() - index) as f64);
        if wait.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "connecting took too long"));
        }
        match TcpStream::connect_timeout(address, wait) {
            Ok(stream) => {
                // A write that runs into a socket's own timeout may have sent a part of its bytes.
                // One that would block has sent none, so it can be tried again.
                stream.set_nonblocking(true)?;
                return Ok(NetworkPort { stream: Some(stream), write_wait: WRITE_WAIT, ending: false, dropped: 0 });
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "the connection is closed")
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

/// A raw socket that does not block.
struct NetworkPort {
    stream: Option<TcpStream>,
    /// How long one write waits for the printer to take data.
    write_wait: Duration,
    /// Whether the end of the job was sent.
    ending: bool,
    /// The bytes that were read and dropped since then.
    dropped: usize,
}

impl Port for NetworkPort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let stream = self.stream.as_mut().filter(|_| !self.ending).ok_or_else(closed)?;
        Ok(ready_by(Instant::now() + self.write_wait, || stream.write(bytes))?.unwrap_or(0))
    }

    /// Ends the job, and waits for the printer to close its side, which it does once it has read the
    /// job. What the printer sends is read and dropped: closing a socket with unread input can cut
    /// off the end of the job. A printer that had closed its side before the job ended has not
    /// confirmed it.
    fn finish(&mut self) -> io::Result<Option<bool>> {
        let Some(stream) = self.stream.as_mut() else { return Ok(Some(false)) };
        if !self.ending {
            self.ending = true;
            let closed_early = drain(stream, &mut self.dropped).unwrap_or(true);
            match stream.shutdown(Shutdown::Write) {
                Err(e) if e.kind() == io::ErrorKind::NotConnected => return Ok(Some(false)),
                other => other?,
            }
            if closed_early {
                return Ok(Some(false));
            }
        }
        let deadline = Instant::now() + FINISH_WAIT;
        let mut input = [0u8; 1024];
        // A failed read and the limit are no errors: the whole job has been written by then, and only
        // the printer's word for it is missing.
        while self.dropped < CLOSING_BYTES {
            match ready_by(deadline, || stream.read(&mut input)) {
                Ok(Some(0)) => return Ok(Some(true)),
                Ok(Some(n)) => self.dropped += n,
                Ok(None) => return Ok(None),
                Err(_) => break,
            }
        }
        Ok(Some(false))
    }
}

/// Reads what has arrived on `input`, which does not block, and adds its bytes to `dropped`, up to
/// [`CLOSING_BYTES`]. Returns whether the other side has closed.
fn drain(input: &mut impl io::Read, dropped: &mut usize) -> io::Result<bool> {
    let mut piece = [0u8; 1024];
    while *dropped < CLOSING_BYTES {
        match input.read(&mut piece) {
            Ok(0) => return Ok(true),
            Ok(n) => *dropped += n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(false)
}

struct SerialPort {
    path: String,
    port: Option<Box<dyn serialport::SerialPort>>,
    /// The end of sending out what the port holds queued, once the job has ended.
    flushed: Option<mpsc::Receiver<io::Result<()>>>,
}

impl Port for SerialPort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self.port.as_mut().ok_or_else(closed)?.write(bytes) {
            // The port's wait ended before it took any byte.
            Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => Ok(0),
            other => other,
        }
    }

    /// Sends out what the port holds queued, on another thread, since the system can wait there
    /// without an end. The thread keeps the port until then, also when the wait is given up, and lets
    /// go of it before it gives the result.
    fn finish(&mut self) -> io::Result<Option<bool>> {
        if let Some(mut port) = self.port.take() {
            let draining = Draining::new(&self.path);
            self.flushed = Some(in_background(move || {
                let result = port.flush();
                drop(port);
                drop(draining);
                result
            })?);
        }
        let Some(flushed) = &self.flushed else { return Ok(Some(false)) };
        match flushed.recv_timeout(FINISH_WAIT) {
            Ok(result) => result.map(|()| Some(true)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(stopped()),
        }
    }
}

/// The serial ports that still send out the end of a job, also when nobody waits for it any more.
static DRAINING: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Keeps a serial port in [`DRAINING`].
struct Draining(String);

impl Draining {
    fn new(path: &str) -> Self {
        DRAINING.lock().unwrap_or_else(PoisonError::into_inner).push(path.to_owned());
        Self(path.to_owned())
    }

    /// Whether the port `path` is still sending.
    fn holds(path: &str) -> bool {
        DRAINING.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|p| p == path)
    }
}

impl Drop for Draining {
    fn drop(&mut self) {
        let mut draining = DRAINING.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = draining.iter().position(|p| *p == self.0) {
            draining.swap_remove(at);
        }
    }
}

#[cfg(test)]
mod tests;
