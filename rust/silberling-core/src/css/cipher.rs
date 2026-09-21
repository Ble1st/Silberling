//! The three CSS ciphers, ported 1:1 from libdvdcss `src/css.c` (GPL-2.0-or-later, VideoLAN):
//! - [crypt_key]: authentication cipher (key1 / key2 / bus key, `CryptKey`),
//! - [decrypt_key]: key-encryption cipher for disc and title keys (`DecryptKey`,
//!   `DecryptDiscKey`, `DecryptTitleKey`),
//! - [unscramble]: sector descrambling (`dvdcss_unscramble`).
//!
//! The unit tests compare against vectors produced by compiling the original C functions
//! (`tools/gen_css_vectors.py`), so any porting slip shows up on the host.

use super::tables::*;

pub type Key = [u8; 5];

/// Offset of the PES scrambling-control byte in a DVD sector; bits 0x30 set = scrambled.
pub const SCRAMBLE_BYTE: usize = 0x14;
/// Bytes before this offset are never scrambled (pack header + PES header).
pub const SCRAMBLED_FROM: usize = 0x80;

pub fn is_scrambled(sector: &[u8]) -> bool {
    sector.len() > SCRAMBLE_BYTE && sector[SCRAMBLE_BYTE] & 0x30 != 0
}

/// `CryptKey`: `key_type` 0 = key1, 1 = key2, 2 = bus key; `variant` 0..31.
pub fn crypt_key(key_type: usize, variant: usize, challenge: &[u8; 10]) -> Key {
    const PERM_CHALLENGE: [[usize; 10]; 3] = [[1, 3, 0, 7, 5, 2, 9, 6, 4, 8], [6, 1, 9, 3, 8, 5, 7, 4, 0, 2], [4, 0, 3, 5, 7, 2, 8, 6, 1, 9]];
    const PERM_VARIANT: [[u8; 32]; 2] = [
        [
            0x0a, 0x08, 0x0e, 0x0c, 0x0b, 0x09, 0x0f, 0x0d, 0x1a, 0x18, 0x1e, 0x1c, 0x1b, 0x19, 0x1f, 0x1d, 0x02, 0x00, 0x06, 0x04, 0x03, 0x01, 0x07, 0x05, 0x12, 0x10, 0x16,
            0x14, 0x13, 0x11, 0x17, 0x15,
        ],
        [
            0x12, 0x1a, 0x16, 0x1e, 0x02, 0x0a, 0x06, 0x0e, 0x10, 0x18, 0x14, 0x1c, 0x00, 0x08, 0x04, 0x0c, 0x13, 0x1b, 0x17, 0x1f, 0x03, 0x0b, 0x07, 0x0f, 0x11, 0x19, 0x15,
            0x1d, 0x01, 0x09, 0x05, 0x0d,
        ],
    ];
    const VARIANTS: [u8; 32] = [
        0xB7, 0x74, 0x85, 0xD0, 0xCC, 0xDB, 0xCA, 0x73, 0x03, 0xFE, 0x31, 0x03, 0x52, 0xE0, 0xB7, 0x42, 0x63, 0x16, 0xF2, 0x2A, 0x79, 0x52, 0xFF, 0x1B, 0x7A, 0x11, 0xCA, 0x1A,
        0x9B, 0x40, 0xAD, 0x01,
    ];
    const SECRET: Key = [0x55, 0xD6, 0xC4, 0xC5, 0x28];

    let mut scratch = [0u8; 10];
    for i in 0..10 {
        scratch[i] = challenge[PERM_CHALLENGE[key_type][i]];
    }
    let css_variant = if key_type == 0 { variant } else { PERM_VARIANT[key_type - 1][variant] as usize };

    let mut tmp1 = [0u8; 5];
    for i in 0..5 {
        tmp1[i] = scratch[5 + i] ^ SECRET[i] ^ CRYPT_TAB2[i];
    }
    let mut lfsr0: u32 = ((tmp1[0] as u32) << 17) | ((tmp1[1] as u32) << 9) | (((tmp1[2] & !7) as u32) << 1) | 8 | (tmp1[2] & 7) as u32;
    let mut lfsr1: u32 = ((tmp1[3] as u32) << 9) | 0x100 | tmp1[4] as u32;

    let mut bits = [0u8; 30];
    let mut carry = 0u8;
    for slot in bits.iter_mut().rev() {
        let mut val = 0u8;
        for bit in 0..8 {
            let o0 = (((lfsr0 >> 24) ^ (lfsr0 >> 21) ^ (lfsr0 >> 20) ^ (lfsr0 >> 12)) & 1) as u8;
            lfsr0 = (lfsr0 << 1) | o0 as u32;
            let o1 = (((lfsr1 >> 16) ^ (lfsr1 >> 2)) & 1) as u8;
            lfsr1 = (lfsr1 << 1) | o1 as u32;
            let combined = (o1 ^ 1) + carry + (o0 ^ 1);
            carry = (combined >> 1) & 1;
            val |= (combined & 1) << bit;
        }
        *slot = val;
    }

    let cse = VARIANTS[css_variant] ^ CRYPT_TAB2[css_variant];
    let round = |bits_at: usize, input: &Key, out: &mut Key, extra: bool| {
        let mut term = 0u8;
        for i in (0..5).rev() {
            let mut index = bits[bits_at + i] ^ input[i];
            index = CRYPT_TAB1[index as usize] ^ !CRYPT_TAB2[index as usize] ^ cse;
            if extra {
                index = CRYPT_TAB2[index as usize] ^ CRYPT_TAB3[index as usize] ^ term;
                out[i] = CRYPT_TAB0[index as usize] ^ CRYPT_TAB2[index as usize];
            } else {
                out[i] = CRYPT_TAB2[index as usize] ^ CRYPT_TAB3[index as usize] ^ term;
            }
            term = input[i];
        }
    };
    let s: Key = [scratch[0], scratch[1], scratch[2], scratch[3], scratch[4]];
    let mut a = [0u8; 5];
    let mut b = [0u8; 5];
    round(25, &s, &mut a, false);
    a[4] ^= a[0];
    round(20, &a, &mut b, false);
    b[4] ^= b[0];
    round(15, &b, &mut a, true);
    a[4] ^= a[0];
    round(10, &a, &mut b, true);
    b[4] ^= b[0];
    round(5, &b, &mut a, false);
    a[4] ^= a[0];
    let mut key = [0u8; 5];
    round(0, &a, &mut key, false);
    key
}

/// First half of `DecryptKey`: the 5-byte keystream derived from `key`.
fn key_stream(invert: u8, key: &Key) -> Key {
    let mut lfsr1_lo: u32 = key[0] as u32 | 0x100;
    let mut lfsr1_hi: u32 = key[1] as u32;
    let mut lfsr0: u32 = (((key[4] as u32) << 17) | ((key[3] as u32) << 9) | ((key[2] as u32) << 1)) + 8 - (key[2] & 7) as u32;
    lfsr0 = ((CSS_TAB4[(lfsr0 & 0xff) as usize] as u32) << 24)
        | ((CSS_TAB4[((lfsr0 >> 8) & 0xff) as usize] as u32) << 16)
        | ((CSS_TAB4[((lfsr0 >> 16) & 0xff) as usize] as u32) << 8)
        | CSS_TAB4[((lfsr0 >> 24) & 0xff) as usize] as u32;

    let mut combined: u32 = 0;
    let mut k = [0u8; 5];
    for ki in k.iter_mut() {
        let mut o_lfsr1 = CSS_TAB2[lfsr1_hi as usize] ^ CSS_TAB3[lfsr1_lo as usize];
        lfsr1_hi = lfsr1_lo >> 1;
        lfsr1_lo = ((lfsr1_lo & 1) << 8) ^ o_lfsr1 as u32;
        o_lfsr1 = CSS_TAB4[o_lfsr1 as usize];
        // uint8_t in C: the shifted value is truncated.
        let o_lfsr0 = (((((((lfsr0 >> 8) ^ lfsr0) >> 1) ^ lfsr0) >> 3) ^ lfsr0) >> 7) as u8;
        lfsr0 = (lfsr0 >> 8) | ((o_lfsr0 as u32) << 24);
        combined += (o_lfsr0 ^ invert) as u32 + o_lfsr1 as u32;
        *ki = (combined & 0xff) as u8;
        combined >>= 8;
    }
    k
}

#[cfg(test)]
pub(crate) fn key_stream_for_tests(invert: u8, key: &Key) -> Key {
    key_stream(invert, key)
}

/// `DecryptKey`: `invert` is 0x00 for the disc key, 0xFF for title keys.
pub fn decrypt_key(invert: u8, key: &Key, crypted: &Key) -> Key {
    let k = key_stream(invert, key);
    let t = |x: u8| CSS_TAB1[x as usize];
    let mut r = [0u8; 5];
    r[4] = k[4] ^ t(crypted[4]) ^ crypted[3];
    r[3] = k[3] ^ t(crypted[3]) ^ crypted[2];
    r[2] = k[2] ^ t(crypted[2]) ^ crypted[1];
    r[1] = k[1] ^ t(crypted[1]) ^ crypted[0];
    r[0] = k[0] ^ t(crypted[0]) ^ r[4];

    r[4] = k[4] ^ t(r[4]) ^ r[3];
    r[3] = k[3] ^ t(r[3]) ^ r[2];
    r[2] = k[2] ^ t(r[2]) ^ r[1];
    r[1] = k[1] ^ t(r[1]) ^ r[0];
    r[0] = k[0] ^ t(r[0]);
    r
}

/// libdvdcss `player_keys`: alternate player keys (Frank A. Stevenson's PlayerKey cracker).
pub const PLAYER_KEYS: [Key; 31] = [
    [0x01, 0xaf, 0xe3, 0x12, 0x80],
    [0x12, 0x11, 0xca, 0x04, 0x3b],
    [0x14, 0x0c, 0x9e, 0xd0, 0x09],
    [0x14, 0x71, 0x35, 0xba, 0xe2],
    [0x1a, 0xa4, 0x33, 0x21, 0xa6],
    [0x26, 0xec, 0xc4, 0xa7, 0x4e],
    [0x2c, 0xb2, 0xc1, 0x09, 0xee],
    [0x2f, 0x25, 0x9e, 0x96, 0xdd],
    [0x33, 0x2f, 0x49, 0x6c, 0xe0],
    [0x35, 0x5b, 0xc1, 0x31, 0x0f],
    [0x36, 0x67, 0xb2, 0xe3, 0x85],
    [0x39, 0x3d, 0xf1, 0xf1, 0xbd],
    [0x3b, 0x31, 0x34, 0x0d, 0x91],
    [0x45, 0xed, 0x28, 0xeb, 0xd3],
    [0x48, 0xb7, 0x6c, 0xce, 0x69],
    [0x4b, 0x65, 0x0d, 0xc1, 0xee],
    [0x4c, 0xbb, 0xf5, 0x5b, 0x23],
    [0x51, 0x67, 0x67, 0xc5, 0xe0],
    [0x53, 0x94, 0xe1, 0x75, 0xbf],
    [0x57, 0x2c, 0x8b, 0x31, 0xae],
    [0x63, 0xdb, 0x4c, 0x5b, 0x4a],
    [0x7b, 0x1e, 0x5e, 0x2b, 0x57],
    [0x85, 0xf3, 0x85, 0xa0, 0xe0],
    [0xab, 0x1e, 0xe7, 0x7b, 0x72],
    [0xab, 0x36, 0xe3, 0xeb, 0x76],
    [0xb1, 0xb8, 0xf9, 0x38, 0x03],
    [0xb8, 0x5d, 0xd8, 0x53, 0xbd],
    [0xbf, 0x92, 0xc3, 0xb0, 0xe2],
    [0xcf, 0x1a, 0xb2, 0xf8, 0x0a],
    [0xec, 0xa0, 0xcf, 0xb3, 0xff],
    [0xfc, 0x95, 0xa9, 0x87, 0x35],
];

/// Where `DecryptDiscKey` found the disc key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiscKeyHit {
    pub key: Key,
    pub player_key: usize,
    pub position: usize,
}

/// `DecryptDiscKey`: `structure` is the 2048-byte disc key block, already XORed with the bus key.
/// Tries every player key at every position; position 0 holds the disc key encrypted with itself.
pub fn decrypt_disc_key(structure: &[u8]) -> Option<DiscKeyHit> {
    if structure.len() < 2048 {
        return None;
    }
    let verify_src: Key = structure[..5].try_into().ok()?;
    for (n, player) in PLAYER_KEYS.iter().enumerate() {
        for i in 1..409 {
            let crypted: Key = structure[5 * i..5 * i + 5].try_into().ok()?;
            let disc_key = decrypt_key(0, player, &crypted);
            if decrypt_key(0, &disc_key, &verify_src) == disc_key {
                return Some(DiscKeyHit { key: disc_key, player_key: n, position: i });
            }
        }
    }
    None
}

/// `DecryptTitleKey`.
pub fn decrypt_title_key(disc_key: &Key, title_key: &Key) -> Key {
    decrypt_key(0xff, disc_key, title_key)
}

/// `dvdcss_unscramble`: decrypts `sector` in place if its scrambling bits are set. Returns
/// whether it was scrambled. Does NOT clear the bits (the caller decides, see `source::css`).
pub fn unscramble(key: &Key, sector: &mut [u8]) -> bool {
    if !is_scrambled(sector) {
        return false;
    }
    let mut t1: u32 = (key[0] ^ sector[0x54]) as u32 | 0x100;
    let mut t2: u32 = (key[1] ^ sector[0x55]) as u32;
    let mut t3: u32 = (key[2] as u32 | (key[3] as u32) << 8 | (key[4] as u32) << 16) ^ (sector[0x56] as u32 | (sector[0x57] as u32) << 8 | (sector[0x58] as u32) << 16);
    let t4 = t3 & 7;
    t3 = t3.wrapping_mul(2).wrapping_add(8).wrapping_sub(t4);
    let mut t5: u32 = 0;
    for b in sector[SCRAMBLED_FROM..2048].iter_mut() {
        let mut t4 = (CSS_TAB2[t2 as usize] ^ CSS_TAB3[t1 as usize]) as u32;
        t2 = t1 >> 1;
        t1 = ((t1 & 1) << 8) ^ t4;
        t4 = CSS_TAB5[t4 as usize] as u32;
        let mut t6 = (((((((t3 >> 3) ^ t3) >> 1) ^ t3) >> 8) ^ t3) >> 5) & 0xff;
        t3 = (t3 << 8) | t6;
        t6 = CSS_TAB4[t6 as usize] as u32;
        t5 += t6 + t4;
        *b = CSS_TAB1[*b as usize] ^ (t5 & 0xff) as u8;
        t5 >>= 8;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::test_util::encrypt_key;
    include!("test_vectors.rs");

    #[test]
    fn crypt_key_matches_libdvdcss() {
        for (key_type, variant, challenge, expected) in CRYPT_KEY_VECTORS {
            assert_eq!(crypt_key(key_type, variant, &challenge), expected, "type {key_type} variant {variant}");
        }
    }

    #[test]
    fn decrypt_key_matches_libdvdcss() {
        for (invert, key, crypted, expected) in DECRYPT_KEY_VECTORS {
            assert_eq!(decrypt_key(invert, &key, &crypted), expected);
        }
    }

    #[test]
    fn unscramble_matches_libdvdcss() {
        let mut sector = UNSCRAMBLE_INPUT();
        assert!(unscramble(&UNSCRAMBLE_KEY, &mut sector));
        assert_eq!(fnv1a(&sector), UNSCRAMBLE_FNV, "descrambled sector differs from libdvdcss");
        // Header stays untouched.
        assert_eq!(sector[..SCRAMBLED_FROM], UNSCRAMBLE_INPUT()[..SCRAMBLED_FROM]);
    }

    #[test]
    fn unscramble_leaves_clear_sectors_alone() {
        let mut sector = vec![7u8; 2048];
        sector[SCRAMBLE_BYTE] = 0;
        assert!(!unscramble(&[1, 2, 3, 4, 5], &mut sector));
        assert!(sector.iter().enumerate().all(|(i, &b)| b == if i == SCRAMBLE_BYTE { 0 } else { 7 }));
    }

    /// The authentication handshake as the drive would do it: key1 identifies the variant.
    #[test]
    fn key1_identifies_variant() {
        let challenge: [u8; 10] = core::array::from_fn(|i| i as u8);
        for v in [0, 7, 31] {
            let key1 = crypt_key(0, v, &challenge);
            let found = (0..32).find(|&c| crypt_key(0, c, &challenge) == key1);
            assert_eq!(found, Some(v));
        }
    }

    #[test]
    fn encrypt_decrypt_roundtrip() {
        for (i, key) in PLAYER_KEYS.iter().enumerate() {
            let plain: Key = core::array::from_fn(|j| (i * 37 + j * 11) as u8);
            assert_eq!(decrypt_key(0, key, &encrypt_key(0, key, &plain)), plain);
            assert_eq!(decrypt_key(0xff, key, &encrypt_key(0xff, key, &plain)), plain);
        }
    }

    #[test]
    fn disc_key_found_in_synthetic_block() {
        // As on a disc: position 0 = disc key encrypted with itself, position 7 = disc key
        // encrypted with player key 3.
        let disc_key: Key = [0x4f, 0x13, 0xa2, 0x77, 0x0c];
        let mut block = vec![0u8; 2048];
        block[..5].copy_from_slice(&encrypt_key(0, &disc_key, &disc_key));
        block[35..40].copy_from_slice(&encrypt_key(0, &PLAYER_KEYS[3], &disc_key));
        let hit = decrypt_disc_key(&block).expect("disc key");
        assert_eq!(hit, DiscKeyHit { key: disc_key, player_key: 3, position: 7 });
    }

    fn fnv1a(d: &[u8]) -> u64 {
        d.iter().fold(0xcbf29ce484222325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100000001b3))
    }
}
