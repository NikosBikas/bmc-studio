//! ServerEngines/Emulex Pilot3 video decoder — Supermicro iKVM encoding 0x61.
//!
//! Written from a description of `Pilot3VideoDecoder::Decode` (0x16000) and
//! `ConvertVierwerPixelFormat` (0x180b0) in libiKVM64.jnilib, cross-checked
//! against the public notes of the MIT-licensed ATENtion viewer; no code
//! copied.
//!
//! Payload: a 10-byte header — byte 0 frame mode (1 = full frame, otherwise
//! tiles), byte 1 `enc` (bytes per pixel class: 1 palette, 2 16-bit, 4 32-bit,
//! 5 palette), byte 2 `sub`, bytes 6..10 big-endian total length. When
//! `enc == 5`, or `enc == 1 && sub == 0`, a 1024-byte palette (256 × B,G,R,x)
//! follows and replaces the kept one; the data starts after it.
//!
//! Full frames (0x16133):
//! * `sub == 2`: 4-bit palette indices, two pixels a byte, low nibble first.
//! * `sub` other than 0/2: VGA text — (char, attribute) cells for an 80-column
//!   screen, then an 8 KiB font (256 glyphs × 32 bytes, 16 rows used), drawn
//!   8×16, white on black (0x16e71).
//! * `sub == 0`, `enc == 2` / `enc == 4`: run-length packed bit planes —
//!   16 resp. 32 planes of `width·height/8` bytes each — turned back into
//!   16-bit pixels (plane p = bit 15−p) resp. 32-bit pixels (blue = planes
//!   8..15, green = planes 0..7, red = planes 24..31, MSB first).
//! * `sub == 0`, `enc == 1`: 8-bit palette indices.
//!
//! Tile updates (0x16552): little-endian u16 count, then per tile
//! `[row, col, w, h]`, then the tile data from offset 4 + 4·count. With
//! `enc` 2 or 4 every tile is its own run of packed chunks holding
//! `w·h·enc` bytes of planes; otherwise (`enc == 1`) tiles are raw palette
//! indices, `w·w` bytes each. A tile always covers the 32×32 block at
//! (col·32, row·32), pixel `i` of the tile at (i mod 32, i div 32); pixels
//! past `w·h` are black.
//!
//! Packing (0x161d0): from a 4-aligned position, a little-endian u32 chunk
//! size, then codes — `AA v` = 3 × v, `55 00` = 55, `55 01` = AA,
//! `55 n v` = (n+1) × v, other bytes literal; the last byte of a chunk is
//! always literal. Chunks follow each other at 4-aligned positions.
//!
//! 16-bit pixels: the native library unpacks them as RGB 5-6-5 (0x181fb);
//! [`Decoder::rgb565`] keeps that by default and can be switched to 5-5-5.

pub const TILE: usize = 32;
const HEADER: usize = 10;
const PALETTE: usize = 1024;
const FONT: usize = 0x2000;
const TEXT_COLUMNS: usize = 80;

pub struct Decoder {
    /// The palette is kept from frame to frame (only some frames carry one).
    palette: [u8; PALETTE],
    /// Unpack 16-bit pixels as RGB 5-6-5 like the native library (default
    /// true); false = RGB 5-5-5.
    pub rgb565: bool,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

/// Undo the chunked run-length packing starting at `*pos` until `need` bytes
/// are produced or the input (`data[..end]`) is used up.
fn unpack(data: &[u8], pos: &mut usize, end: usize, need: usize, out: &mut Vec<u8>) {
    let end = end.min(data.len());
    let at = |i: usize| data.get(i).copied().unwrap_or(0);
    let (mut size, mut used, mut header) = (0usize, 0usize, true);
    while out.len() < need {
        if header {
            *pos = (*pos + 3) & !3;
            if *pos + 4 > end {
                return;
            }
            size = u32::from_le_bytes([data[*pos], data[*pos + 1], data[*pos + 2], data[*pos + 3]]) as usize;
            *pos += 4;
            used = 0;
            if size == 0 {
                continue;
            }
            header = false;
        }
        if *pos >= end {
            return;
        }
        let b = data[*pos];
        let left = need - out.len();
        if used + 1 == size {
            out.push(b);
            *pos += 1;
            used += 1;
        } else if b == 0xAA {
            out.extend(std::iter::repeat_n(at(*pos + 1), 3.min(left)));
            *pos += 2;
            used += 2;
        } else if b == 0x55 {
            match at(*pos + 1) {
                0 => {
                    out.push(0x55);
                    *pos += 2;
                    used += 2;
                }
                1 => {
                    out.push(0xAA);
                    *pos += 2;
                    used += 2;
                }
                n => {
                    out.extend(std::iter::repeat_n(at(*pos + 2), (n as usize + 1).min(left)));
                    *pos += 3;
                    used += 3;
                }
            }
        } else {
            out.push(b);
            *pos += 1;
            used += 1;
        }
        if used >= size {
            header = true;
        }
    }
}

impl Decoder {
    pub fn new() -> Self {
        Decoder { palette: [0; PALETTE], rgb565: true }
    }

    fn pal(&self, i: usize) -> [u8; 4] {
        let p = &self.palette[i * 4..i * 4 + 4];
        [p[2], p[1], p[0], 255]
    }

    fn rgb16(&self, v: u16) -> [u8; 4] {
        let v = v as u32;
        let five = |c: u32| ((c << 3) | (c >> 2)) as u8;
        if self.rgb565 {
            let g = (v >> 5) & 63;
            [five((v >> 11) & 31), ((g << 2) | (g >> 4)) as u8, five(v & 31), 255]
        } else {
            [five((v >> 10) & 31), five((v >> 5) & 31), five(v & 31), 255]
        }
    }

    /// Bit planes (`enc` 2 → 16 planes, 4 → 32 planes) back to RGBA pixels.
    fn planes_to_pixels(&self, planes: &[u8], pixels: usize, enc: u8, out: &mut [[u8; 4]]) {
        let stride = pixels / 8;
        let bit = |p: usize, i: usize| -> u32 {
            planes.get(p * stride + i / 8).map_or(0, |b| ((b >> (i % 8)) & 1) as u32)
        };
        // Eight planes from `base`, the first one the most significant bit.
        let byte = |base: usize, i: usize| -> u8 { (0..8).fold(0u32, |v, k| (v << 1) | bit(base + k, i)) as u8 };
        for (i, px) in out.iter_mut().enumerate().take(pixels) {
            *px = if enc == 4 {
                [byte(24, i), byte(0, i), byte(8, i), 255]
            } else {
                self.rgb16(u16::from_be_bytes([byte(0, i), byte(8, i)]))
            };
        }
    }

    /// Decode one frame payload into `rgba` (`width * height * 4`, kept
    /// between frames). Returns the number of blocks drawn: 32×32 tiles, or
    /// for a full frame the 32×32 blocks of the whole screen.
    pub fn decode(&mut self, data: &[u8], width: usize, height: usize, rgba: &mut [u8]) -> Result<usize, String> {
        if data.len() < HEADER {
            return Err("Pilot3 frame shorter than its header".into());
        }
        if rgba.len() < width * height * 4 {
            return Err("screen buffer smaller than the picture".into());
        }
        let (mode, enc, sub) = (data[0], data[1], data[2]);
        let total = u32::from_be_bytes([data[6], data[7], data[8], data[9]]) as usize;
        let has_palette = (enc == 1 && sub == 0) || enc == 5;
        let start = if has_palette { HEADER + PALETTE } else { HEADER };
        if has_palette {
            let p = data.get(HEADER..HEADER + PALETTE).ok_or("Pilot3 palette cut short")?;
            self.palette.copy_from_slice(p);
        }
        let body = data.get(start..).unwrap_or(&[]);
        let len = total.saturating_sub(start).min(body.len());
        let body = &body[..len];

        if mode == 1 {
            self.full_frame(body, enc, sub, width, height, rgba);
            return Ok(width.div_ceil(TILE) * height.div_ceil(TILE));
        }
        if body.len() < 2 {
            return Ok(0);
        }
        Ok(self.tiles(body, enc, width, height, rgba))
    }

    fn full_frame(&self, body: &[u8], enc: u8, sub: u8, width: usize, height: usize, rgba: &mut [u8]) {
        let pixels = width * height;
        let mut out = vec![[0u8, 0, 0, 255]; pixels];
        if sub == 2 {
            for (i, px) in out.iter_mut().enumerate() {
                if let Some(&b) = body.get(i / 2) {
                    *px = self.pal(((b >> ((i % 2) * 4)) & 15) as usize);
                }
            }
        } else if sub != 0 {
            text(body, width, height, &mut out);
        } else if enc == 2 || enc == 4 {
            let need = pixels / 8 * if enc == 4 { 32 } else { 16 };
            let mut planes = Vec::with_capacity(need);
            unpack(body, &mut 0, body.len(), need, &mut planes);
            self.planes_to_pixels(&planes, pixels, enc, &mut out);
        } else if enc == 1 {
            for (px, &b) in out.iter_mut().zip(body) {
                *px = self.pal(b as usize);
            }
        } else {
            return; // nothing the original can show either
        }
        for (i, px) in out.iter().enumerate() {
            rgba[i * 4..i * 4 + 4].copy_from_slice(px);
        }
    }

    fn tiles(&self, body: &[u8], enc: u8, width: usize, height: usize, rgba: &mut [u8]) -> usize {
        let count = u16::from_le_bytes([body[0], body[1]]) as usize;
        let mut pos = 4 + 4 * count;
        let mut drawn = 0;
        let mut planes = Vec::with_capacity(TILE * TILE * 4);
        let mut px = [[0u8, 0, 0, 255]; TILE * TILE];
        for t in 0..count {
            let Some(h) = body.get(2 + 4 * t..6 + 4 * t) else { break };
            let (row, col, tw, th) = (h[0] as usize, h[1] as usize, h[2] as usize, h[3] as usize);
            let n = (tw * th).min(TILE * TILE);
            px.fill([0, 0, 0, 255]);
            match enc {
                2 | 4 => {
                    planes.clear();
                    let need = (tw * th * enc as usize).min(TILE * TILE * 4);
                    if need == 0 {
                        continue;
                    }
                    unpack(body, &mut pos, body.len(), need, &mut planes);
                    self.planes_to_pixels(&planes, n, enc, &mut px);
                }
                1 => {
                    let size = tw * tw;
                    let Some(src) = body.get(pos..pos + size) else { break };
                    for (p, &b) in px.iter_mut().zip(src.iter().take(n)) {
                        *p = self.pal(b as usize);
                    }
                    pos += size;
                }
                _ => continue,
            }
            let (x0, y0) = (col * TILE, row * TILE);
            for (i, c) in px.iter().enumerate() {
                let (x, y) = (x0 + i % TILE, y0 + i / TILE);
                if x < width && y < height {
                    let o = (y * width + x) * 4;
                    rgba[o..o + 4].copy_from_slice(c);
                }
            }
            drawn += 1;
        }
        drawn
    }
}

/// VGA text screen: (char, attribute) cells, then the 8 KiB font.
fn text(body: &[u8], width: usize, height: usize, out: &mut [[u8; 4]]) {
    if body.len() < FONT {
        return;
    }
    let cells = (body.len() - FONT) / 2;
    let font = &body[(body.len() - FONT) & !1..];
    for c in 0..cells {
        let ch = body[c * 2] as usize;
        let (cx, cy) = ((c % TEXT_COLUMNS) * 8, (c / TEXT_COLUMNS) * 16);
        for r in 0..16 {
            let bits = font.get(ch * 32 + r).copied().unwrap_or(0);
            for b in 0..8 {
                let (x, y) = (cx + b, cy + r);
                if bits & (0x80 >> b) != 0 && x < width && y < height {
                    out[y * width + x] = [255, 255, 255, 255];
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One packed chunk carrying `raw` with every byte literal (55/AA escaped),
    /// padded to a 4-byte boundary.
    fn pack(raw: &[u8]) -> Vec<u8> {
        let mut codes = Vec::new();
        for &b in raw {
            match b {
                0x55 => codes.extend_from_slice(&[0x55, 0]),
                0xAA => codes.extend_from_slice(&[0x55, 1]),
                _ => codes.push(b),
            }
        }
        let mut out = (codes.len() as u32).to_le_bytes().to_vec();
        out.extend(codes);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
        out
    }

    fn frame(mode: u8, enc: u8, sub: u8, palette: Option<&[u8; PALETTE]>, body: &[u8]) -> Vec<u8> {
        let mut f = vec![mode, enc, sub, 0, 0, 0];
        let total = HEADER + palette.map_or(0, |_| PALETTE) + body.len();
        f.extend_from_slice(&(total as u32).to_be_bytes());
        if let Some(p) = palette {
            f.extend_from_slice(p);
        }
        f.extend_from_slice(body);
        f
    }

    /// Planes for pixels given as (planes-bit-index → value) callbacks.
    fn to_planes(pixels: usize, planes: usize, bit: impl Fn(usize, usize) -> bool) -> Vec<u8> {
        let stride = pixels / 8;
        let mut out = vec![0u8; planes * stride];
        for p in 0..planes {
            for i in 0..pixels {
                if bit(p, i) {
                    out[p * stride + i / 8] |= 1 << (i % 8);
                }
            }
        }
        out
    }

    fn px(buf: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
        let o = (y * w + x) * 4;
        [buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]
    }

    #[test]
    fn unpack_codes() {
        // Chunk 1: AA 07 -> 07 07 07; 55 04 09 -> 5 × 09; 55 00 -> 55; the
        // last byte (AA) of a chunk is a literal.
        let mut data = 8u32.to_le_bytes().to_vec();
        data.extend_from_slice(&[0xAA, 7, 0x55, 4, 9, 0x55, 0, 0xAA]);
        // Chunk 2: 55 01 -> AA, then a literal; 3 bytes, so one byte of padding.
        data.extend_from_slice(&3u32.to_le_bytes());
        data.extend_from_slice(&[0x55, 1, 0x42, 0xEE]);
        // Chunk 3: a single byte, literal even though it is 55.
        data.extend_from_slice(&1u32.to_le_bytes());
        data.push(0x55);
        let mut out = Vec::new();
        unpack(&data, &mut 0, data.len(), 100, &mut out);
        assert_eq!(out, vec![7, 7, 7, 9, 9, 9, 9, 9, 0x55, 0xAA, 0xAA, 0x42, 0x55]);
        // The output limit stops early.
        let mut out = Vec::new();
        unpack(&data, &mut 0, data.len(), 4, &mut out);
        assert_eq!(out, vec![7, 7, 7, 9]);
    }

    #[test]
    fn full_frame_32bit_planes() {
        // 8x2 screen; pixel i = (R = i*16, G = 255 - i, B = 0x55 ^ i).
        let (w, h) = (8, 2);
        let n = w * h;
        let colour = |i: usize| [(i * 16) as u8, (255 - i) as u8, (0x55 ^ i) as u8];
        let planes = to_planes(n, 32, |p, i| {
            let c = colour(i);
            let (v, k) = match p {
                0..=7 => (c[1], p),
                8..=15 => (c[2], p - 8),
                24..=31 => (c[0], p - 24),
                _ => return false,
            };
            v & (0x80 >> k) != 0
        });
        let data = frame(1, 4, 0, None, &pack(&planes));
        let mut rgba = vec![0u8; n * 4];
        Decoder::new().decode(&data, w, h, &mut rgba).unwrap();
        for i in 0..n {
            let c = colour(i);
            assert_eq!(px(&rgba, w, i % w, i / w), [c[0], c[1], c[2], 255], "pixel {i}");
        }
    }

    #[test]
    fn full_frame_16bit_planes_both_layouts() {
        let (w, h) = (8, 1);
        let values: [u16; 8] = [0xF800, 0x07E0, 0x001F, 0xFFFF, 0, 0x7C00, 0x03E0, 0x8000];
        let planes = to_planes(8, 16, |p, i| values[i] & (0x8000 >> p) != 0);
        let data = frame(1, 2, 0, None, &pack(&planes));
        let mut rgba = vec![0u8; w * h * 4];
        let mut d = Decoder::new();
        d.decode(&data, w, h, &mut rgba).unwrap();
        assert_eq!(px(&rgba, w, 0, 0), [255, 0, 0, 255]);
        assert_eq!(px(&rgba, w, 1, 0), [0, 255, 0, 255]);
        assert_eq!(px(&rgba, w, 2, 0), [0, 0, 255, 255]);
        assert_eq!(px(&rgba, w, 3, 0), [255, 255, 255, 255]);
        d.rgb565 = false;
        d.decode(&data, w, h, &mut rgba).unwrap();
        assert_eq!(px(&rgba, w, 5, 0), [255, 0, 0, 255]);
        assert_eq!(px(&rgba, w, 6, 0), [0, 255, 0, 255]);
    }

    fn palette() -> [u8; PALETTE] {
        let mut p = [0u8; PALETTE];
        p[4..8].copy_from_slice(&[0xFF, 0, 0, 0]); // 1 = blue (B,G,R,x)
        p[8..12].copy_from_slice(&[0, 0, 0xFF, 0]); // 2 = red
        p[0x3FC..0x400].copy_from_slice(&[1, 2, 3, 0]); // 255
        p
    }

    #[test]
    fn palette_frames_and_kept_palette() {
        let pal = palette();
        let mut d = Decoder::new();
        let mut rgba = vec![0u8; 4 * 4];
        // 8-bit indices, palette included (enc 1, sub 0).
        d.decode(&frame(1, 1, 0, Some(&pal), &[1, 2, 255, 0]), 4, 1, &mut rgba).unwrap();
        assert_eq!(px(&rgba, 4, 0, 0), [0, 0, 255, 255]);
        assert_eq!(px(&rgba, 4, 1, 0), [255, 0, 0, 255]);
        assert_eq!(px(&rgba, 4, 2, 0), [3, 2, 1, 255]);
        // 4-bit indices (sub 2) reuse the kept palette: low nibble first.
        d.decode(&frame(1, 0, 2, None, &[0x21, 0x12]), 4, 1, &mut rgba).unwrap();
        assert_eq!(px(&rgba, 4, 0, 0), [0, 0, 255, 255]);
        assert_eq!(px(&rgba, 4, 1, 0), [255, 0, 0, 255]);
        assert_eq!(px(&rgba, 4, 2, 0), [255, 0, 0, 255]);
        assert_eq!(px(&rgba, 4, 3, 0), [0, 0, 255, 255]);
    }

    #[test]
    fn tiles_are_32x32_blocks() {
        // 64x40 screen, one 32-bit tile at row 1 col 1 (clipped to 32x8), all green.
        let n = TILE * TILE;
        let planes = to_planes(n, 32, |p, _| p < 8);
        let mut body = 1u16.to_le_bytes().to_vec();
        body.extend_from_slice(&[1, 1, 32, 32]);
        body.extend_from_slice(&[0, 0]); // to offset 4 + 4·count
        body.extend(pack(&planes));
        let data = frame(0, 4, 0, None, &body);
        let mut rgba = vec![9u8; 64 * 40 * 4];
        assert_eq!(Decoder::new().decode(&data, 64, 40, &mut rgba).unwrap(), 1);
        assert_eq!(px(&rgba, 64, 32, 32), [0, 255, 0, 255]);
        assert_eq!(px(&rgba, 64, 63, 39), [0, 255, 0, 255]);
        assert_eq!(px(&rgba, 64, 31, 32), [9, 9, 9, 9]);
        assert_eq!(px(&rgba, 64, 32, 31), [9, 9, 9, 9]);
    }

    #[test]
    fn two_16bit_tiles_each_start_a_new_chunk() {
        let n = TILE * TILE;
        let red = to_planes(n, 16, |p, _| 0xF800u16 & (0x8000 >> p) != 0);
        let blue = to_planes(n, 16, |p, _| 0x001Fu16 & (0x8000 >> p) != 0);
        let mut body = 2u16.to_le_bytes().to_vec();
        body.extend_from_slice(&[0, 0, 32, 32, 0, 1, 32, 32]);
        body.extend_from_slice(&[0, 0]);
        body.extend(pack(&red));
        body.extend(pack(&blue));
        let data = frame(0, 2, 0, None, &body);
        let mut rgba = vec![0u8; 64 * 32 * 4];
        assert_eq!(Decoder::new().decode(&data, 64, 32, &mut rgba).unwrap(), 2);
        assert_eq!(px(&rgba, 64, 5, 5), [255, 0, 0, 255]);
        assert_eq!(px(&rgba, 64, 40, 31), [0, 0, 255, 255]);
    }

    #[test]
    fn partial_tile_fills_the_rest_black() {
        // An 8-bit palette tile of 4x4 = 16 pixels (w·w bytes) in a 32x32 block.
        let pal = palette();
        let mut d = Decoder::new();
        let mut rgba = vec![0u8; 4];
        d.decode(&frame(1, 1, 0, Some(&pal), &[0]), 1, 1, &mut rgba).unwrap(); // load palette
        let mut body = 1u16.to_le_bytes().to_vec();
        body.extend_from_slice(&[0, 0, 4, 4, 0, 0]);
        body.extend(std::iter::repeat_n(2u8, 16));
        let data = frame(0, 1, 1, None, &body); // sub 1: no palette in tile frames
        let mut rgba = vec![7u8; 32 * 32 * 4];
        assert_eq!(d.decode(&data, 32, 32, &mut rgba).unwrap(), 1);
        assert_eq!(px(&rgba, 32, 15, 0), [255, 0, 0, 255]); // pixel 15 = (15, 0)
        assert_eq!(px(&rgba, 32, 16, 0), [0, 0, 0, 255]);
        assert_eq!(px(&rgba, 32, 0, 1), [0, 0, 0, 255]);
    }

    #[test]
    fn text_mode_draws_glyphs_white_on_black() {
        // Two cells: 'A' at column 0 and 'B' at column 1; glyph 'A' = top row full.
        let mut body = vec![b'A', 7, b'B', 7];
        let mut font = vec![0u8; FONT];
        font[b'A' as usize * 32] = 0xFF;
        font[b'B' as usize * 32 + 15] = 0x81;
        body.extend(font);
        let data = frame(1, 1, 1, None, &body);
        let mut rgba = vec![9u8; 16 * 16 * 4];
        Decoder::new().decode(&data, 16, 16, &mut rgba).unwrap();
        assert_eq!(px(&rgba, 16, 3, 0), [255, 255, 255, 255]);
        assert_eq!(px(&rgba, 16, 3, 1), [0, 0, 0, 255]);
        assert_eq!(px(&rgba, 16, 8, 15), [255, 255, 255, 255]);
        assert_eq!(px(&rgba, 16, 9, 15), [0, 0, 0, 255]);
        assert_eq!(px(&rgba, 16, 15, 15), [255, 255, 255, 255]);
    }

    #[test]
    fn hostile_input_is_safe() {
        let mut d = Decoder::new();
        let mut rgba = vec![0u8; 64 * 64 * 4];
        assert!(d.decode(&[1, 4, 0], 64, 64, &mut rgba).is_err());
        // Palette promised but missing.
        assert!(d.decode(&frame(1, 5, 0, None, &[1, 2]), 64, 64, &mut rgba).is_err());
        // Tile count far beyond the data; chunk sizes pointing past the end.
        let mut body = 0xFFFFu16.to_le_bytes().to_vec();
        body.extend_from_slice(&[0, 0, 255, 255, 0, 0, 0xFF, 0xFF, 0xFF, 0x7F, 0xAA]);
        assert!(d.decode(&frame(0, 4, 0, None, &body), 64, 64, &mut rgba).is_ok());
        assert!(d.decode(&frame(1, 4, 0, None, &body), 64, 64, &mut rgba).is_ok());
    }
}
