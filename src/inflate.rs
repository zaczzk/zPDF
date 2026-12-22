// zPDF: Zero-dependency native Rust PDF viewer & editor
// Module: zlib decompression, for reading page content the way PDFium wrote it

const LENGTHS: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const DISTANCES: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    held: u32,
    count: u32,
}

impl Bits<'_> {
    fn take(&mut self, n: u32) -> Option<usize> {
        while self.count < n {
            self.held |= (*self.data.get(self.at)? as u32) << self.count;
            self.at += 1;
            self.count += 8;
        }
        let v = self.held & ((1 << n) - 1);
        self.held >>= n;
        self.count -= n;
        Some(v as usize)
    }
}

/// A canonical Huffman code: how many codes have each length, and the symbols in code order.
struct Code {
    counts: [usize; 16],
    symbols: Vec<u16>,
}

impl Code {
    fn new(lengths: &[u8]) -> Self {
        let mut counts = [0; 16];
        let mut symbols = Vec::with_capacity(lengths.len());
        for len in 1..16u8 {
            for (symbol, _) in lengths.iter().enumerate().filter(|(_, &l)| l == len) {
                symbols.push(symbol as u16);
                counts[len as usize] += 1;
            }
        }
        Code { counts, symbols }
    }

    fn read(&self, bits: &mut Bits) -> Option<usize> {
        let (mut code, mut first, mut index) = (0, 0, 0);
        for count in &self.counts[1..] {
            code |= bits.take(1)?;
            if code < first + count {
                return self.symbols.get(index + code - first).map(|&s| s as usize);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

/// Decompresses zlib data. None if it is damaged or would grow beyond `limit` bytes.
pub fn inflate(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut bits = Bits { data, at: 2, held: 0, count: 0 };
    loop {
        let last = bits.take(1)? == 1;
        match bits.take(2)? {
            0 => {
                bits.held = 0;
                bits.count = 0; // the rest of the byte is padding
                let n = bits.take(16)?;
                bits.take(16)?;
                out.extend_from_slice(data.get(bits.at..bits.at + n)?);
                bits.at += n;
            }
            1 => {
                let lengths: Vec<u8> = (0..288).map(|i| match i { 0..=143 => 8, 144..=255 => 9, 256..=279 => 7, _ => 8 }).collect();
                block(&mut bits, &Code::new(&lengths), &Code::new(&[5; 30]), &mut out, limit)?;
            }
            2 => {
                let (literals, distances, n) = (bits.take(5)? + 257, bits.take(5)? + 1, bits.take(4)? + 4);
                let mut own = [0u8; 19];
                for &i in &[16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15][..n] {
                    own[i] = bits.take(3)? as u8;
                }
                let own = Code::new(&own);
                let mut lengths: Vec<u8> = Vec::with_capacity(320);
                while lengths.len() < literals + distances {
                    let (value, n) = match own.read(&mut bits)? {
                        16 => (*lengths.last()?, 3 + bits.take(2)?),
                        17 => (0, 3 + bits.take(3)?),
                        18 => (0, 11 + bits.take(7)?),
                        v => (v as u8, 1),
                    };
                    lengths.extend(std::iter::repeat_n(value, n));
                }
                block(&mut bits, &Code::new(&lengths[..literals]), &Code::new(&lengths[literals..literals + distances]), &mut out, limit)?;
            }
            _ => return None,
        }
        if out.len() > limit {
            return None;
        }
        if last {
            return Some(out);
        }
    }
}

fn block(bits: &mut Bits, literals: &Code, distances: &Code, out: &mut Vec<u8>, limit: usize) -> Option<()> {
    loop {
        match literals.read(bits)? {
            256 => return Some(()),
            c @ 0..=255 => out.push(c as u8),
            s => {
                let extra = if (265..285).contains(&s) { (s - 261) / 4 } else { 0 };
                let n = *LENGTHS.get(s - 257)? as usize + bits.take(extra as u32)?;
                let d = distances.read(bits)?;
                let back = *DISTANCES.get(d)? as usize + bits.take(if d < 4 { 0 } else { d as u32 / 2 - 1 })?;
                let from = out.len().checked_sub(back)?;
                for i in from..from + n {
                    out.push(out[i]);
                }
                if out.len() > limit {
                    return None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_fixed_and_damaged() {
        let stored = [0x78, 0x01, 0x01, 0x05, 0x00, 0xfa, 0xff, b'h', b'e', b'l', b'l', b'o', 0, 0, 0, 0];
        assert_eq!(inflate(&stored, 100).as_deref(), Some(&b"hello"[..]));
        // zlib.compress(b"abcabcabcabc")
        let fixed = [0x78, 0x9c, 0x4b, 0x4c, 0x4a, 0x4e, 0x84, 0x21, 0x00, 0x1d, 0xe0, 0x04, 0x99];
        assert_eq!(inflate(&fixed, 100).as_deref(), Some(&b"abcabcabcabc"[..]));
        assert_eq!(inflate(&fixed, 5), None, "the limit holds");
        for n in 0..8 {
            assert_eq!(inflate(&fixed[..n], 100), None);
        }
        let mut seed = 7u32;
        for _ in 0..2000 {
            let junk: Vec<u8> = (0..60).map(|_| { seed = seed.wrapping_mul(1103515245).wrapping_add(12345); (seed >> 16) as u8 }).collect();
            inflate(&junk, 10_000);
        }
    }
}
