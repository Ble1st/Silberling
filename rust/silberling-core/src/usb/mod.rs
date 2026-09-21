//! USB access below the SCSI layer. Android gives us no block device, only the usbfs file
//! descriptor behind `UsbDeviceConnection` (Kotlin opens the device, claims the Bulk-Only
//! interface and hands the fd down). [usbdevfs] turns that fd into the [UsbIo] primitives,
//! [bot] builds USB Mass Storage Bulk-Only Transport on top of them.
//!
//! [UsbIo] is a trait so the BOT state machine can be unit-tested on the host against a
//! scripted fake device.

pub mod bot;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub mod usbdevfs;

use std::fmt;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbError {
    /// EPIPE: the endpoint answered with STALL.
    Stall,
    /// ETIMEDOUT: the kernel cancelled the URB after our timeout.
    Timeout,
    /// ENODEV/ESHUTDOWN/ENOENT: the device is gone (unplugged, or power dropped).
    Disconnected,
    /// EOVERFLOW: the device sent more than we asked for (babble).
    Overflow,
    /// EPROTO/EILSEQ: bit-stuffing/CRC/protocol error on the wire (cable, power, hub).
    Protocol(i32),
    Os(i32),
}

impl UsbError {
    pub fn from_errno(errno: i32) -> Self {
        match errno {
            libc::EPIPE => UsbError::Stall,
            libc::ETIMEDOUT => UsbError::Timeout,
            libc::ENODEV | libc::ESHUTDOWN | libc::ENOENT => UsbError::Disconnected,
            libc::EOVERFLOW => UsbError::Overflow,
            libc::EPROTO | libc::EILSEQ => UsbError::Protocol(errno),
            other => UsbError::Os(other),
        }
    }
}

impl fmt::Display for UsbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UsbError::Stall => write!(f, "STALL (EPIPE)"),
            UsbError::Timeout => write!(f, "Zeitüberschreitung (ETIMEDOUT)"),
            UsbError::Disconnected => write!(f, "Gerät getrennt (ENODEV)"),
            UsbError::Overflow => write!(f, "Daten-Überlauf/Babble (EOVERFLOW)"),
            UsbError::Protocol(e) => write!(f, "USB-Protokollfehler errno={e} ({})", errno_text(*e)),
            UsbError::Os(e) => write!(f, "errno={e} ({})", errno_text(*e)),
        }
    }
}

pub fn errno_text(errno: i32) -> String {
    std::io::Error::from_raw_os_error(errno).to_string()
}

/// The raw USB operations the BOT layer needs. Endpoint addresses carry the direction bit
/// (0x80 = IN) exactly as in the endpoint descriptor.
pub trait UsbIo: Send {
    fn bulk_out(&self, endpoint: u8, data: &[u8], timeout: Duration) -> Result<usize, UsbError>;
    fn bulk_in(&self, endpoint: u8, buf: &mut [u8], timeout: Duration) -> Result<usize, UsbError>;
    /// CLEAR_FEATURE(ENDPOINT_HALT) plus host-side data-toggle reset.
    fn clear_halt(&self, endpoint: u8) -> Result<(), UsbError>;
    /// Control transfer on endpoint 0; direction comes from bit 7 of `request_type`.
    fn control(&self, request_type: u8, request: u8, value: u16, index: u16, data: &mut [u8], timeout: Duration) -> Result<usize, UsbError>;
    /// USB port reset (re-enumeration without unplugging). Last resort.
    fn reset_port(&self) -> Result<(), UsbError>;
    /// Takes `interface` back after a port reset: the kernel rebinds its own driver
    /// (usb-storage) there and our claim is gone (first device test: every transfer → EBUSY).
    /// Returns a description of what was done, for the log and the action report.
    fn reclaim_interface(&self, interface: u8) -> Result<String, UsbError>;
    /// One-line description for the log (fd, speed, kernel capabilities).
    fn describe(&self) -> String;
}
