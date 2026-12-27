//! Safe bitstream I/O and slicing-by-8 CRC-32/IEEE helpers for mezzanine decoders.

/// Standard IEEE 802.3 CRC-32 polynomial (reflected).
const CRC32_POLY: u32 = 0xEDB8_8320;

/// Precomputed slicing-by-8 CRC-32/IEEE lookup tables (8 x 256 = 8 KB).
const CRC32_TABLES: [[u32; 256]; 8] = {
    let mut tables = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut j = 0;
        while j < 8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ CRC32_POLY;
            } else {
                crc >>= 1;
            }
            j += 1;
        }
        tables[0][i] = crc;
        i += 1;
    }
    let mut t = 1;
    while t < 8 {
        let mut i = 0;
        while i < 256 {
            let prev = tables[t - 1][i];
            tables[t][i] = (prev >> 8) ^ tables[0][(prev & 0xFF) as usize];
            i += 1;
        }
        t += 1;
    }
    tables
};

/// Internal slicing-by-8 CRC-32 core using raw initial state (no pre/post XOR).
#[inline]
fn crc32_raw_slicing8(mut crc: u32, data: &[u8]) -> u32 {
    let chunks = data.chunks_exact(8);
    let rem = chunks.remainder();
    for chunk in chunks {
        let lo = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) ^ crc;
        let hi = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        crc = CRC32_TABLES[7][(lo & 0xFF) as usize]
            ^ CRC32_TABLES[6][((lo >> 8) & 0xFF) as usize]
            ^ CRC32_TABLES[5][((lo >> 16) & 0xFF) as usize]
            ^ CRC32_TABLES[4][(lo >> 24) as usize]
            ^ CRC32_TABLES[3][(hi & 0xFF) as usize]
            ^ CRC32_TABLES[2][((hi >> 8) & 0xFF) as usize]
            ^ CRC32_TABLES[1][((hi >> 16) & 0xFF) as usize]
            ^ CRC32_TABLES[0][(hi >> 24) as usize];
    }
    for &b in rem {
        let idx = ((crc ^ u32::from(b)) & 0xFF) as usize;
        crc = (crc >> 8) ^ CRC32_TABLES[0][idx];
    }
    crc
}

/// Computes CRC-32/IEEE checksum over `data` using slicing-by-8.
#[inline]
pub fn crc32_ieee(data: &[u8]) -> u32 {
    crc32_ieee_update(0, data)
}

/// Incrementally updates a CRC-32/IEEE checksum using slicing-by-8.
#[inline]
pub fn crc32_ieee_update(prev_crc: u32, data: &[u8]) -> u32 {
    !crc32_raw_slicing8(!prev_crc, data)
}

/// Computes the FFV1 CRC-32 (reflected IEEE polynomial with init=0, no final XOR,
/// matching `av_crc(av_crc_get_table(AV_CRC_32_IEEE), 0, buf, len)`).
#[inline]
pub fn ffv1_crc32(data: &[u8]) -> u32 {
    crc32_raw_slicing8(0, data)
}

/// MSB-first bounds-checked bit reader over a byte slice.
#[derive(Debug, Clone)]
pub struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit_buf: u64,
    bits_left: u32,
}

impl<'a> BitReader<'a> {
    /// Creates a new `BitReader` over `data`.
    #[inline]
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bit_buf: 0,
            bits_left: 0,
        }
    }

    #[inline]
    fn refill(&mut self) {
        while self.bits_left <= 56 && self.pos < self.data.len() {
            self.bit_buf = (self.bit_buf << 8) | u64::from(self.data[self.pos]);
            self.pos += 1;
            self.bits_left += 8;
        }
    }

    /// Reads `nbits` (0..=32) MSB first. Returns `None` if insufficient bits remain.
    #[inline]
    pub fn get_bits(&mut self, nbits: u32) -> Option<u32> {
        if nbits == 0 {
            return Some(0);
        }
        if nbits > 32 {
            return None;
        }
        if self.bits_left < nbits {
            self.refill();
            if self.bits_left < nbits {
                return None;
            }
        }
        self.bits_left -= nbits;
        let mask = if nbits == 32 {
            u64::from(u32::MAX)
        } else {
            (1u64 << nbits) - 1
        };
        Some(((self.bit_buf >> self.bits_left) & mask) as u32)
    }

    /// Peeks `nbits` (0..=32) MSB first without advancing.
    #[inline]
    pub fn peek_bits(&mut self, nbits: u32) -> Option<u32> {
        if nbits == 0 {
            return Some(0);
        }
        if nbits > 32 {
            return None;
        }
        if self.bits_left < nbits {
            self.refill();
            if self.bits_left < nbits {
                return None;
            }
        }
        let mask = if nbits == 32 {
            u64::from(u32::MAX)
        } else {
            (1u64 << nbits) - 1
        };
        Some(((self.bit_buf >> (self.bits_left - nbits)) & mask) as u32)
    }

    /// Reads a single bit (false = 0, true = 1). Returns `None` at EOF.
    #[inline]
    pub fn get_bit(&mut self) -> Option<bool> {
        self.get_bits(1).map(|b| b != 0)
    }

    /// Counts leading zero bits up to `max_zeros`, consuming them and the terminating 1 bit.
    /// Returns `None` if EOF is hit before a 1 bit or if more than `max_zeros` zeros occur.
    #[inline]
    pub fn get_unary_zero_term1(&mut self, max_zeros: u32) -> Option<u32> {
        let mut count = 0u32;
        loop {
            let bit = self.get_bit()?;
            if bit {
                return Some(count);
            }
            if count >= max_zeros {
                return None;
            }
            count += 1;
        }
    }

    /// Returns total bits remaining in the buffer.
    #[inline]
    pub fn bits_remaining(&self) -> usize {
        self.bits_left as usize + self.data.len().saturating_sub(self.pos) * 8
    }

    /// Returns true if all bits have been consumed.
    #[inline]
    pub fn is_eof(&self) -> bool {
        self.bits_left == 0 && self.pos >= self.data.len()
    }
}

/// MSB-first bit writer backed by a `Vec<u8>` (used by unit tests and round-trip harnesses).
#[derive(Debug, Default, Clone)]
pub struct BitWriter {
    buf: Vec<u8>,
    bit_buf: u64,
    bits_in_buf: u32,
}

impl BitWriter {
    /// Creates a new empty `BitWriter`.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Writes `nbits` (0..=32) from the low bits of `value`, MSB first.
    #[inline]
    pub fn put_bits(&mut self, nbits: u32, value: u32) {
        if nbits == 0 {
            return;
        }
        debug_assert!(nbits <= 32);
        let mask = if nbits == 32 {
            u64::from(u32::MAX)
        } else {
            (1u64 << nbits) - 1
        };
        self.bit_buf = (self.bit_buf << nbits) | (u64::from(value) & mask);
        self.bits_in_buf += nbits;
        while self.bits_in_buf >= 8 {
            self.bits_in_buf -= 8;
            self.buf.push((self.bit_buf >> self.bits_in_buf) as u8);
        }
    }

    /// Writes a single bit (0 or 1).
    #[inline]
    pub fn put_bit(&mut self, bit: bool) {
        self.put_bits(1, u32::from(bit));
    }

    /// Flushes remaining partial byte with zero padding and returns the bytes.
    #[inline]
    pub fn finish(mut self) -> Vec<u8> {
        if self.bits_in_buf > 0 {
            let pad = 8 - self.bits_in_buf;
            self.buf.push((self.bit_buf << pad) as u8);
            self.bits_in_buf = 0;
            self.bit_buf = 0;
        }
        self.buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crc32_ref_bytewise(mut crc: u32, data: &[u8]) -> u32 {
        for &b in data {
            let idx = ((crc ^ u32::from(b)) & 0xFF) as usize;
            crc = (crc >> 8) ^ CRC32_TABLES[0][idx];
        }
        crc
    }

    #[test]
    fn crc32_ieee_known_vectors() {
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32_ieee(b""), 0x0000_0000);
    }

    #[test]
    fn crc32_slicing8_matches_bytewise_all_lengths() {
        let buf: Vec<u8> = (0..129).map(|i| ((i * 37 + 13) & 0xFF) as u8).collect();
        for len in 0..=buf.len() {
            let s = &buf[..len];
            assert_eq!(crc32_raw_slicing8(0, s), crc32_ref_bytewise(0, s));
            assert_eq!(!crc32_raw_slicing8(!0, s), !crc32_ref_bytewise(!0, s));
        }
    }

    #[test]
    fn bit_writer_reader_roundtrip() {
        let mut bw = BitWriter::new();
        bw.put_bits(3, 0b101);
        bw.put_bits(5, 0b10011);
        bw.put_bits(12, 0xABC);
        bw.put_bit(true);
        bw.put_bits(16, 0x1234);
        let bytes = bw.finish();

        let mut br = BitReader::new(&bytes);
        assert_eq!(br.peek_bits(3), Some(0b101));
        assert_eq!(br.get_bits(3), Some(0b101));
        assert_eq!(br.get_bits(5), Some(0b10011));
        assert_eq!(br.get_bits(12), Some(0xABC));
        assert_eq!(br.get_bit(), Some(true));
        assert_eq!(br.get_bits(16), Some(0x1234));
    }

    #[test]
    fn bit_reader_truncation_safe() {
        let mut br = BitReader::new(&[0b0000_0000]);
        assert_eq!(br.get_unary_zero_term1(16), None);
        let mut br2 = BitReader::new(&[0b0010_0000]);
        assert_eq!(br2.get_unary_zero_term1(8), Some(2));
    }
}
