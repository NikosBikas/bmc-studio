//! ASPEED AST2100 video decoder (Supermicro iKVM encoding 0x57).
//!
//! Written from a description of `ast2100::decode` and its helpers in
//! libiKVM64.jnilib; no code copied.
//!
//! A frame payload is a 4-byte header — luminance quality selector,
//! chrominance quality selector, big-endian mode word (0x1A6 = 4:2:0 with
//! 16×16 blocks, 0x1BC = 4:4:4 with 8×8 blocks) — then a bit stream read as
//! little-endian 32-bit words, most significant bit first. The stream is a
//! list of blocks, each starting with a 4-bit type:
//!
//! | type      | meaning                                              |
//! |-----------|------------------------------------------------------|
//! | 0 / 8     | JPEG block (8: followed by 8-bit x and y)            |
//! | 4 / 12    | JPEG block with the fixed "advance" tables (000)     |
//! | 5 / 13    | one-colour block from the 4-entry colour cache       |
//! | 6 / 14    | two-colour block, 1 bit per pixel                    |
//! | 7 / 15    | four-colour block, 2 bits per pixel                  |
//! | 1,2,3,9,10,11 | end of frame (9 is the usual one)                |
//!
//! Blocks without coordinates go to the next block position (left to right,
//! top to bottom, wrapping). Untouched blocks keep last frame's pixels, so the
//! caller passes the same RGBA buffer every frame.

use crate::ast2100_tables::*;

/// AAN scale factors (0x20c70).
const AAN: [f32; 8] = [
    1.0,
    1.387_039_8,
    1.306_563,
    1.175_875_6,
    1.0,
    0.785_694_96,
    0.541_196_1,
    0.275_899_38,
];
/// Natural order of the zig-zag sequence (0x20c90).
const DEZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14,
    21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60,
    61, 54, 47, 55, 62, 63,
];
/// Colour cache at the start of every frame (VQ_Initialize, 0x20bc0): Y,Cb,Cr packed.
const VQ_START: [u32; 4] = [0x008080, 0xFF8080, 0x808080, 0xC08080];
pub const MODE_420: u16 = 0x1A6;
pub const MODE_444: u16 = 0x1BC;
/// Quality-table divisor written by SetOptions (fields +0x18..+0x24).
const SCALE_DIVISOR: u32 = 16;

struct Huffman {
    /// For each code length 1..=16: (first code, index of first value, count).
    first: [(u32, usize, u32); 17],
    vals: Vec<u8>,
}

impl Huffman {
    fn new(bits: &[u8; 16], vals: &[u8]) -> Huffman {
        let mut first = [(0u32, 0usize, 0u32); 17];
        let mut code = 0u32;
        let mut k = 0usize;
        for len in 1..=16 {
            let n = bits[len - 1] as u32;
            first[len] = (code, k, n);
            code = (code + n) << 1;
            k += n as usize;
        }
        Huffman { first, vals: vals.to_vec() }
    }
}

/// Bit reader: a 32-bit window whose next bit is bit 31, refilled from
/// little-endian words.
struct Bits<'a> {
    words: &'a [u8],
    index: usize,
    reg: u32,
    newbuf: u32,
    newbits: u32,
}

impl<'a> Bits<'a> {
    fn new(words: &'a [u8]) -> Self {
        let mut b = Bits { words, index: 0, reg: 0, newbuf: 0, newbits: 32 };
        b.reg = b.word();
        b.newbuf = b.word();
        b
    }
    fn word(&mut self) -> u32 {
        let i = self.index * 4;
        self.index += 1;
        let mut w = [0u8; 4];
        for (k, slot) in w.iter_mut().enumerate() {
            *slot = self.words.get(i + k).copied().unwrap_or(0);
        }
        u32::from_le_bytes(w)
    }
    fn exhausted(&self) -> bool {
        // Two words of look-ahead live in reg/newbuf.
        self.index > self.words.len() / 4 + 3
    }
    fn peek(&self, n: u32) -> u32 {
        if n == 0 {
            0
        } else {
            self.reg >> (32 - n)
        }
    }
    fn skip(&mut self, n: u32) {
        if n == 0 {
            return;
        }
        let shl = |v: u32, s: u32| if s >= 32 { 0 } else { v << s };
        let shr = |v: u32, s: u32| if s >= 32 { 0 } else { v >> s };
        if self.newbits > n {
            self.reg = shl(self.reg, n) | shr(self.newbuf, 32 - n);
            self.newbuf = shl(self.newbuf, n);
            self.newbits -= n;
        } else {
            let w = self.word();
            let t = self.newbuf | shr(w, self.newbits);
            self.reg = shl(self.reg, n) | shr(t, 32 - n);
            self.newbuf = shl(w, n - self.newbits);
            self.newbits += 32 - n;
        }
    }
    /// JPEG "receive + extend": `n` bits as a signed magnitude.
    fn extend(&mut self, n: u32) -> i32 {
        if n == 0 {
            return 0;
        }
        let v = self.peek(n) as i32;
        self.skip(n);
        if v & (1 << (n - 1)) == 0 {
            v + 1 - (1 << n)
        } else {
            v
        }
    }
    fn huff(&mut self, t: &Huffman) -> Result<u8, String> {
        for len in 1..=16u32 {
            let code = self.peek(len);
            let (first, at, count) = t.first[len as usize];
            if count > 0 && code >= first && code < first + count {
                self.skip(len);
                return Ok(t.vals[at + (code - first) as usize]);
            }
        }
        Err("invalid Huffman code in the video stream".into())
    }
}

pub struct Decoder {
    dc_lum: Huffman,
    ac_lum: Huffman,
    dc_chr: Huffman,
    ac_chr: Huffman,
    y_sel: usize,
    uv_sel: usize,
    /// Dequantisation tables for: Y, UV, advance Y, advance UV.
    qt: [[i64; 64]; 4],
    qt_for: (usize, usize),
    mode420: bool,
    max_blocks: usize,
    /// Colour conversion tables (Init_Color_Table).
    y_tab: [i32; 256],
    cr_r: [i32; 256],
    cb_b: [i32; 256],
    cr_g: [i32; 256],
    cb_g: [i32; 256],
}

fn quant(table: &[u8; 64]) -> [i64; 64] {
    let mut out = [0i64; 64];
    for (i, slot) in out.iter_mut().enumerate() {
        let raw = table[i] as u32 * 16;
        let q = if raw < SCALE_DIVISOR { 1 } else { (raw / SCALE_DIVISOR).min(255) };
        let (r, c) = (i / 8, i % 8);
        *slot = ((q as f32 * AAN[r]) * AAN[c] * 65536.0) as i64;
    }
    out
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub fn new() -> Self {
        let mut d = Decoder {
            dc_lum: Huffman::new(&DC_LUM_BITS, &DC_LUM_VALS),
            ac_lum: Huffman::new(&AC_LUM_BITS, &AC_LUM_VALS),
            dc_chr: Huffman::new(&DC_CHR_BITS, &DC_CHR_VALS),
            ac_chr: Huffman::new(&AC_CHR_BITS, &AC_CHR_VALS),
            y_sel: 0,
            uv_sel: 0,
            qt: [quant(&Y_TABLES[0]), quant(&UV_TABLES[0]), quant(&Y_TABLES[0]), quant(&UV_TABLES[0])],
            qt_for: (0, 0),
            mode420: false,
            max_blocks: 0x1000,
            y_tab: [0; 256],
            cr_r: [0; 256],
            cb_b: [0; 256],
            cr_g: [0; 256],
            cb_g: [0; 256],
        };
        for i in 0..256i32 {
            let fix = |x: i32, c: i32| (x * c + 0x8000) >> 16;
            d.y_tab[i as usize] = fix(i - 16, 0x129FC);
            d.cr_r[i as usize] = fix(i - 128, 0x19900);
            d.cb_b[i as usize] = fix(i - 128, 0x20400);
            d.cr_g[i as usize] = fix(i - 128, -0xD000);
            d.cb_g[i as usize] = fix(i - 128, -0x6400);
        }
        d
    }

    fn rgb(&self, y: u8, cb: u8, cr: u8) -> [u8; 3] {
        let yy = self.y_tab[y as usize];
        let c = |v: i32| v.clamp(0, 255) as u8;
        [
            c(yy + self.cr_r[cr as usize]),
            c(yy + self.cb_g[cb as usize] + self.cr_g[cr as usize]),
            c(yy + self.cb_b[cb as usize]),
        ]
    }

    /// Decode one frame payload into `rgba` (`width * height * 4`, kept
    /// between frames). Returns the number of blocks drawn.
    pub fn decode(&mut self, data: &[u8], width: usize, height: usize, rgba: &mut [u8]) -> Result<usize, String> {
        if data.len() < 4 {
            return Err("video frame shorter than its header".into());
        }
        if rgba.len() < width * height * 4 {
            return Err("screen buffer smaller than the picture".into());
        }
        let y_sel = data[0] as usize;
        let uv_sel = data[1] as usize;
        let mode = u16::from_be_bytes([data[2], data[3]]);
        match mode {
            MODE_420 => self.mode420 = true,
            MODE_444 => self.mode420 = false,
            _ => {} // keep the previous mode, as the original does
        }
        if y_sel < 12 {
            self.y_sel = y_sel;
        }
        if uv_sel < 12 {
            self.uv_sel = uv_sel;
        }
        if self.qt_for != (self.y_sel, self.uv_sel) {
            self.qt[0] = quant(&Y_TABLES[self.y_sel]);
            self.qt[1] = quant(&UV_TABLES[self.uv_sel]);
            self.qt_for = (self.y_sel, self.uv_sel);
        }
        let bs = if self.mode420 { 16 } else { 8 };
        let wr = width.div_ceil(bs) * bs;
        let hr = height.div_ceil(bs) * bs;
        let per_row = (wr / bs).max(1);
        let rows = (hr / bs).max(1);

        let mut bits = Bits::new(&data[4..]);
        let (mut bx, mut by) = (0usize, 0usize);
        let mut dc = [0i32; 3];
        let mut cache = VQ_START;
        let limit = self.max_blocks;
        let mut drawn = 0usize;
        let mut block = [[0u8; 3]; 256];

        loop {
            if drawn > limit || bits.exhausted() {
                break;
            }
            let kind = bits.peek(4);
            if matches!(kind, 1 | 2 | 3 | 9 | 10 | 11) {
                break;
            }
            if kind & 8 != 0 {
                bx = ((bits.reg >> 20) & 0xFF) as usize;
                by = ((bits.reg >> 12) & 0xFF) as usize;
                bits.skip(20);
            } else {
                bits.skip(4);
            }
            match kind & 7 {
                0 => self.jpeg(&mut bits, &mut dc, false, &mut block)?,
                4 => self.jpeg(&mut bits, &mut dc, true, &mut block)?,
                5 | 6 | 7 => self.vq(&mut bits, kind & 7, &mut cache, &mut block),
                _ => unreachable!(),
            }
            self.put(&block, bs, bx, by, width, height, rgba);
            drawn += 1;
            bx += 1;
            if bx >= per_row {
                bx = 0;
                by += 1;
                if by >= rows {
                    by = 0;
                }
            }
        }
        self.max_blocks = ((wr * hr) >> 6).max(0x1000);
        Ok(drawn)
    }

    fn put(&self, block: &[[u8; 3]; 256], bs: usize, bx: usize, by: usize, w: usize, h: usize, rgba: &mut [u8]) {
        for row in 0..bs {
            let y = by * bs + row;
            if y >= h {
                break;
            }
            for col in 0..bs {
                let x = bx * bs + col;
                if x >= w {
                    break;
                }
                let px = block[row * bs + col];
                let o = (y * w + x) * 4;
                rgba[o] = px[0];
                rgba[o + 1] = px[1];
                rgba[o + 2] = px[2];
                rgba[o + 3] = 255;
            }
        }
    }

    fn vq(&self, bits: &mut Bits, kind: u32, cache: &mut [u32; 4], block: &mut [[u8; 3]; 256]) {
        let (colours, bpp) = match kind {
            5 => (1, 0),
            6 => (2, 1),
            _ => (4, 2),
        };
        let mut index = [0usize; 4];
        for slot in index.iter_mut().take(colours) {
            let flag = bits.reg >> 31;
            let at = ((bits.reg >> 29) & 3) as usize;
            *slot = at;
            if flag == 1 {
                cache[at] = (bits.reg >> 5) & 0xFF_FFFF;
                bits.skip(27);
            } else {
                bits.skip(3);
            }
        }
        let mut small = [[0u8; 3]; 64];
        for px in small.iter_mut() {
            let i = bits.peek(bpp) as usize;
            bits.skip(bpp);
            let c = cache[index[i.min(colours - 1)]];
            *px = self.rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
        }
        if self.mode420 {
            // The original only sends colour blocks in 4:4:4; stretch to 16×16.
            for row in 0..16 {
                for col in 0..16 {
                    block[row * 16 + col] = small[(row / 2) * 8 + col / 2];
                }
            }
        } else {
            block[..64].copy_from_slice(&small);
        }
    }

    fn unit(&self, bits: &mut Bits, dc: &mut i32, chroma: bool, qt: &[i64; 64]) -> Result<[u8; 64], String> {
        let (dct, act) = if chroma { (&self.dc_chr, &self.ac_chr) } else { (&self.dc_lum, &self.ac_lum) };
        let mut coef = [0i32; 64];
        let s = bits.huff(dct)? as u32;
        if s > 0 {
            *dc += bits.extend(s);
        }
        coef[0] = *dc;
        let mut k = 1usize;
        while k < 64 {
            let rs = bits.huff(act)?;
            let (run, size) = ((rs >> 4) as usize, (rs & 15) as u32);
            if size == 0 {
                if run == 15 {
                    k += 16;
                    continue;
                }
                break;
            }
            k += run;
            if k >= 64 {
                break;
            }
            coef[DEZIGZAG[k]] = bits.extend(size);
            k += 1;
        }
        Ok(idct(&coef, qt))
    }

    fn jpeg(&self, bits: &mut Bits, dc: &mut [i32; 3], advance: bool, block: &mut [[u8; 3]; 256]) -> Result<(), String> {
        let (qy, quv) = if advance { (&self.qt[2], &self.qt[3]) } else { (&self.qt[0], &self.qt[1]) };
        if self.mode420 {
            let mut ys = [[0u8; 64]; 4];
            for y in ys.iter_mut() {
                *y = self.unit(bits, &mut dc[0], false, qy)?;
            }
            let cb = self.unit(bits, &mut dc[1], true, quv)?;
            let cr = self.unit(bits, &mut dc[2], true, quv)?;
            for j in 0..16 {
                for i in 0..16 {
                    let y = ys[(i >> 3) + 2 * (j >> 3)][(j & 7) * 8 + (i & 7)];
                    let c = (i >> 1) + 8 * (j >> 1);
                    block[j * 16 + i] = self.rgb(y, cb[c], cr[c]);
                }
            }
        } else {
            let y = self.unit(bits, &mut dc[0], false, qy)?;
            let cb = self.unit(bits, &mut dc[1], true, quv)?;
            let cr = self.unit(bits, &mut dc[2], true, quv)?;
            for p in 0..64 {
                block[p] = self.rgb(y[p], cb[p], cr[p]);
            }
        }
        Ok(())
    }
}

/// Integer AAN inverse DCT on scaled tables (constants 362, 473, 277, -669,
/// each product shifted right by 8), output shifted right by 3, level +128.
fn idct(coef: &[i32; 64], qt: &[i64; 64]) -> [u8; 64] {
    let m = |a: i32, c: i32| (a * c) >> 8;
    let mut ws = [0i32; 64];
    for c in 0..8 {
        let deq = |r: usize| ((coef[r * 8 + c] as i64 * qt[r * 8 + c]) >> 16) as i32;
        if (1..8).all(|r| coef[r * 8 + c] == 0) {
            let v = deq(0);
            for r in 0..8 {
                ws[r * 8 + c] = v;
            }
            continue;
        }
        let out = butterfly([deq(0), deq(1), deq(2), deq(3), deq(4), deq(5), deq(6), deq(7)], m);
        for r in 0..8 {
            ws[r * 8 + c] = out[r];
        }
    }
    let mut px = [0u8; 64];
    for r in 0..8 {
        let row = [ws[r * 8], ws[r * 8 + 1], ws[r * 8 + 2], ws[r * 8 + 3], ws[r * 8 + 4], ws[r * 8 + 5], ws[r * 8 + 6], ws[r * 8 + 7]];
        let out = butterfly(row, m);
        for c in 0..8 {
            let mut v = (out[c] >> 3) & 0x3FF;
            if v >= 512 {
                v -= 1024;
            }
            px[r * 8 + c] = (v + 128).clamp(0, 255) as u8;
        }
    }
    px
}

fn butterfly(x: [i32; 8], m: impl Fn(i32, i32) -> i32) -> [i32; 8] {
    // Even part.
    let t10 = x[0] + x[4];
    let t11 = x[0] - x[4];
    let t13 = x[2] + x[6];
    let t12 = m(x[2] - x[6], 362) - t13;
    let e0 = t10 + t13;
    let e3 = t10 - t13;
    let e1 = t11 + t12;
    let e2 = t11 - t12;
    // Odd part.
    let z13 = x[5] + x[3];
    let z10 = x[5] - x[3];
    let z11 = x[1] + x[7];
    let z12 = x[1] - x[7];
    let o7 = z11 + z13;
    let o11 = m(z11 - z13, 362);
    let z5 = m(z10 + z12, 473);
    let o10 = m(z12, 277) - z5;
    let o12 = m(z10, -669) + z5;
    let o6 = o12 - o7;
    let o5 = o11 - o6;
    let o4 = o10 + o5;
    [e0 + o7, e1 + o6, e2 + o5, e3 - o4, e3 + o4, e2 - o5, e1 - o6, e0 - o7]
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// MSB-first bit writer producing the little-endian word layout the
    /// decoder reads (the mirror of `Bits`).
    pub struct Writer {
        words: Vec<u32>,
        acc: u64,
        n: u32,
    }
    impl Writer {
        pub fn new() -> Self {
            Writer { words: Vec::new(), acc: 0, n: 0 }
        }
        pub fn put(&mut self, value: u32, bits: u32) {
            for i in (0..bits).rev() {
                self.acc = (self.acc << 1) | ((value >> i) & 1) as u64;
                self.n += 1;
                if self.n == 32 {
                    self.words.push(self.acc as u32);
                    self.acc = 0;
                    self.n = 0;
                }
            }
        }
        pub fn finish(mut self) -> Vec<u8> {
            if self.n > 0 {
                let pad = 32 - self.n;
                self.put(0, pad);
            }
            self.words.push(0);
            self.words.push(0);
            self.words.iter().flat_map(|w| w.to_le_bytes()).collect()
        }
    }

    fn frame(mode: u16, body: Vec<u8>) -> Vec<u8> {
        let mut f = vec![4u8, 7];
        f.extend_from_slice(&mode.to_be_bytes());
        f.extend(body);
        f
    }

    #[test]
    fn one_colour_blocks_fill_the_screen_from_the_cache() {
        // 16x8 screen in 4:4:4 = two 8x8 blocks.
        let mut w = Writer::new();
        w.put(5, 4); // one colour
        w.put(1, 1); // new colour
        w.put(2, 2); // slot 2
        w.put(0x4C_55_FF, 24); // Y, Cb, Cr: a red
        w.put(5, 4);
        w.put(0, 1); // cached
        w.put(1, 2); // slot 1 = white start colour (0xFF8080)
        w.put(9, 4); // frame end
        let data = frame(MODE_444, w.finish());
        let mut rgba = vec![0u8; 16 * 8 * 4];
        let mut d = Decoder::new();
        assert_eq!(d.decode(&data, 16, 8, &mut rgba).unwrap(), 2);
        let left = &rgba[0..4];
        assert!(left[0] > 200 && left[1] < 60 && left[2] < 60, "{left:?}");
        let right = &rgba[8 * 4..8 * 4 + 4];
        assert!(right[0] > 250 && right[1] > 250 && right[2] > 250, "{right:?}");
    }

    #[test]
    fn two_colour_block_uses_one_bit_per_pixel() {
        let mut w = Writer::new();
        w.put(6, 4);
        w.put(0, 1);
        w.put(0, 2); // slot 0 = black
        w.put(0, 1);
        w.put(1, 2); // slot 1 = white
        for p in 0..64 {
            w.put((p % 2) as u32, 1); // stripes
        }
        w.put(9, 4);
        let mut rgba = vec![0u8; 8 * 8 * 4];
        Decoder::new().decode(&frame(MODE_444, w.finish()), 8, 8, &mut rgba).unwrap();
        assert!(rgba[0] < 5 && rgba[4] > 250);
    }

    #[test]
    fn positioned_jpeg_block_with_only_dc_is_flat() {
        // 4:4:4, a block at (1,0) whose Y/Cb/Cr all have DC difference 0 and EOB.
        let mut w = Writer::new();
        w.put(8, 4);
        w.put(1, 8); // x
        w.put(0, 8); // y
        // Y: DC luminance category 0 = code "00", AC EOB = "1010".
        w.put(0b00, 2);
        w.put(0b1010, 4);
        // Cb, Cr: DC chrominance category 0 = "00", AC EOB = "00".
        w.put(0b00, 2);
        w.put(0b00, 2);
        w.put(0b00, 2);
        w.put(0b00, 2);
        w.put(9, 4);
        let mut rgba = vec![7u8; 16 * 8 * 4];
        let n = Decoder::new().decode(&frame(MODE_444, w.finish()), 16, 8, &mut rgba).unwrap();
        assert_eq!(n, 1);
        // Block 0 untouched, block 1 mid grey (Y=128 → 130 after the 1.164 scale).
        assert_eq!(rgba[0], 7);
        let g = &rgba[8 * 4..8 * 4 + 3];
        assert!(g.iter().all(|&v| (125..=135).contains(&v)), "{g:?}");
    }

    #[test]
    fn idct_of_a_dc_only_block_is_constant() {
        let mut coef = [0i32; 64];
        coef[0] = 16;
        let q = quant(&[1u8; 64]);
        let out = idct(&coef, &q);
        assert!(out.iter().all(|&v| v == out[0]));
        assert_eq!(out[0], 130); // 16 * 1 / 8 + 128
    }
}
