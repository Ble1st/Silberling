//! Read-ahead block cache. UDF and IFO parsing read many single sectors close to each other;
//! each USB command costs ~5 ms of latency, so we always fetch whole aligned blocks
//! ([BLOCK_SECTORS] sectors = one READ(10)) and keep the most recent ones.
//!
//! If a block read fails (e.g. one CSS-scrambled sector inside it), the requested sectors are
//! read directly instead, so the error is reported for exactly the sector the caller wanted and
//! unscrambled neighbours stay readable.

use std::collections::VecDeque;

use log::{debug, trace};
use serde::Serialize;

use super::{ReadError, SECTOR, SectorSource};

pub const BLOCK_SECTORS: u32 = 32;

#[derive(Debug, Clone, Default, Serialize)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub fallbacks: u64,
    pub sectors_fetched: u64,
    /// Reads that deliberately bypassed the cache ([CachedSource::read_uncached]).
    pub direct: u64,
}

struct Block {
    first: u32,
    sectors: u32,
    data: Vec<u8>,
}

pub struct CachedSource<'a> {
    inner: &'a mut dyn SectorSource,
    blocks: VecDeque<Block>,
    capacity: usize,
    stats: CacheStats,
}

impl<'a> CachedSource<'a> {
    pub fn new(inner: &'a mut dyn SectorSource, capacity_blocks: usize) -> Self {
        debug!("Block-Cache über {}: {} Blöcke à {} Sektoren", inner.describe(), capacity_blocks, BLOCK_SECTORS);
        CachedSource { inner, blocks: VecDeque::new(), capacity: capacity_blocks.max(1), stats: CacheStats::default() }
    }

    pub fn stats(&self) -> &CacheStats {
        &self.stats
    }

    /// Reads exactly the requested sectors, past the cache. For lone sectors inside otherwise
    /// scrambled areas (menu NAV packs): a whole block would only be refused with 6F/03 first.
    pub fn read_uncached(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ReadError> {
        self.stats.direct += 1;
        trace!("Cache: direkt {lba}+{count} (am Cache vorbei)");
        self.inner.read(lba, count, buf)
    }

    fn load_block(&mut self, block_first: u32) -> Result<usize, ReadError> {
        if let Some(pos) = self.blocks.iter().position(|b| b.first == block_first) {
            self.stats.hits += 1;
            // Move to front (most recently used).
            let block = self.blocks.remove(pos).expect("Position aus iter()");
            self.blocks.push_front(block);
            return Ok(0);
        }
        self.stats.misses += 1;
        let total = self.inner.sector_count();
        let sectors = if total > 0 { (total.saturating_sub(block_first as u64)).min(BLOCK_SECTORS as u64) as u32 } else { BLOCK_SECTORS };
        if sectors == 0 {
            return Err(ReadError::OutOfRange { lba: block_first, count: 1, total });
        }
        let mut data = vec![0u8; sectors as usize * SECTOR];
        self.inner.read(block_first, sectors, &mut data)?;
        self.stats.sectors_fetched += sectors as u64;
        trace!("Cache: Block {block_first}+{sectors} geladen");
        self.blocks.push_front(Block { first: block_first, sectors, data });
        if self.blocks.len() > self.capacity {
            self.blocks.pop_back();
        }
        Ok(0)
    }
}

impl SectorSource for CachedSource<'_> {
    fn describe(&self) -> String {
        format!("Cache({})", self.inner.describe())
    }

    fn sector_count(&mut self) -> u64 {
        self.inner.sector_count()
    }

    fn read(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ReadError> {
        let mut done = 0u32;
        while done < count {
            let sector = lba + done;
            let block_first = sector - sector % BLOCK_SECTORS;
            let within_block = (block_first + BLOCK_SECTORS - sector).min(count - done);
            let out = &mut buf[done as usize * SECTOR..(done + within_block) as usize * SECTOR];
            match self.load_block(block_first) {
                Ok(_) => {
                    let block = self.blocks.front().expect("gerade geladen");
                    if sector + within_block > block.first + block.sectors {
                        return Err(ReadError::OutOfRange { lba: sector, count: within_block, total: self.inner.sector_count() });
                    }
                    let offset = (sector - block.first) as usize * SECTOR;
                    out.copy_from_slice(&block.data[offset..offset + out.len()]);
                }
                Err(e) => {
                    self.stats.fallbacks += 1;
                    debug!("Cache: Block {block_first} nicht am Stück lesbar ({e}) → direkt {sector}+{within_block}");
                    self.inner.read(sector, within_block, out)?;
                }
            }
            done += within_block;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests_direct {
    use super::super::mem::MemSource;
    use super::*;

    #[test]
    fn uncached_read_skips_the_block() {
        let mut mem = MemSource::new((0..64 * SECTOR).map(|i| (i / SECTOR) as u8).collect());
        let mut c = CachedSource::new(&mut mem, 4);
        let mut buf = vec![0u8; SECTOR];
        c.read_uncached(40, 1, &mut buf).expect("direkt");
        assert_eq!(buf[0], 40);
        assert_eq!(c.stats().direct, 1);
        assert_eq!(c.stats().misses, 0, "kein Block geladen");
        // Afterwards the cache still works normally.
        c.read(40, 1, &mut buf).expect("über Cache");
        assert_eq!(c.stats().misses, 1);
    }
}

#[cfg(test)]
mod tests {
    use super::super::mem::MemSource;
    use super::*;

    fn image(sectors: usize) -> Vec<u8> {
        (0..sectors * SECTOR).map(|i| (i / SECTOR) as u8).collect()
    }

    #[test]
    fn reads_whole_blocks_and_hits_afterwards() {
        let mut mem = MemSource::new(image(100));
        {
            let mut cache = CachedSource::new(&mut mem, 4);
            let mut buf = vec![0u8; 2 * SECTOR];
            cache.read(33, 2, &mut buf).unwrap();
            assert_eq!(buf[0], 33);
            assert_eq!(buf[SECTOR], 34);
            cache.read(40, 1, &mut buf[..SECTOR]).unwrap();
            assert_eq!(buf[0], 40);
            assert_eq!(cache.stats().hits, 1);
            // Last, partial block (96..100).
            cache.read(99, 1, &mut buf[..SECTOR]).unwrap();
            assert_eq!(buf[0], 99);
        }
        assert_eq!(mem.reads, vec![(32, 32), (96, 4)]);
    }

    #[test]
    fn scrambled_neighbour_falls_back_to_exact_read() {
        let mut mem = MemSource::new(image(64));
        mem.scrambled.insert(40);
        let mut cache = CachedSource::new(&mut mem, 4);
        let mut buf = vec![0u8; SECTOR];
        cache.read(35, 1, &mut buf).unwrap();
        assert_eq!(buf[0], 35);
        assert_eq!(cache.read(40, 1, &mut buf), Err(ReadError::Scrambled { lba: 40 }));
        assert_eq!(cache.stats().fallbacks, 2);
    }

    #[test]
    fn spans_block_boundaries() {
        let mut mem = MemSource::new(image(100));
        let mut cache = CachedSource::new(&mut mem, 4);
        let mut buf = vec![0u8; 40 * SECTOR];
        cache.read(30, 40, &mut buf).unwrap();
        assert!((0..40).all(|i| buf[i * SECTOR] == (30 + i) as u8));
    }
}
