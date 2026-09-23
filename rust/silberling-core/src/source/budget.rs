//! Gives up on a disc that is unreadable from the start, instead of grinding through every
//! retry for every metadata sector.
//!
//! Seen on the device (`logs/device-20260923b`): after a simulated burn the drive reported the
//! blank CD-R as a CD-ROM with a phantom track. Every READ came back 3/11/05 after ~3 s inside
//! the drive, times four attempts, for sector 0, 16, 256 and the end – a minute of nothing,
//! then the drive fell off the bus. A disc whose first metadata reads *all* fail is not going to
//! produce a listing; [`ErrorBudget`] stops after a few such failures and says so.

use log::warn;

use super::{ReadError, SectorSource};

pub struct ErrorBudget<'a> {
    inner: &'a mut dyn SectorSource,
    limit: u32,
    failures: u32,
    successes: u32,
    exhausted_logged: bool,
}

impl<'a> ErrorBudget<'a> {
    /// Stops after `limit` medium errors – but only while nothing has been read yet: a disc that
    /// gave us *something* is a scratched disc, and those get the full recovery.
    pub fn new(inner: &'a mut dyn SectorSource, limit: u32) -> ErrorBudget<'a> {
        ErrorBudget { inner, limit, failures: 0, successes: 0, exhausted_logged: false }
    }

    /// True once the budget stopped reading.
    pub fn exhausted(&self) -> bool {
        self.successes == 0 && self.failures >= self.limit
    }
}

impl SectorSource for ErrorBudget<'_> {
    fn describe(&self) -> String {
        self.inner.describe()
    }

    fn sector_count(&mut self) -> u64 {
        self.inner.sector_count()
    }

    fn read(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ReadError> {
        if self.exhausted() {
            if !self.exhausted_logged {
                self.exhausted_logged = true;
                warn!("Lesen aufgegeben: die ersten {} Leseversuche scheiterten alle mit Medienfehlern, kein einziger Sektor lesbar", self.failures);
            }
            return Err(ReadError::Medium { lba, detail: "nicht mehr versucht – die Disc war bis hierher komplett unlesbar".into() });
        }
        let r = self.inner.read(lba, count, buf);
        match &r {
            Ok(()) => self.successes += 1,
            Err(ReadError::Medium { .. }) => self.failures += 1,
            Err(_) => {}
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SECTOR;

    struct Dead {
        reads: u32,
        readable_from: u32,
    }

    impl SectorSource for Dead {
        fn describe(&self) -> String {
            "tot".into()
        }
        fn sector_count(&mut self) -> u64 {
            1000
        }
        fn read(&mut self, lba: u32, _count: u32, _buf: &mut [u8]) -> Result<(), ReadError> {
            self.reads += 1;
            if lba >= self.readable_from { Ok(()) } else { Err(ReadError::Medium { lba, detail: "3/11/05".into() }) }
        }
    }

    #[test]
    fn a_dead_disc_is_given_up_after_the_limit() {
        let mut dead = Dead { reads: 0, readable_from: u32::MAX };
        let mut buf = vec![0u8; SECTOR];
        {
            let mut b = ErrorBudget::new(&mut dead, 2);
            for lba in [0, 16, 256, 999] {
                assert!(b.read(lba, 1, &mut buf).is_err());
            }
            assert!(b.exhausted());
        }
        assert_eq!(dead.reads, 2, "only two reads reach the drive");
    }

    #[test]
    fn a_scratched_disc_keeps_the_full_treatment() {
        let mut scratched = Dead { reads: 0, readable_from: 10 };
        let mut buf = vec![0u8; SECTOR];
        {
            let mut b = ErrorBudget::new(&mut scratched, 2);
            assert!(b.read(16, 1, &mut buf).is_ok());
            for lba in 0..5 {
                assert!(b.read(lba, 1, &mut buf).is_err());
            }
            assert!(!b.exhausted());
        }
        assert_eq!(scratched.reads, 6);
    }

    #[test]
    fn listing_a_dead_disc_stops_after_two_reads_with_a_clear_message() {
        let mut dead = Dead { reads: 0, readable_from: u32::MAX };
        let e = crate::dvd::list(&mut dead).unwrap_err();
        assert!(e.contains("Scheinspur"), "{e}");
        assert_eq!(dead.reads, 2);
    }
}
