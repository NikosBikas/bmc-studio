//! Nuvoton "Yarkon" video decoder — Supermicro iKVM encoding 0x60.
//!
//! Written from a description of `YarkonVideoDecoder::Decode` (0x15b50),
//! `HextileDecoder` (0x14e00), `AssignRectColour` (0x14c80) and the two
//! unpackers `_RLE_Uncompress` (0x6270) and `_Huffman_Uncompress` (0xfa10)
//! in libiKVM64.jnilib; no code copied. The two unpackers follow the formats
//! of the public-domain-style "Basic Compression Library" (zlib licence),
//! re-implemented here from their description.
//!
//! Payload:
//!
//! * Byte 0 = 0xFE: RLE-packed. BE u32 packed size at 1, packed data at 9.
//! * Byte 0 = 0xFF: Huffman-packed. BE u32 packed size at 1, BE u32 unpacked
//!   size at 5, packed data at 9.
//! * Anything else: not packed.
//!
//! The (unpacked) stream is: byte 0 (0 = the whole screen changed), BE u16
//! tile count at 1, a BE u32 at 3 (not used by the viewer), then the tiles
//! from offset 7, each `[x, y, len (BE u16)]` + `len` bytes of RFB-style
//! Hextile data for the 16×16 tile at (x·16, y·16).
//!
//! Hextile: a sub-encoding byte — bit 0 raw (256 little-endian 16-bit
//! pixels follow), bit 1 background colour follows, bit 2 foreground colour
//! follows, bit 3 a subrectangle count follows, bit 4 each subrectangle
//! carries its own colour. A subrectangle is `[x<<4 | y, (w-1)<<4 | (h-1)]`.
//! Pixels are RGB 5-5-5 (bits 10-14 red, 5-9 green, 0-4 blue).
//!
//! Notes on the original: it resets background and foreground to black for
//! every tile, and its solid fills write each pixel's bytes 4 apart (a
//! stride bug that scatters fills), so Yarkon fills never displayed right
//! there. This decoder draws the fills as Hextile intends and keeps the
//! per-tile reset to black.

const TILE: usize = 16;

pub struct Decoder {
    scratch: Vec<u8>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

/// Basic-Compression-Library RLE: the first byte is the marker; `marker n`
/// with n ≤ 2 is n+1 literal markers; otherwise n (15 bits if its top bit is
/// set: `((n & 0x7f) << 8) | next`) and a symbol give n+1 copies of the symbol.
pub fn rle_unpack(input: &[u8], limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    if input.is_empty() {
        return out;
    }
    let marker = input[0];
    let mut i = 1;
    let byte = |i: usize| input.get(i).copied().unwrap_or(0);
    while i < input.len() && out.len() < limit {
        let s = input[i];
        i += 1;
        if s != marker {
            out.push(s);
            continue;
        }
        let mut n = byte(i) as usize;
        i += 1;
        if n <= 2 {
            out.extend(std::iter::repeat_n(marker, n + 1));
            continue;
        }
        if n & 0x80 != 0 {
            n = ((n & 0x7F) << 8) | byte(i) as usize;
            i += 1;
        }
        let sym = byte(i);
        i += 1;
        out.extend(std::iter::repeat_n(sym, n + 1));
    }
    out.truncate(limit);
    out
}

/// Basic-Compression-Library Huffman: bits are read most significant first.
/// The tree comes first, depth first: bit 1 = leaf followed by its 8-bit
/// symbol, bit 0 = inner node followed by its 0-branch and its 1-branch.
/// Then `out_len` symbols, each a walk from the root (0 = first child).
pub fn huffman_unpack(input: &[u8], out_len: usize) -> Result<Vec<u8>, String> {
    struct Reader<'a> {
        data: &'a [u8],
        pos: usize,
    }
    impl Reader<'_> {
        fn bit(&mut self) -> Option<u32> {
            let b = *self.data.get(self.pos / 8)?;
            let v = (b >> (7 - (self.pos % 8))) & 1;
            self.pos += 1;
            Some(v as u32)
        }
    }
    // Nodes: Leaf(symbol) or Inner(child0, child1).
    enum Node {
        Leaf(u8),
        Inner(usize, usize),
    }
    fn tree(r: &mut Reader, nodes: &mut Vec<Node>, depth: usize) -> Result<usize, String> {
        if depth > 256 || nodes.len() > 1024 {
            return Err("Huffman tree too deep".into());
        }
        let leaf = r.bit().ok_or("Huffman tree cut short")?;
        if leaf == 1 {
            let mut s = 0u32;
            for _ in 0..8 {
                s = (s << 1) | r.bit().ok_or("Huffman tree cut short")?;
            }
            nodes.push(Node::Leaf(s as u8));
            return Ok(nodes.len() - 1);
        }
        let at = nodes.len();
        nodes.push(Node::Inner(0, 0));
        let a = tree(r, nodes, depth + 1)?;
        let b = tree(r, nodes, depth + 1)?;
        nodes[at] = Node::Inner(a, b);
        Ok(at)
    }
    let mut out = Vec::with_capacity(out_len);
    if input.is_empty() {
        return Ok(out);
    }
    let mut r = Reader { data: input, pos: 0 };
    let mut nodes = Vec::new();
    let root = tree(&mut r, &mut nodes, 0)?;
    while out.len() < out_len {
        let mut n = root;
        loop {
            match nodes[n] {
                Node::Leaf(s) => {
                    out.push(s);
                    break;
                }
                Node::Inner(a, b) => match r.bit() {
                    Some(0) => n = a,
                    Some(_) => n = b,
                    None => return Ok(out), // ran out of input: keep what we have
                },
            }
        }
    }
    Ok(out)
}

fn be32(d: &[u8], at: usize) -> usize {
    match d.get(at..at + 4) {
        Some(b) => u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize,
        None => 0,
    }
}

#[inline]
fn rgb555(lo: u8, hi: u8) -> [u8; 4] {
    let v = u16::from_le_bytes([lo, hi]) as u32;
    let five = |c: u32| ((c << 3) | (c >> 2)) as u8;
    [five((v >> 10) & 31), five((v >> 5) & 31), five(v & 31), 255]
}

struct Screen<'a> {
    rgba: &'a mut [u8],
    width: usize,
    height: usize,
}

impl Screen<'_> {
    fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, c: [u8; 4]) {
        for yy in y..(y + h).min(self.height) {
            for xx in x..(x + w).min(self.width) {
                let o = (yy * self.width + xx) * 4;
                self.rgba[o..o + 4].copy_from_slice(&c);
            }
        }
    }
}

impl Decoder {
    pub fn new() -> Self {
        Decoder { scratch: Vec::new() }
    }

    /// Decode one frame payload into `rgba` (`width * height * 4`, kept
    /// between frames). Returns the number of tiles drawn.
    pub fn decode(&mut self, data: &[u8], width: usize, height: usize, rgba: &mut [u8]) -> Result<usize, String> {
        if data.is_empty() {
            return Err("Yarkon frame is empty".into());
        }
        if rgba.len() < width * height * 4 {
            return Err("screen buffer smaller than the picture".into());
        }
        // The native unpack buffer is 5 MiB; never grow past that.
        const MAX_UNPACKED: usize = 0x50_0000;
        let stream: &[u8] = match data[0] {
            0xFE => {
                let packed = be32(data, 1);
                let src = data.get(9..).unwrap_or(&[]);
                self.scratch = rle_unpack(&src[..packed.min(src.len())], MAX_UNPACKED);
                &self.scratch
            }
            0xFF => {
                let packed = be32(data, 1);
                let unpacked = be32(data, 5).min(MAX_UNPACKED);
                let src = data.get(9..).unwrap_or(&[]);
                self.scratch = huffman_unpack(&src[..packed.min(src.len())], unpacked)?;
                &self.scratch
            }
            _ => data,
        };
        if stream.len() < 7 {
            return Err("Yarkon frame shorter than its header".into());
        }
        let count = u16::from_be_bytes([stream[1], stream[2]]) as usize;
        let mut screen = Screen { rgba, width, height };
        let mut at = 7;
        let mut drawn = 0;
        for _ in 0..count {
            let Some(h) = stream.get(at..at + 4) else { break };
            let (tx, ty) = (h[0] as usize, h[1] as usize);
            let len = u16::from_be_bytes([h[2], h[3]]) as usize;
            at += 4;
            let end = (at + len).min(stream.len());
            hextile(&stream[at..end], tx * TILE, ty * TILE, &mut screen);
            at += len;
            drawn += 1;
        }
        Ok(drawn)
    }
}

/// One 16×16 Hextile tile at pixel (x0, y0).
fn hextile(t: &[u8], x0: usize, y0: usize, s: &mut Screen) {
    let Some(&flags) = t.first() else { return };
    let get = |i: usize| t.get(i).copied().unwrap_or(0);
    if flags & 1 != 0 {
        for i in 0..TILE * TILE {
            let (x, y) = (x0 + i % TILE, y0 + i / TILE);
            if x < s.width && y < s.height {
                let o = (y * s.width + x) * 4;
                s.rgba[o..o + 4].copy_from_slice(&rgb555(get(1 + 2 * i), get(2 + 2 * i)));
            }
        }
        return;
    }
    let mut i = 1;
    let mut bg = rgb555(0, 0);
    if flags & 2 != 0 {
        bg = rgb555(get(i), get(i + 1));
        i += 2;
    }
    s.fill(x0, y0, TILE, TILE, bg);
    let mut fg = rgb555(0, 0);
    if flags & 4 != 0 {
        fg = rgb555(get(i), get(i + 1));
        i += 2;
    }
    if flags & 8 == 0 {
        return;
    }
    let n = get(i);
    i += 1;
    for _ in 0..n {
        if i >= t.len() {
            break;
        }
        let mut c = fg;
        if flags & 16 != 0 {
            c = rgb555(get(i), get(i + 1));
            i += 2;
        }
        let (xy, wh) = (get(i), get(i + 1));
        i += 2;
        let (sx, sy) = ((xy >> 4) as usize, (xy & 15) as usize);
        let (sw, sh) = ((wh >> 4) as usize + 1, (wh & 15) as usize + 1);
        let w = sw.min(TILE - sx);
        let h = sh.min(TILE - sy);
        s.fill(x0 + sx, y0 + sy, w, h, c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: u16 = 0x7C00;
    const BLUE: u16 = 0x001F;
    const WHITE: u16 = 0x7FFF;

    fn stream(tiles: &[(u8, u8, Vec<u8>)]) -> Vec<u8> {
        let mut s = vec![1u8];
        s.extend_from_slice(&(tiles.len() as u16).to_be_bytes());
        s.extend_from_slice(&[0, 0, 0, 0]);
        for (x, y, body) in tiles {
            s.extend_from_slice(&[*x, *y]);
            s.extend_from_slice(&(body.len() as u16).to_be_bytes());
            s.extend_from_slice(body);
        }
        s
    }

    fn px(buf: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
        let o = (y * w + x) * 4;
        [buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]
    }

    fn solid_with_subrect() -> Vec<u8> {
        // Background blue, foreground red, one subrect at (2,3) size 4x5.
        let mut t = vec![2 | 4 | 8];
        t.extend_from_slice(&BLUE.to_le_bytes());
        t.extend_from_slice(&RED.to_le_bytes());
        t.push(1);
        t.extend_from_slice(&[(2 << 4) | 3, (3 << 4) | 4]);
        t
    }

    #[test]
    fn hextile_background_and_subrect() {
        let data = stream(&[(1, 0, solid_with_subrect())]);
        let mut rgba = vec![0u8; 32 * 16 * 4];
        assert_eq!(Decoder::new().decode(&data, 32, 16, &mut rgba).unwrap(), 1);
        assert_eq!(px(&rgba, 32, 16, 0), [0, 0, 255, 255]);
        assert_eq!(px(&rgba, 32, 18, 3), [255, 0, 0, 255]);
        assert_eq!(px(&rgba, 32, 21, 7), [255, 0, 0, 255]);
        assert_eq!(px(&rgba, 32, 22, 7), [0, 0, 255, 255]);
        assert_eq!(px(&rgba, 32, 21, 8), [0, 0, 255, 255]);
        assert_eq!(px(&rgba, 32, 0, 0), [0, 0, 0, 0]); // tile (0,0) untouched
    }

    #[test]
    fn hextile_raw_and_coloured_subrects() {
        let mut raw = vec![1u8];
        for i in 0..256u16 {
            raw.extend_from_slice(&(if i % 2 == 0 { WHITE } else { 0 }).to_le_bytes());
        }
        let mut coloured = vec![8 | 16, 2];
        coloured.extend_from_slice(&RED.to_le_bytes());
        coloured.extend_from_slice(&[0x00, 0x00]); // (0,0) 1x1
        coloured.extend_from_slice(&BLUE.to_le_bytes());
        coloured.extend_from_slice(&[0xFF, 0x00]); // (15,15) 1x1
        let data = stream(&[(0, 0, raw), (0, 1, coloured)]);
        let mut rgba = vec![0u8; 16 * 32 * 4];
        Decoder::new().decode(&data, 16, 32, &mut rgba).unwrap();
        assert_eq!(px(&rgba, 16, 0, 0), [255, 255, 255, 255]);
        assert_eq!(px(&rgba, 16, 1, 0), [0, 0, 0, 255]);
        assert_eq!(px(&rgba, 16, 0, 16), [255, 0, 0, 255]);
        assert_eq!(px(&rgba, 16, 15, 31), [0, 0, 255, 255]);
        assert_eq!(px(&rgba, 16, 5, 20), [0, 0, 0, 255]); // background defaults to black
    }

    /// Mirror of the BCL RLE packer, enough to build test input.
    fn rle_pack(src: &[u8], marker: u8) -> Vec<u8> {
        let mut out = vec![marker];
        let mut i = 0;
        while i < src.len() {
            let s = src[i];
            let mut n = 1;
            while i + n < src.len() && src[i + n] == s && n < 0x7FFF {
                n += 1;
            }
            if s == marker {
                // Markers are always run-coded.
                let mut left = n;
                while left > 0 {
                    let k = left.min(3);
                    out.extend_from_slice(&[marker, (k - 1) as u8]);
                    left -= k;
                }
            } else if n >= 4 {
                let c = n - 1;
                if c >= 0x80 {
                    out.extend_from_slice(&[marker, 0x80 | (c >> 8) as u8, c as u8, s]);
                } else {
                    out.extend_from_slice(&[marker, c as u8, s]);
                }
            } else {
                out.extend(std::iter::repeat_n(s, n));
            }
            i += n;
        }
        out
    }

    #[test]
    fn rle_round_trip_and_wrapped_frame() {
        let src: Vec<u8> = [vec![0xAB; 300], vec![1, 2, 3], vec![0x99; 5], vec![0, 0, 7]].concat();
        let packed = rle_pack(&src, 0x99);
        assert_eq!(rle_unpack(&packed, 1 << 20), src);

        let plain = stream(&[(0, 0, solid_with_subrect())]);
        let packed = rle_pack(&plain, 0xF0);
        let mut data = vec![0xFE];
        data.extend_from_slice(&(packed.len() as u32).to_be_bytes());
        data.extend_from_slice(&(plain.len() as u32).to_be_bytes());
        data.extend_from_slice(&packed);
        let mut rgba = vec![0u8; 16 * 16 * 4];
        assert_eq!(Decoder::new().decode(&data, 16, 16, &mut rgba).unwrap(), 1);
        assert_eq!(px(&rgba, 16, 3, 4), [255, 0, 0, 255]);
    }

    struct BitWriter {
        out: Vec<u8>,
        n: usize,
    }
    impl BitWriter {
        fn put(&mut self, v: u32, bits: u32) {
            for i in (0..bits).rev() {
                if self.n.is_multiple_of(8) {
                    self.out.push(0);
                }
                let b = ((v >> i) & 1) as u8;
                *self.out.last_mut().unwrap() |= b << (7 - self.n % 8);
                self.n += 1;
            }
        }
    }

    #[test]
    fn huffman_tree_and_symbols() {
        // Tree: inner(leaf 'A', inner(leaf 'B', leaf 'C')) -> A=0, B=10, C=11.
        let mut w = BitWriter { out: Vec::new(), n: 0 };
        w.put(0, 1);
        w.put(1, 1);
        w.put(b'A' as u32, 8);
        w.put(0, 1);
        w.put(1, 1);
        w.put(b'B' as u32, 8);
        w.put(1, 1);
        w.put(b'C' as u32, 8);
        for code in [(0, 1), (0b10, 2), (0b11, 2), (0, 1), (0b11, 2)] {
            w.put(code.0, code.1);
        }
        assert_eq!(huffman_unpack(&w.out, 5).unwrap(), b"ABCAC".to_vec());
        // A single-leaf tree repeats its symbol without reading bits.
        let mut w = BitWriter { out: Vec::new(), n: 0 };
        w.put(1, 1);
        w.put(0x42, 8);
        assert_eq!(huffman_unpack(&w.out, 3).unwrap(), vec![0x42; 3]);
    }

    #[test]
    fn huffman_wrapped_frame() {
        // Encode every byte with a fixed 8-bit code: a full binary tree of depth 8.
        fn full_tree(w: &mut BitWriter, depth: u32, prefix: u32) {
            if depth == 8 {
                w.put(1, 1);
                w.put(prefix, 8);
            } else {
                w.put(0, 1);
                full_tree(w, depth + 1, prefix << 1);
                full_tree(w, depth + 1, (prefix << 1) | 1);
            }
        }
        let plain = stream(&[(0, 0, solid_with_subrect())]);
        let mut w = BitWriter { out: Vec::new(), n: 0 };
        full_tree(&mut w, 0, 0);
        for &b in &plain {
            w.put(b as u32, 8);
        }
        let mut data = vec![0xFF];
        data.extend_from_slice(&(w.out.len() as u32).to_be_bytes());
        data.extend_from_slice(&(plain.len() as u32).to_be_bytes());
        data.extend_from_slice(&w.out);
        let mut rgba = vec![0u8; 16 * 16 * 4];
        Decoder::new().decode(&data, 16, 16, &mut rgba).unwrap();
        assert_eq!(px(&rgba, 16, 0, 0), [0, 0, 255, 255]);
        assert_eq!(px(&rgba, 16, 2, 3), [255, 0, 0, 255]);
    }

    #[test]
    fn truncated_input_does_not_panic() {
        let mut data = stream(&[(0, 0, solid_with_subrect())]);
        data.truncate(10);
        let mut rgba = vec![0u8; 16 * 16 * 4];
        assert!(Decoder::new().decode(&data, 16, 16, &mut rgba).is_ok());
        assert!(Decoder::new().decode(&[0xFF, 0, 0, 0, 9, 0, 0, 0, 9, 0], 16, 16, &mut rgba).is_err());
        assert!(Decoder::new().decode(&[], 16, 16, &mut rgba).is_err());
    }
}
