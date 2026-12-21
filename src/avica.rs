//! AVICA video decoder for AMI/Supermicro iKVM boards.
//!
//! The board does not send pictures. It sends a run-length delta stream that
//! has to be unpicked against the two screen buffers the viewer keeps, which
//! is what this module does. Every rule below was read out of the shipped
//! viewer: `com.ami.kvm.jviewer.soc.video.AVICA2AU.avica2a_uncompress_32`,
//! `com.ami.kvm.jviewer.soc.SOCJVVideo.Newframevalidate` and
//! `com.ami.kvm.jviewer.soc.SOCFrameHdr.setHeader`.
//!
//! The screen buffers are 1800 x 1800 pixels whatever the board's real
//! resolution is, because the decoder walks them with a fixed stride of 1800
//! while only the pixels of the actual width are touched. Pixels are 15-bit
//! (5 bits each of red, green and blue), stored as one little-endian `u16`.

/// Row offset where the decoder starts writing: the first 1800 pixels of
/// each buffer are the "row above the top" the predictor reads from.
pub const STRIDE: usize = 1800;
/// Pixels in one screen buffer. The original allocates 1800 x 1800 and
/// starts writing at 1800, so a maximum-size frame would run past the end;
/// the extra room keeps that from becoming a panic here.
pub const BUF_PIXELS: usize = STRIDE * STRIDE + STRIDE;
/// Bytes of the frame header that precedes the compressed data.
pub const FRAME_HDR: usize = 13;

/// The 13-byte frame header, little-endian: flags, size, then four shorts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameHeader {
    /// Bit 0: which buffer holds the previous frame. Bit 1: clear both
    /// buffers and repaint everything (a key frame).
    pub flags: u8,
    /// Length of the compressed data that follows this header.
    pub frame_size: usize,
    pub res_x: u16,
    pub res_y: u16,
    pub act_x: u16,
    pub act_y: u16,
}

impl FrameHeader {
    pub fn parse(b: &[u8]) -> Option<FrameHeader> {
        if b.len() < FRAME_HDR {
            return None;
        }
        Some(FrameHeader {
            flags: b[0],
            frame_size: u32::from_le_bytes([b[1], b[2], b[3], b[4]]) as usize,
            res_x: u16::from_le_bytes([b[5], b[6]]),
            res_y: u16::from_le_bytes([b[7], b[8]]),
            act_x: u16::from_le_bytes([b[9], b[10]]),
            act_y: u16::from_le_bytes([b[11], b[12]]),
        })
    }

    pub fn key_frame(&self) -> bool {
        self.flags & 2 != 0
    }

    /// The width and height to show. The board sends both the resolution and
    /// the "active" resolution; the viewer decodes on the active one.
    pub fn width(&self) -> u16 {
        self.act_x
    }

    pub fn height(&self) -> u16 {
        self.act_y
    }
}

/// Two screen buffers and the bookkeeping the codec needs between frames.
pub struct Avica {
    buf: [Vec<u16>; 2],
    prev: usize,
    cur: usize,
    need_full: bool,
    /// Row ranges this frame touched, as (first_row, row_after_last).
    changed: Vec<(usize, usize)>,
}

impl Default for Avica {
    fn default() -> Self {
        Self::new()
    }
}

impl Avica {
    pub fn new() -> Avica {
        Avica {
            buf: [vec![0u16; BUF_PIXELS], vec![0u16; BUF_PIXELS]],
            prev: 0,
            cur: 1,
            need_full: true,
            changed: Vec::new(),
        }
    }

    /// Throw both buffers away: the next frame must be a key frame.
    pub fn reset(&mut self) {
        for b in self.buf.iter_mut() {
            b.fill(0);
        }
        self.prev = 0;
        self.cur = 1;
        self.need_full = true;
        self.changed.clear();
    }

    /// Decode one frame. Returns the row ranges that changed.
    ///
    /// The caller passes the whole packet: the 13-byte header followed by the
    /// compressed payload, exactly as the board sent it.
    pub fn decode_packet(&mut self, packet: &[u8]) -> Result<(u16, u16), String> {
        let hdr = FrameHeader::parse(packet).ok_or("frame shorter than its header")?;
        if hdr.width() == 0 || hdr.height() == 0 {
            return Err("frame says it is empty".into());
        }
        if hdr.width() as usize > STRIDE || hdr.height() as usize > STRIDE {
            return Err(format!(
                "resolution {}x{} is larger than the codec's {}",
                hdr.width(),
                hdr.height(),
                STRIDE
            ));
        }
        let avail = packet.len() - FRAME_HDR;
        let size = hdr.frame_size.min(avail);
        self.prepare(hdr);
        self.decode_body(&packet[FRAME_HDR..FRAME_HDR + size], hdr)?;
        Ok((hdr.width(), hdr.height()))
    }

    /// Choose the buffers for this frame, the way `Newframevalidate` does.
    fn prepare(&mut self, hdr: FrameHeader) {
        if hdr.key_frame() {
            for b in self.buf.iter_mut() {
                b.fill(0);
            }
            self.need_full = false;
        }
        if !self.need_full {
            // The board's flag bit says which buffer holds the previous
            // picture; the other one is where this frame is painted.
            if hdr.flags & 1 == 0 {
                self.prev = 1;
                self.cur = 0;
            } else {
                self.prev = 0;
                self.cur = 1;
            }
        }
        self.changed.clear();
    }

    /// The run-length loop. Mirrors the original step for step.
    fn decode_body(&mut self, data: &[u8], hdr: FrameHeader) -> Result<(), String> {
        let w = hdr.width() as isize;
        let h = hdr.height() as isize;
        let thigh = 1i16; // SOCFrameHdr.readCaptureParams hard-codes every threshold to 1

        let (prev_i, _cur_i) = (self.prev, self.cur);
        // Split the borrow: the codec reads one buffer and writes the other.
        let (scr1, scr2): (&Vec<u16>, &mut Vec<u16>) = if prev_i == 0 {
            let (a, b) = self.buf.split_at_mut(1);
            (&a[0], &mut b[0])
        } else {
            let (a, b) = self.buf.split_at_mut(1);
            (&b[0], &mut a[0])
        };

        let mut p_x1: isize = STRIDE as isize;
        let mut p_v: isize = STRIDE as isize;
        let mut p_b2: isize = STRIDE as isize - w;
        let mut x_pixel: isize = 0;
        let mut y_pixel: isize = 0;
        let mut a1: i16 = 0;
        let mut a2: i16 = 0;
        let mut c2: i16 = 0;
        let mut start_row: isize = 0;
        let mut comp: usize = 0;
        let mut changed = std::mem::take(&mut self.changed);

        // Reading a little-endian u16 at a byte offset, or 0 past the end.
        let word = |at: usize| -> u16 {
            if at + 1 < data.len() {
                u16::from_le_bytes([data[at], data[at + 1]])
            } else if at < data.len() {
                data[at] as u16
            } else {
                0
            }
        };

        macro_rules! store {
            ($ix:expr, $val:expr) => {
                let ix = $ix;
                if ix >= 0 && (ix as usize) < scr2.len() {
                    scr2[ix as usize] = $val as u16;
                }
            };
        }

        macro_rules! update_vars {
            () => {{
                let px = p_x1;
                a1 = get(scr1, px);
                a2 = get(scr2, p_v);
                c2 = get(scr2, p_b2);
                p_x1 += 1;
                p_b2 += 1;
                p_v += 1;
                x_pixel += 1;
                if x_pixel == w {
                    x_pixel = 0;
                    y_pixel += 1;
                    a1 = 0;
                    a2 = 0;
                    c2 = 0;
                }
            }};
        }

        while comp != data.len() {
            let x2 = word(comp);
            comp += 2;

            if x2 < 32768 {
                // A single literal pixel.
                let v = x2 as i16;
                store!(p_v, v);
                update_vars!();
            } else if x2 == 32768 {
                // A single black pixel.
                store!(p_v, 0);
                update_vars!();
            } else {
                // A run: either a length in the low 14 bits, or a 30-bit
                // length when the top two bits are both set.
                let mut num_zero: isize;
                if x2 >= 49152 {
                    num_zero = ((x2 as isize & 16383) << 16) + word(comp) as isize;
                    comp += 2;
                } else {
                    num_zero = x2 as isize - 32768;
                }

                while num_zero != 0 {
                    if a1 == a2 {
                        // Both pictures agree here, so this run is simply the
                        // previous frame copied over.
                        if num_zero > w {
                            let end_row = y_pixel;
                            if end_row - start_row > 0 {
                                changed.push((start_row.max(0) as usize, end_row.max(0) as usize));
                            }
                        }
                        let n = num_zero as usize;
                        for k in 0..n {
                            let src = p_x1 + k as isize;
                            let dst = p_v + k as isize;
                            if src >= 0 && (src as usize) < scr1.len() && dst >= 0 && (dst as usize) < scr2.len() {
                                scr2[dst as usize] = scr1[src as usize];
                            }
                        }
                        p_v += num_zero;
                        p_x1 += num_zero;
                        p_b2 += num_zero;
                        y_pixel += (x_pixel + num_zero) / w;
                        x_pixel = (x_pixel + num_zero) % w;
                        if num_zero > w {
                            start_row = y_pixel;
                        }
                        a1 = get(scr1, p_x1 - 1);
                        a2 = get(scr2, p_v - 1);
                        c2 = get(scr2, p_b2 - 1);
                        if x_pixel == 0 {
                            a1 = 0;
                            a2 = 0;
                            c2 = 0;
                        }
                        break;
                    }

                    // The pictures disagree, so predict this pixel: keep the
                    // previous frame's value unless the pixel above it is
                    // close to what the previous frame had there, in which
                    // case copy the pixel above instead.
                    let v = if tcheck(a2, c2, thigh) {
                        let above = get(scr2, p_b2);
                        if !tcheck(above, c2, thigh) {
                            above
                        } else {
                            a2
                        }
                    } else {
                        a2
                    };
                    store!(p_v, v);
                    update_vars!();
                    num_zero -= 1;
                }
            }
            // A frame that claims more pixels than the buffer holds is a
            // stream we cannot follow; stop rather than paint nonsense.
            if y_pixel > h + 1 {
                break;
            }
        }

        let end_row = y_pixel;
        if end_row - start_row > 0 {
            changed.push((start_row.max(0) as usize, end_row.max(0) as usize));
        }
        self.changed = changed;
        Ok(())
    }

    pub fn changed_rows(&self) -> &[(usize, usize)] {
        &self.changed
    }

    /// Copy the current picture out as RGBA, `w` by `h` pixels.
    ///
    /// The decoded rows are packed at the frame's own width from a fixed
    /// 1800-pixel offset — the offset is where the decoder starts writing,
    /// not a row stride.
    pub fn to_rgba(&self, w: usize, h: usize, out: &mut Vec<u8>) {
        out.clear();
        out.reserve(w * h * 4);
        let buf = &self.buf[self.cur];
        for y in 0..h {
            let row = STRIDE + y * w;
            for x in 0..w {
                let ix = row + x;
                let v = if ix < buf.len() { buf[ix] } else { 0 };
                let (r, g, b) = rgb555(v);
                out.push(r);
                out.push(g);
                out.push(b);
                out.push(255);
            }
        }
    }
}

#[inline]
fn get(buf: &[u16], ix: isize) -> i16 {
    if ix >= 0 && (ix as usize) < buf.len() {
        buf[ix as usize] as i16
    } else {
        0
    }
}

/// Expand a 15-bit pixel to 8 bits per channel.
#[inline]
pub fn rgb555(v: u16) -> (u8, u8, u8) {
    let r = ((v >> 10) & 0x1F) as u8;
    let g = ((v >> 5) & 0x1F) as u8;
    let b = (v & 0x1F) as u8;
    let e = |c: u8| (c << 3) | (c >> 2);
    (e(r), e(g), e(b))
}

/// The codec's "close enough to reuse" test, per channel.
fn tcheck(x1: i16, x2: i16, t: i16) -> bool {
    let (a, b) = (x1 as u16, x2 as u16);
    let rd = abs_diff((a >> 10) & 0x1F, (b >> 10) & 0x1F);
    if t <= rd {
        return false;
    }
    let gd = abs_diff((a >> 5) & 0x1F, (b >> 5) & 0x1F);
    if t <= gd {
        return false;
    }
    let bd = abs_diff(a & 0x1F, b & 0x1F);
    t > bd
}

#[inline]
fn abs_diff(a: u16, b: u16) -> i16 {
    if a > b {
        (a - b) as i16
    } else {
        (b - a) as i16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a key frame made only of literal pixels: the simplest valid
    /// stream, and enough to prove the decoder's buffer arithmetic.
    pub fn encode_literals(pixels: &[u16], w: u16, h: u16, flags: u8) -> Vec<u8> {
        let mut body = Vec::with_capacity(pixels.len() * 2);
        for &p in pixels {
            body.extend_from_slice(&p.to_le_bytes());
        }
        let mut pkt = Vec::new();
        pkt.push(flags);
        pkt.extend_from_slice(&(body.len() as u32).to_le_bytes());
        pkt.extend_from_slice(&w.to_le_bytes());
        pkt.extend_from_slice(&h.to_le_bytes());
        pkt.extend_from_slice(&w.to_le_bytes());
        pkt.extend_from_slice(&h.to_le_bytes());
        pkt.extend_from_slice(&body);
        pkt
    }

    fn png_like(w: u16, h: u16) -> Vec<u16> {
        let mut v = vec![0u16; (w as usize) * (h as usize)];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let r = ((x * 31 / (w as usize - 1)) as u16) & 0x1F;
                let g = ((y * 31 / (h as usize - 1)) as u16) & 0x1F;
                v[y * w as usize + x] = (r << 10) | (g << 5) | 0x1F;
            }
        }
        v
    }

    #[test]
    fn frame_header_is_little_endian_and_thirteen_bytes() {
        let pkt = encode_literals(&[0x1234, 0x5678], 2, 1, 2);
        let h = FrameHeader::parse(&pkt).unwrap();
        assert_eq!(h.frame_size, 4);
        assert_eq!(h.res_x, 2);
        assert_eq!(h.res_y, 1);
        assert!(h.key_frame());
    }

    #[test]
    fn literal_key_frame_decodes_pixel_for_pixel() {
        let (w, h) = (16u16, 8u16);
        let want = png_like(w, h);
        let mut dec = Avica::new();
        dec.decode_packet(&encode_literals(&want, w, h, 2)).unwrap();
        let mut rgba = Vec::new();
        dec.to_rgba(w as usize, h as usize, &mut rgba);
        for (i, &px) in want.iter().enumerate() {
            let (r, g, b) = rgb555(px);
            assert_eq!(&rgba[i * 4..i * 4 + 3], &[r, g, b], "pixel {i} differs");
        }
    }

    #[test]
    fn copy_run_reproduces_the_previous_frame() {
        let (w, h) = (8u16, 4u16);
        let want = png_like(w, h);
        let mut dec = Avica::new();
        dec.decode_packet(&encode_literals(&want, w, h, 2)).unwrap();

        // Second frame: one long run copied from the first, so a1 == a2 all
        // the way and the decoder never has to predict.
        let mut body = Vec::new();
        body.extend_from_slice(&(49152u16 | 0).to_le_bytes());
        body.extend_from_slice(&((w as usize * h as usize) as u16).to_le_bytes());
        let mut pkt = Vec::new();
        pkt.push(1u8); // flags bit 0: the other buffer holds the previous frame
        pkt.extend_from_slice(&(body.len() as u32).to_le_bytes());
        pkt.extend_from_slice(&w.to_le_bytes());
        pkt.extend_from_slice(&h.to_le_bytes());
        pkt.extend_from_slice(&w.to_le_bytes());
        pkt.extend_from_slice(&h.to_le_bytes());
        pkt.extend_from_slice(&body);

        dec.decode_packet(&pkt).unwrap();
        let mut rgba = Vec::new();
        dec.to_rgba(w as usize, h as usize, &mut rgba);
        for (i, &px) in want.iter().enumerate() {
            let (r, g, b) = rgb555(px);
            assert_eq!(&rgba[i * 4..i * 4 + 3], &[r, g, b], "pixel {i} after a copy run");
        }
    }

    #[test]
    fn black_pixel_opcode_and_long_runs() {
        let (w, h) = (4u16, 2u16);
        let mut dec = Avica::new();
        // 32768 is "one black pixel"; 32768+8 (a short form run) followed by
        // a1 == a2 copies black over black, which stays black.
        let mut body = Vec::new();
        body.extend_from_slice(&32768u16.to_le_bytes());
        body.extend_from_slice(&(32768u16 + 7).to_le_bytes());
        let mut pkt = Vec::new();
        pkt.push(2u8);
        pkt.extend_from_slice(&(body.len() as u32).to_le_bytes());
        for _ in 0..2 {
            pkt.extend_from_slice(&w.to_le_bytes());
            pkt.extend_from_slice(&h.to_le_bytes());
        }
        pkt.extend_from_slice(&body);
        dec.decode_packet(&pkt).unwrap();
        let mut rgba = Vec::new();
        dec.to_rgba(w as usize, h as usize, &mut rgba);
        assert!(rgba.chunks(4).all(|p| p[0] == 0 && p[1] == 0 && p[2] == 0));
    }

    #[test]
    fn a_truncated_frame_is_refused_not_painted() {
        let mut dec = Avica::new();
        assert!(dec.decode_packet(&[0u8; 5]).is_err());
    }

    #[test]
    fn oversize_resolution_is_refused() {
        let pkt = encode_literals(&[0u16; 4], 2000, 2, 2);
        let mut dec = Avica::new();
        assert!(dec.decode_packet(&pkt).is_err());
    }
}
