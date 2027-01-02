//! USB cutters on FreeBSD, where nusb has no backend: through the libusb in FreeBSD's base system
//! (<https://man.freebsd.org/cgi/man.cgi?query=libusb&sektion=3>), by way of the rusb crate
//! (<https://docs.rs/rusb/0.9.4/rusb/>). The devices listed, the interface claimed and the
//! endpoints taken are the ones the nusb backend in `device.rs` uses.

use std::io;
use std::time::Duration;

use rusb::{Direction, GlobalContext, TransferType};

use super::{
    Connection, Found, READ_TIMEOUT, USB_BUFFER, UsbEndpoint, bulk_pair, closed, default_usb_cutter, drain, is_usb_cutter, timed_out_is_empty,
    usb_location, usb_name, usb_serial,
};
use crate::send::{PORT_WAIT, Port, Receipt};

/// How long each read waits while unread input is dropped. libusb waits without end for a timeout
/// of 0, so the shortest wait it takes is 1 ms.
const DISCARD_WAIT: Duration = Duration::from_millis(1);

/// The USB cutters connected, of the ids [`is_usb_cutter`] takes.
pub fn usb_cutters() -> io::Result<Vec<Found>> {
    let mut found = Vec::new();
    for device in rusb::devices().map_err(usb_error)?.iter() {
        let Ok(d) = device.device_descriptor() else { continue };
        if !is_usb_cutter(d.vendor_id(), d.product_id()) {
            continue;
        }
        let location = usb_location(device.bus_number(), device.address());
        // The product name and the serial number are read from the device, which a user without access
        // to it cannot open.
        let handle = device.open().ok();
        let reported = handle.as_ref().and_then(|h| h.read_product_string_ascii(&d).ok());
        let product = usb_name(d.vendor_id(), d.product_id(), reported.as_deref());
        let number = handle.as_ref().and_then(|h| h.read_serial_number_string_ascii(&d).ok());
        found.push(Found {
            name: format!("{product} (USB {location})"),
            connection: Connection::Usb { location: Some(location), machine: None },
            serial: usb_serial(d.vendor_id(), d.product_id(), number.as_deref()),
        });
    }
    Ok(found)
}

/// Bulk out and in on interface 0 of a USB cutter.
pub(super) struct UsbPort {
    /// The open device with interface 0 claimed; `None` once closed. Dropping it releases the
    /// interface. On FreeBSD releases whose libusb cannot reattach a driver, a printer driver that
    /// `open` detached stays detached until the cutter is reconnected.
    handle: Option<rusb::DeviceHandle<GlobalContext>>,
    out: u8,
    inward: u8,
    /// Bytes read from the device and not yet returned by [`Port::read`].
    pending: Vec<u8>,
}

impl UsbPort {
    pub(super) fn open(at: Option<&str>, machine: Option<&str>) -> io::Result<Self> {
        let devices = rusb::devices().map_err(usb_error)?;
        let cutters: Vec<_> = devices
            .iter()
            .filter_map(|d| {
                let desc = d.device_descriptor().ok()?;
                is_usb_cutter(desc.vendor_id(), desc.product_id()).then(|| (desc.vendor_id(), desc.product_id(), d))
            })
            .collect();
        let device = match at {
            Some(at) => cutters
                .into_iter()
                .map(|(_, _, d)| d)
                .find(|d| usb_location(d.bus_number(), d.address()) == at)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no cutter is connected by USB"))?,
            // The device that matched is the one opened.
            None => default_usb_cutter(machine, cutters)?,
        };
        let config = device.active_config_descriptor().map_err(usb_error)?;
        let mut endpoints = Vec::new();
        if let Some(setting) = config.interfaces().find(|i| i.number() == 0).and_then(|i| i.descriptors().next()) {
            endpoints.extend(setting.endpoint_descriptors().map(|ep| UsbEndpoint {
                address: ep.address(),
                bulk: ep.transfer_type() == TransferType::Bulk,
                out: ep.direction() == Direction::Out,
            }));
        }
        let (out, inward) = bulk_pair(endpoints)?;
        let handle = device.open().map_err(usb_error)?;
        // The system may have bound a printer driver to the interface.
        if detach_first(handle.kernel_driver_active(0))? {
            match handle.set_auto_detach_kernel_driver(true) {
                Ok(()) | Err(rusb::Error::NotSupported) => {}
                Err(e) => return Err(usb_error(e)),
            }
        }
        handle.claim_interface(0).map_err(usb_error)?;
        Ok(Self { handle: Some(handle), out, inward, pending: Vec::new() })
    }

    fn handle(&self) -> io::Result<&rusb::DeviceHandle<GlobalContext>> {
        self.handle.as_ref().ok_or_else(closed)
    }
}

impl Port for UsbPort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let piece = bytes.get(..USB_BUFFER).unwrap_or(bytes);
        match self.handle()?.write_bulk(self.out, piece, PORT_WAIT) {
            // An error means that no byte was written (rusb 0.9.4, `DeviceHandle::write_bulk`).
            Err(rusb::Error::Timeout | rusb::Error::Interrupted) => Ok(0),
            other => other.map_err(usb_error),
        }
    }
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.pending.is_empty() {
            // A whole transfer is read, since a reply longer than `buf` would fail the read.
            let mut chunk = [0u8; USB_BUFFER];
            let n = timed_out_is_empty(self.handle()?.read_bulk(self.inward, &mut chunk, READ_TIMEOUT).map_err(usb_error))?;
            self.pending.extend_from_slice(&chunk[..n]);
        }
        let n = buf.len().min(self.pending.len());
        buf[..n].copy_from_slice(&self.pending[..n]);
        self.pending.drain(..n);
        Ok(n)
    }
    fn discard_input(&mut self) -> io::Result<()> {
        self.pending.clear();
        let handle = self.handle()?;
        let mut chunk = [0u8; USB_BUFFER];
        drain(|| timed_out_is_empty(handle.read_bulk(self.inward, &mut chunk, DISCARD_WAIT).map_err(usb_error)))
    }
    fn finish(&mut self) -> io::Result<Option<Receipt>> {
        // Each write has ended its transfer before it returned, so nothing is left to flush.
        Ok(Some(Receipt::Written))
    }
    fn close(&mut self) {
        self.handle = None;
        self.pending.clear();
    }
}

/// Whether the claim of interface 0 detaches its kernel driver first, from libusb's answer to
/// whether a driver is bound to it. On FreeBSD a detach needs driver privileges even when no driver
/// is bound, so a user with read and write access to the device but without those privileges
/// could not claim an interface that has no driver.
fn detach_first(active: rusb::Result<bool>) -> io::Result<bool> {
    match active {
        Ok(active) => Ok(active),
        Err(rusb::Error::NotSupported) => Ok(false),
        Err(e) => Err(usb_error(e)),
    }
}

/// The I/O error for a libusb error.
fn usb_error(e: rusb::Error) -> io::Error {
    let kind = match e {
        rusb::Error::Timeout => io::ErrorKind::TimedOut,
        rusb::Error::Access => io::ErrorKind::PermissionDenied,
        rusb::Error::NoDevice | rusb::Error::NotFound => io::ErrorKind::NotFound,
        rusb::Error::Busy => io::ErrorKind::ResourceBusy,
        rusb::Error::NotSupported => io::ErrorKind::Unsupported,
        rusb::Error::InvalidParam => io::ErrorKind::InvalidInput,
        rusb::Error::Interrupted => io::ErrorKind::Interrupted,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, format!("USB: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kernel_driver_is_detached_only_when_one_is_bound() {
        assert!(detach_first(Ok(true)).unwrap());
        assert!(!detach_first(Ok(false)).unwrap());
        assert!(!detach_first(Err(rusb::Error::NotSupported)).unwrap());
        assert_eq!(detach_first(Err(rusb::Error::NoDevice)).unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}
