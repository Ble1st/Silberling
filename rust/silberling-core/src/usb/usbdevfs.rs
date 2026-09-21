//! [UsbIo] on a Linux usbfs file descriptor (the one behind Android's
//! `UsbDeviceConnection.getFileDescriptor()`), via the `USBDEVFS_*` ioctls from
//! `<linux/usbdevice_fs.h>` — the same ioctls Android's own libusbhost and libaums' native
//! helper issue on that fd.
//!
//! We `dup` the fd: our copy stays valid even if Kotlin closes the connection first, so a
//! late ioctl can never hit an unrelated, recycled fd number. Interface claims live on the
//! shared open file description, so the claim Kotlin made covers our copy too.

use std::ffi::c_void;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

use log::{debug, info, trace, warn};

use super::{UsbError, UsbIo};

#[repr(C)]
struct BulkTransfer {
    ep: u32,
    len: u32,
    timeout: u32,
    data: *mut c_void,
}

#[repr(C)]
struct CtrlTransfer {
    request_type: u8,
    request: u8,
    value: u16,
    index: u16,
    length: u16,
    timeout: u32,
    data: *mut c_void,
}

const MAX_DRIVER_NAME: usize = 255;

#[repr(C)]
struct GetDriver {
    interface: u32,
    driver: [u8; MAX_DRIVER_NAME + 1],
}

#[repr(C)]
struct DisconnectClaim {
    interface: u32,
    flags: u32,
    driver: [u8; MAX_DRIVER_NAME + 1],
}

/// `struct usbdevfs_ioctl`: runs `ioctl_code` against the driver bound to interface `ifno`.
#[repr(C)]
struct IfIoctl {
    ifno: i32,
    ioctl_code: i32,
    data: *mut c_void,
}

const IOC_NONE: u32 = 0;
const IOC_WRITE: u32 = 1;
const IOC_READ: u32 = 2;

const fn ioc(dir: u32, nr: u32, size: usize) -> u32 {
    (dir << 30) | ((size as u32) << 16) | ((b'U' as u32) << 8) | nr
}

const USBDEVFS_CONTROL: u32 = ioc(IOC_READ | IOC_WRITE, 0, size_of::<CtrlTransfer>());
const USBDEVFS_BULK: u32 = ioc(IOC_READ | IOC_WRITE, 2, size_of::<BulkTransfer>());
const USBDEVFS_RESET: u32 = ioc(IOC_NONE, 20, 0);
const USBDEVFS_CLEAR_HALT: u32 = ioc(IOC_READ, 21, size_of::<u32>());
const USBDEVFS_GETDRIVER: u32 = ioc(IOC_WRITE, 8, size_of::<GetDriver>());
const USBDEVFS_CLAIMINTERFACE: u32 = ioc(IOC_READ, 15, size_of::<u32>());
const USBDEVFS_IOCTL: u32 = ioc(IOC_READ | IOC_WRITE, 18, size_of::<IfIoctl>());
const USBDEVFS_DISCONNECT: u32 = ioc(IOC_NONE, 22, 0);
const USBDEVFS_DISCONNECT_CLAIM: u32 = ioc(IOC_READ, 27, size_of::<DisconnectClaim>());
const USBDEVFS_GET_CAPABILITIES: u32 = ioc(IOC_READ, 26, size_of::<u32>());
const USBDEVFS_GET_SPEED: u32 = ioc(IOC_NONE, 31, 0);

pub struct UsbDevFs {
    fd: OwnedFd,
    original_fd: RawFd,
}

impl UsbDevFs {
    /// Duplicates `fd`; the caller keeps ownership of the original.
    pub fn from_borrowed_fd(fd: RawFd) -> std::io::Result<Self> {
        let dup = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
        if dup < 0 {
            let err = std::io::Error::last_os_error();
            warn!("dup(fd={fd}) fehlgeschlagen: {err}");
            return Err(err);
        }
        debug!("usbfs-fd {fd} dupliziert → {dup}");
        Ok(UsbDevFs { fd: unsafe { OwnedFd::from_raw_fd(dup) }, original_fd: fd })
    }

    fn ioctl(&self, name: &str, request: u32, arg: *mut c_void) -> Result<i32, UsbError> {
        loop {
            let ret = unsafe { libc::ioctl(self.fd.as_raw_fd(), request as _, arg) };
            if ret >= 0 {
                return Ok(ret);
            }
            let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            if errno == libc::EINTR {
                trace!("{name}: EINTR, wiederhole");
                continue;
            }
            return Err(UsbError::from_errno(errno));
        }
    }

    fn bulk(&self, endpoint: u8, ptr: *mut c_void, len: usize, timeout: Duration) -> Result<usize, UsbError> {
        let mut xfer = BulkTransfer { ep: endpoint as u32, len: len as u32, timeout: timeout_ms(timeout), data: ptr };
        let started = Instant::now();
        let result = self.ioctl("USBDEVFS_BULK", USBDEVFS_BULK, (&mut xfer as *mut BulkTransfer).cast());
        let elapsed = started.elapsed();
        match result {
            Ok(n) => {
                trace!("USBDEVFS_BULK ep=0x{endpoint:02X} len={len} → {n} Bytes in {:.3} ms", ms(elapsed));
                Ok(n as usize)
            }
            Err(e) => {
                debug!("USBDEVFS_BULK ep=0x{endpoint:02X} len={len} timeout={} ms → {e} nach {:.3} ms", xfer.timeout, ms(elapsed));
                Err(e)
            }
        }
    }

    /// Name of the kernel driver bound to `interface` ("usbfs" = a usbfs claim, e.g. ours).
    fn bound_driver(&self, interface: u8) -> String {
        let mut gd = GetDriver { interface: interface as u32, driver: [0; MAX_DRIVER_NAME + 1] };
        match self.ioctl("USBDEVFS_GETDRIVER", USBDEVFS_GETDRIVER, (&mut gd as *mut GetDriver).cast()) {
            Ok(_) => {
                let end = gd.driver.iter().position(|&b| b == 0).unwrap_or(gd.driver.len());
                String::from_utf8_lossy(&gd.driver[..end]).into_owned()
            }
            Err(UsbError::Os(e)) if e == libc::ENODATA => "keinen Treiber".into(),
            Err(e) => format!("? ({e})"),
        }
    }

    /// Kernel speed enum (`enum usb_device_speed`) as text.
    pub fn speed(&self) -> String {
        match self.ioctl("USBDEVFS_GET_SPEED", USBDEVFS_GET_SPEED, std::ptr::null_mut()) {
            Ok(0) => "unbekannt".into(),
            Ok(1) => "Low Speed (1,5 Mbit/s)".into(),
            Ok(2) => "Full Speed (12 Mbit/s)".into(),
            Ok(3) => "High Speed (480 Mbit/s)".into(),
            Ok(4) => "Wireless".into(),
            Ok(5) => "SuperSpeed (5 Gbit/s)".into(),
            Ok(6) => "SuperSpeed+ (10 Gbit/s)".into(),
            Ok(n) => format!("Code {n}"),
            Err(e) => format!("nicht abfragbar: {e}"),
        }
    }

    pub fn capabilities(&self) -> String {
        let mut caps: u32 = 0;
        match self.ioctl("USBDEVFS_GET_CAPABILITIES", USBDEVFS_GET_CAPABILITIES, (&mut caps as *mut u32).cast()) {
            Ok(_) => {
                const NAMES: [(u32, &str); 8] = [
                    (0x01, "ZERO_PACKET"),
                    (0x02, "BULK_CONTINUATION"),
                    (0x04, "NO_PACKET_SIZE_LIM"),
                    (0x08, "BULK_SCATTER_GATHER"),
                    (0x10, "REAP_AFTER_DISCONNECT"),
                    (0x20, "MMAP"),
                    (0x40, "DROP_PRIVILEGES"),
                    (0x80, "CONNINFO_EX"),
                ];
                let names: Vec<&str> = NAMES.iter().filter(|(bit, _)| caps & bit != 0).map(|(_, n)| *n).collect();
                format!("0x{caps:X} [{}]", names.join(", "))
            }
            Err(e) => format!("nicht abfragbar: {e}"),
        }
    }
}

impl UsbIo for UsbDevFs {
    fn bulk_out(&self, endpoint: u8, data: &[u8], timeout: Duration) -> Result<usize, UsbError> {
        // The kernel only reads from the buffer for OUT endpoints.
        self.bulk(endpoint, data.as_ptr() as *mut c_void, data.len(), timeout)
    }

    fn bulk_in(&self, endpoint: u8, buf: &mut [u8], timeout: Duration) -> Result<usize, UsbError> {
        self.bulk(endpoint, buf.as_mut_ptr().cast(), buf.len(), timeout)
    }

    fn clear_halt(&self, endpoint: u8) -> Result<(), UsbError> {
        let mut ep = endpoint as u32;
        let result = self.ioctl("USBDEVFS_CLEAR_HALT", USBDEVFS_CLEAR_HALT, (&mut ep as *mut u32).cast()).map(|_| ());
        debug!("USBDEVFS_CLEAR_HALT ep=0x{endpoint:02X} → {result:?}");
        result
    }

    fn control(&self, request_type: u8, request: u8, value: u16, index: u16, data: &mut [u8], timeout: Duration) -> Result<usize, UsbError> {
        let mut xfer = CtrlTransfer {
            request_type,
            request,
            value,
            index,
            length: data.len() as u16,
            timeout: timeout_ms(timeout),
            data: if data.is_empty() { std::ptr::null_mut() } else { data.as_mut_ptr().cast() },
        };
        let started = Instant::now();
        let result = self.ioctl("USBDEVFS_CONTROL", USBDEVFS_CONTROL, (&mut xfer as *mut CtrlTransfer).cast()).map(|n| n as usize);
        debug!(
            "USBDEVFS_CONTROL bmRequestType=0x{request_type:02X} bRequest=0x{request:02X} wValue=0x{value:04X} wIndex=0x{index:04X} wLength={} → {result:?} in {:.3} ms",
            data.len(),
            ms(started.elapsed())
        );
        result
    }

    fn reset_port(&self) -> Result<(), UsbError> {
        warn!("USBDEVFS_RESET (Port-Reset) wird ausgelöst");
        let started = Instant::now();
        let result = self.ioctl("USBDEVFS_RESET", USBDEVFS_RESET, std::ptr::null_mut()).map(|_| ());
        info!("USBDEVFS_RESET → {result:?} nach {:.1} ms", ms(started.elapsed()));
        result
    }

    fn reclaim_interface(&self, interface: u8) -> Result<String, UsbError> {
        let before = self.bound_driver(interface);
        info!("Interface {interface} nach Reset: gebunden an {before}");
        if before == "usbfs" {
            // usbfs is us (or another usbfs user); a claim attempt tells which.
            let mut n = interface as u32;
            return match self.ioctl("USBDEVFS_CLAIMINTERFACE", USBDEVFS_CLAIMINTERFACE, (&mut n as *mut u32).cast()) {
                Ok(_) => Ok(format!("Interface {interface} weiterhin bei usbfs, Claim bestätigt")),
                Err(e) => {
                    warn!("USBDEVFS_CLAIMINTERFACE({interface}) → {e}");
                    Err(e)
                }
            };
        }
        // Detach whatever driver the kernel bound and claim in one step (Linux ≥ 3.16) …
        let mut dc = DisconnectClaim { interface: interface as u32, flags: 0, driver: [0; MAX_DRIVER_NAME + 1] };
        match self.ioctl("USBDEVFS_DISCONNECT_CLAIM", USBDEVFS_DISCONNECT_CLAIM, (&mut dc as *mut DisconnectClaim).cast()) {
            Ok(_) => {
                let after = self.bound_driver(interface);
                info!("USBDEVFS_DISCONNECT_CLAIM({interface}) ok, Treiber jetzt: {after}");
                return Ok(format!("Treiber „{before}“ gelöst, Interface {interface} neu übernommen (DISCONNECT_CLAIM, jetzt {after})"));
            }
            Err(e) => warn!("USBDEVFS_DISCONNECT_CLAIM({interface}) → {e}; versuche DISCONNECT + CLAIMINTERFACE"),
        }
        // … or in two, as libusbhost / UsbDeviceConnection.claimInterface(force = true) does.
        let mut io = IfIoctl { ifno: interface as i32, ioctl_code: USBDEVFS_DISCONNECT as i32, data: std::ptr::null_mut() };
        let disc = self.ioctl("USBDEVFS_IOCTL(DISCONNECT)", USBDEVFS_IOCTL, (&mut io as *mut IfIoctl).cast());
        info!("USBDEVFS_IOCTL(DISCONNECT, {interface}) → {disc:?}");
        let mut n = interface as u32;
        let claim = self.ioctl("USBDEVFS_CLAIMINTERFACE", USBDEVFS_CLAIMINTERFACE, (&mut n as *mut u32).cast());
        let after = self.bound_driver(interface);
        info!("USBDEVFS_CLAIMINTERFACE({interface}) → {claim:?}, Treiber jetzt: {after}");
        claim.map(|_| format!("Treiber „{before}“ gelöst ({disc:?}), Interface {interface} neu übernommen (jetzt {after})"))
    }

    fn describe(&self) -> String {
        format!(
            "usbfs fd={} (Original {}), Geschwindigkeit: {}, Kernel-Fähigkeiten: {}",
            self.fd.as_raw_fd(),
            self.original_fd,
            self.speed(),
            self.capabilities()
        )
    }
}

fn timeout_ms(timeout: Duration) -> u32 {
    // 0 would mean "wait forever" to the kernel; never ask for that by accident.
    timeout.as_millis().clamp(1, u32::MAX as u128) as u32
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values printed by a C program including `<linux/usbdevice_fs.h>` on x86_64 (same on arm64).
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn ioctl_numbers_match_kernel_headers() {
        assert_eq!(USBDEVFS_BULK, 0xC018_5502);
        assert_eq!(USBDEVFS_CONTROL, 0xC018_5500);
        assert_eq!(USBDEVFS_CLEAR_HALT, 0x8004_5515);
        assert_eq!(USBDEVFS_RESET, 0x5514);
        assert_eq!(USBDEVFS_GET_SPEED, 0x551F);
        assert_eq!(USBDEVFS_GET_CAPABILITIES, 0x8004_551A);
        assert_eq!(USBDEVFS_GETDRIVER, 0x4104_5508);
        assert_eq!(USBDEVFS_CLAIMINTERFACE, 0x8004_550F);
        assert_eq!(USBDEVFS_DISCONNECT, 0x5516);
        assert_eq!(USBDEVFS_DISCONNECT_CLAIM, 0x8108_551B);
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn ioctl_wrapper_number_64bit() {
        assert_eq!(USBDEVFS_IOCTL, 0xC010_5512);
    }
}
