//! Nuvoton/Winbond WPCM450 ("Hermon") video decoder — Supermicro iKVM encoding 0x59.
//!
//! Written from a description of `HermonVideoDecoder::Decode` (0x12a90) in
//! libiKVM64.jnilib and from public protocol notes of other viewers; no code
//! copied. The iKVM Java side names encoding 89 `PlatformInfo.WPCM450`.
//!
//! Payload layout (all multi-byte header fields big-endian):
//!
//! | offset | size | meaning                                                   |
//! |--------|------|-----------------------------------------------------------|
//! | 0      | 1    | 1 = full raw frame, anything else = list of 16×16 tiles  |
//! | 1      | 1    | 0 = 16 bits per pixel, otherwise 8 bits per pixel         |
//! | 2      | 4    | tile count (tiles only; a constant in full frames)        |
//! | 6      | 4    | total length including this 10-byte header               |
//! | 10     | …    | pixels                                                    |
//!
//! * Full frame: pixels in raster order, the screen width as the stride
//!   (the native code just copies them over the frame buffer, 0x13990).
//! * Tiles: each is 4 unused bytes, the tile **row** (byte 4), the tile
//!   **column** (byte 5) and 16×16 pixels, drawn at (col·16, row·16)
//!   (0x12d24..0x13905).
//! * 16-bit pixels are little-endian. Boards answer in RGB 5-5-5 (bits 10-14
//!   red, 5-9 green, 0-4 blue) — checked on live X8/X9 boards by several
//!   independent open-source viewers. The macOS native library instead
//!   unpacks them as 5-6-5 (green = bits 5-10, red = bits 11-15, 0x13940);
//!   set [`Decoder::rgb565`] to reproduce that.
//! * 8-bit pixels are RGB 2-2-2: bits 0-1 blue, 2-3 green, 4-5 red (0x12b40).
//!
//! A 1×1 frame size is the board's "someone else has the video" signal and
//! the native decoder raises an error for it; callers should not pass such
//! frames here. Untouched tiles keep last frame's pixels, so the caller
//! passes the same RGBA buffer every frame.

pub const TILE: usize = 16;
const HEADER: usize = 10;
const TILE_HEADER: usize = 6;

pub struct Decoder {
    /// Unpack 16-bit pixels as RGB 5-6-5 like the macOS native library
    /// (default false: RGB 5-5-5, what the boards actually send).
    pub rgb565: bool,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

/// Header fields of one payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub full_frame: bool,
    pub bytes_per_pixel: usize,
    pub tiles: u32,
    pub length: u32,
}

pub fn header(data: &[u8]) -> Option<Header> {
    if data.len() < HEADER {
        return None;
    }
    Some(Header {
        full_frame: data[0] == 1,
        bytes_per_pixel: if data[1] == 0 { 2 } else { 1 },
        tiles: u32::from_be_bytes([data[2], data[3], data[4], data[5]]),
        length: u32::from_be_bytes([data[6], data[7], data[8], data[9]]),
    })
}

/// Number of pixels a full-frame payload carries (`None` for tile updates).
/// The frame message's width/height may disagree with the real picture; the
/// height is `full_frame_pixels / width`.
pub fn full_frame_pixels(data: &[u8]) -> Option<usize> {
    let h = header(data)?;
    if !h.full_frame {
        return None;
    }
    Some(body(data, &h).len() / h.bytes_per_pixel)
}

/// The pixel bytes after the header, cut to the declared total length.
fn body<'a>(data: &'a [u8], h: &Header) -> &'a [u8] {
    let declared = h.length as usize;
    let end = if declared >= HEADER { declared.min(data.len()) } else { data.len() };
    &data[HEADER..end.max(HEADER)]
}

impl Decoder {
    pub fn new() -> Self {
        Decoder { rgb565: false }
    }

    #[inline]
    fn pixel(&self, p: &[u8], bpp: usize) -> [u8; 3] {
        if bpp == 2 {
            let v = u16::from_le_bytes([p[0], p[1]]) as u32;
            let five = |c: u32| ((c << 3) | (c >> 2)) as u8;
            if self.rgb565 {
                let g = (v >> 5) & 63;
                [five((v >> 11) & 31), ((g << 2) | (g >> 4)) as u8, five(v & 31)]
            } else {
                [five((v >> 10) & 31), five((v >> 5) & 31), five(v & 31)]
            }
        } else {
            let b = p[0];
            [((b >> 4) & 3) * 85, ((b >> 2) & 3) * 85, (b & 3) * 85]
        }
    }

    /// Decode one frame payload into `rgba` (`width * height * 4`, kept
    /// between frames). Returns the number of 16×16 blocks drawn (a full frame
    /// counts every block it covers).
    pub fn decode(&mut self, data: &[u8], width: usize, height: usize, rgba: &mut [u8]) -> Result<usize, String> {
        let h = header(data).ok_or("Hermon frame shorter than its header")?;
        if rgba.len() < width * height * 4 {
            return Err("screen buffer smaller than the picture".into());
        }
        if width == 0 || height == 0 {
            return Ok(0);
        }
        let bpp = h.bytes_per_pixel;
        let pixels = body(data, &h);

        if h.full_frame {
            let n = (pixels.len() / bpp).min(width * height);
            for i in 0..n {
                let c = self.pixel(&pixels[i * bpp..], bpp);
                let o = i * 4;
                rgba[o..o + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
            }
            let rows = n.div_ceil(width);
            return Ok(width.div_ceil(TILE) * rows.div_ceil(TILE));
        }

        let tile_len = TILE_HEADER + TILE * TILE * bpp;
        // Never trust the count beyond the bytes that arrived.
        let count = (h.tiles as usize).min(pixels.len() / tile_len);
        let mut drawn = 0;
        for t in 0..count {
            let tile = &pixels[t * tile_len..(t + 1) * tile_len];
            let (row, col) = (tile[4] as usize, tile[5] as usize);
            let (x0, y0) = (col * TILE, row * TILE);
            if x0 >= width || y0 >= height {
                continue;
            }
            let px = &tile[TILE_HEADER..];
            for y in 0..TILE.min(height - y0) {
                for x in 0..TILE.min(width - x0) {
                    let c = self.pixel(&px[(y * TILE + x) * bpp..], bpp);
                    let o = ((y0 + y) * width + x0 + x) * 4;
                    rgba[o..o + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
                }
            }
            drawn += 1;
        }
        Ok(drawn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(full: bool, bpp8: bool, tiles: u32, body: &[u8]) -> Vec<u8> {
        let mut p = vec![full as u8, bpp8 as u8];
        p.extend_from_slice(&tiles.to_be_bytes());
        p.extend_from_slice(&((HEADER + body.len()) as u32).to_be_bytes());
        p.extend_from_slice(body);
        p
    }

    fn rgb(buf: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
        let o = (y * w + x) * 4;
        [buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]
    }

    #[test]
    fn full_frame_rgb555_in_raster_order() {
        // 3x2 screen: red, green, blue / white, black, grey.
        let px: [u16; 6] = [0x7C00, 0x03E0, 0x001F, 0x7FFF, 0x0000, 0x4210];
        let body: Vec<u8> = px.iter().flat_map(|v| v.to_le_bytes()).collect();
        let data = payload(true, false, 0x1234_5678, &body);
        assert_eq!(full_frame_pixels(&data), Some(6));
        let mut rgba = vec![0u8; 3 * 2 * 4];
        let n = Decoder::new().decode(&data, 3, 2, &mut rgba).unwrap();
        assert_eq!(n, 1);
        assert_eq!(rgb(&rgba, 3, 0, 0), [255, 0, 0, 255]);
        assert_eq!(rgb(&rgba, 3, 1, 0), [0, 255, 0, 255]);
        assert_eq!(rgb(&rgba, 3, 2, 0), [0, 0, 255, 255]);
        assert_eq!(rgb(&rgba, 3, 0, 1), [255, 255, 255, 255]);
        assert_eq!(rgb(&rgba, 3, 1, 1), [0, 0, 0, 255]);
        assert_eq!(rgb(&rgba, 3, 2, 1), [132, 132, 132, 255]);
    }

    #[test]
    fn rgb565_switch_follows_the_native_unpacking() {
        let body = 0xF800u16.to_le_bytes(); // pure red in 5-6-5
        let data = payload(true, false, 0, &body);
        let mut rgba = vec![0u8; 4];
        let mut d = Decoder::new();
        d.rgb565 = true;
        d.decode(&data, 1, 1, &mut rgba).unwrap();
        assert_eq!(&rgba[..3], &[255, 0, 0]);
        let body = 0x07E0u16.to_le_bytes(); // pure green in 5-6-5
        d.decode(&payload(true, false, 0, &body), 1, 1, &mut rgba).unwrap();
        assert_eq!(&rgba[..3], &[0, 255, 0]);
    }

    #[test]
    fn tiles_land_at_row_and_column_and_clip() {
        // 24x20 screen; tile (row 1, col 1) is clipped to 8x4; tile (0,0) full.
        let mut body = Vec::new();
        for (row, col, colour) in [(0u8, 0u8, 0x001Fu16), (1, 1, 0x7C00)] {
            body.extend_from_slice(&[9, 9, 9, 9, row, col]);
            for _ in 0..256 {
                body.extend_from_slice(&colour.to_le_bytes());
            }
        }
        let data = payload(false, false, 2, &body);
        let mut rgba = vec![7u8; 24 * 20 * 4];
        let n = Decoder::new().decode(&data, 24, 20, &mut rgba).unwrap();
        assert_eq!(n, 2);
        assert_eq!(rgb(&rgba, 24, 0, 0), [0, 0, 255, 255]);
        assert_eq!(rgb(&rgba, 24, 15, 15), [0, 0, 255, 255]);
        assert_eq!(rgb(&rgba, 24, 16, 16), [255, 0, 0, 255]);
        assert_eq!(rgb(&rgba, 24, 23, 19), [255, 0, 0, 255]);
        // Outside both tiles: untouched.
        assert_eq!(rgb(&rgba, 24, 16, 0), [7, 7, 7, 7]);
        assert_eq!(rgb(&rgba, 24, 0, 16), [7, 7, 7, 7]);
    }

    #[test]
    fn eight_bit_tiles_are_rgb222() {
        let mut body = vec![0, 0, 0, 0, 0, 0];
        body.extend(std::iter::repeat_n(0b11_01_00u8, 256)); // R=3, G=1, B=0
        let data = payload(false, true, 1, &body);
        let mut rgba = vec![0u8; 16 * 16 * 4];
        Decoder::new().decode(&data, 16, 16, &mut rgba).unwrap();
        assert_eq!(rgb(&rgba, 16, 5, 5), [255, 85, 0, 255]);
    }

    #[test]
    fn short_and_overstated_payloads_are_safe() {
        assert!(Decoder::new().decode(&[1, 0, 0], 4, 4, &mut [0u8; 64]).is_err());
        // Claims 5 tiles but carries none.
        let data = payload(false, false, 5, &[]);
        assert_eq!(Decoder::new().decode(&data, 16, 16, &mut [0u8; 1024]).unwrap(), 0);
        // Tile far off-screen is skipped.
        let mut body = vec![0, 0, 0, 0, 200, 200];
        body.extend(std::iter::repeat_n(0u8, 512));
        let data = payload(false, false, 1, &body);
        assert_eq!(Decoder::new().decode(&data, 16, 16, &mut [0u8; 1024]).unwrap(), 0);
    }
}
