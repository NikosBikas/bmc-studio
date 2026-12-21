//! DES, and the way VNC authentication uses it (RFC 6143 §7.2.2).
//!
//! A BMC's console almost never offers "no authentication": the RFB server
//! sends a 16-byte challenge and expects the two 8-byte halves encrypted with
//! DES, using the console password as the key. That requires DES, so it is
//! implemented here (no external crates) and checked against the published
//! FIPS test vectors plus an independent OpenSSL run.
//!
//! The key convention is the one the original Java applet used through the
//! d3des code: every password byte is bit-reversed before it becomes the DES
//! key, because d3des numbers key bits from the least significant end.

const IP: [u8; 64] = [
    58, 50, 42, 34, 26, 18, 10, 2, 60, 52, 44, 36, 28, 20, 12, 4, 62, 54, 46, 38, 30, 22, 14, 6,
    64, 56, 48, 40, 32, 24, 16, 8, 57, 49, 41, 33, 25, 17, 9, 1, 59, 51, 43, 35, 27, 19, 11, 3,
    61, 53, 45, 37, 29, 21, 13, 5, 63, 55, 47, 39, 31, 23, 15, 7,
];
const FP: [u8; 64] = [
    40, 8, 48, 16, 56, 24, 64, 32, 39, 7, 47, 15, 55, 23, 63, 31, 38, 6, 46, 14, 54, 22, 62, 30,
    37, 5, 45, 13, 53, 21, 61, 29, 36, 4, 44, 12, 52, 20, 60, 28, 35, 3, 43, 11, 51, 19, 59, 27,
    34, 2, 42, 10, 50, 18, 58, 26, 33, 1, 41, 9, 49, 17, 57, 25,
];
const E: [u8; 48] = [
    32, 1, 2, 3, 4, 5, 4, 5, 6, 7, 8, 9, 8, 9, 10, 11, 12, 13, 12, 13, 14, 15, 16, 17, 16, 17, 18,
    19, 20, 21, 20, 21, 22, 23, 24, 25, 24, 25, 26, 27, 28, 29, 28, 29, 30, 31, 32, 1,
];
const P: [u8; 32] = [
    16, 7, 20, 21, 29, 12, 28, 17, 1, 15, 23, 26, 5, 18, 31, 10, 2, 8, 24, 14, 32, 27, 3, 9, 19,
    13, 30, 6, 22, 11, 4, 25,
];
const PC1: [u8; 56] = [
    57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59, 51, 43, 35, 27, 19, 11, 3, 60,
    52, 44, 36, 63, 55, 47, 39, 31, 23, 15, 7, 62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29,
    21, 13, 5, 28, 20, 12, 4,
];
const PC2: [u8; 48] = [
    14, 17, 11, 24, 1, 5, 3, 28, 15, 6, 21, 10, 23, 19, 12, 4, 26, 8, 16, 7, 27, 20, 13, 2, 41, 52,
    31, 37, 47, 55, 30, 40, 51, 45, 33, 48, 44, 49, 39, 56, 34, 53, 46, 42, 50, 36, 29, 32,
];
const SHIFTS: [u8; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];

const S: [[u8; 64]; 8] = [
    [
        14, 4, 13, 1, 2, 15, 11, 8, 3, 10, 6, 12, 5, 9, 0, 7, 0, 15, 7, 4, 14, 2, 13, 1, 10, 6,
        12, 11, 9, 5, 3, 8, 4, 1, 14, 8, 13, 6, 2, 11, 15, 12, 9, 7, 3, 10, 5, 0, 15, 12, 8, 2, 4,
        9, 1, 7, 5, 11, 3, 14, 10, 0, 6, 13,
    ],
    [
        15, 1, 8, 14, 6, 11, 3, 4, 9, 7, 2, 13, 12, 0, 5, 10, 3, 13, 4, 7, 15, 2, 8, 14, 12, 0,
        1, 10, 6, 9, 11, 5, 0, 14, 7, 11, 10, 4, 13, 1, 5, 8, 12, 6, 9, 3, 2, 15, 13, 8, 10, 1, 3,
        15, 4, 2, 11, 6, 7, 12, 0, 5, 14, 9,
    ],
    [
        10, 0, 9, 14, 6, 3, 15, 5, 1, 13, 12, 7, 11, 4, 2, 8, 13, 7, 0, 9, 3, 4, 6, 10, 2, 8, 5,
        14, 12, 11, 15, 1, 13, 6, 4, 9, 8, 15, 3, 0, 11, 1, 2, 12, 5, 10, 14, 7, 1, 10, 13, 0, 6,
        9, 8, 7, 4, 15, 14, 3, 11, 5, 2, 12,
    ],
    [
        7, 13, 14, 3, 0, 6, 9, 10, 1, 2, 8, 5, 11, 12, 4, 15, 13, 8, 11, 5, 6, 15, 0, 3, 4, 7, 2,
        12, 1, 10, 14, 9, 10, 6, 9, 0, 12, 11, 7, 13, 15, 1, 3, 14, 5, 2, 8, 4, 3, 15, 0, 6, 10, 1,
        13, 8, 9, 4, 5, 11, 12, 7, 2, 14,
    ],
    [
        2, 12, 4, 1, 7, 10, 11, 6, 8, 5, 3, 15, 13, 0, 14, 9, 14, 11, 2, 12, 4, 7, 13, 1, 5, 0,
        15, 10, 3, 9, 8, 6, 4, 2, 1, 11, 10, 13, 7, 8, 15, 9, 12, 5, 6, 3, 0, 14, 11, 8, 12, 7, 1,
        14, 2, 13, 6, 15, 0, 9, 10, 4, 5, 3,
    ],
    [
        12, 1, 10, 15, 9, 2, 6, 8, 0, 13, 3, 4, 14, 7, 5, 11, 10, 15, 4, 2, 7, 12, 9, 5, 6, 1, 13,
        14, 0, 11, 3, 8, 9, 14, 15, 5, 2, 8, 12, 3, 7, 0, 4, 10, 1, 13, 11, 6, 4, 3, 2, 12, 9, 5,
        15, 10, 11, 14, 1, 7, 6, 0, 8, 13,
    ],
    [
        4, 11, 2, 14, 15, 0, 8, 13, 3, 12, 9, 7, 5, 10, 6, 1, 13, 0, 11, 7, 4, 9, 1, 10, 14, 3, 5,
        12, 2, 15, 8, 6, 1, 4, 11, 13, 12, 3, 7, 14, 10, 15, 6, 8, 0, 5, 9, 2, 6, 11, 13, 8, 1, 4,
        10, 7, 9, 5, 0, 15, 14, 2, 3, 12,
    ],
    [
        13, 2, 8, 4, 6, 15, 11, 1, 10, 9, 3, 14, 5, 0, 12, 7, 1, 15, 13, 8, 10, 3, 7, 4, 12, 5, 6,
        11, 0, 14, 9, 2, 7, 11, 4, 1, 9, 12, 14, 2, 0, 6, 10, 13, 15, 3, 5, 8, 2, 1, 14, 7, 4, 10,
        8, 13, 15, 12, 9, 0, 3, 5, 6, 11,
    ],
];

/// Permute `input`, whose meaningful bits are `width` wide (bit 1 = MSB),
/// through `table`.
fn permute(input: u64, table: &[u8], width: u32) -> u64 {
    let mut out = 0u64;
    for &pos in table {
        out = (out << 1) | ((input >> (width - pos as u32)) & 1);
    }
    out
}

fn subkeys(key: u64) -> [u64; 16] {
    let k = permute(key, &PC1, 64);
    let mut c = (k >> 28) & 0x0FFF_FFFF;
    let mut d = k & 0x0FFF_FFFF;
    let mut out = [0u64; 16];
    for (i, &s) in SHIFTS.iter().enumerate() {
        c = ((c << s) | (c >> (28 - s))) & 0x0FFF_FFFF;
        d = ((d << s) | (d >> (28 - s))) & 0x0FFF_FFFF;
        out[i] = permute((c << 28) | d, &PC2, 56);
    }
    out
}

/// One 64-bit block through DES. This is the encryption direction; the VNC
/// challenge is only ever encrypted, never decrypted.
pub fn encrypt_block(key: u64, block: u64) -> u64 {
    let ks = subkeys(key);
    let mut v = permute(block, &IP, 64);
    let mut l = (v >> 32) as u32;
    let mut r = v as u32;
    for k in ks.iter() {
        let expanded = permute(r as u64, &E, 32) ^ k;
        let mut s_out = 0u32;
        for (i, box_) in S.iter().enumerate() {
            let six = ((expanded >> (42 - 6 * i as u32)) & 0x3F) as u8;
            let row = (((six & 0x20) >> 4) | (six & 1)) as usize;
            let col = ((six >> 1) & 0x0F) as usize;
            s_out = (s_out << 4) | box_[row * 16 + col] as u32;
        }
        let f = permute(s_out as u64, &P, 32) as u32;
        let nl = r;
        r = l ^ f;
        l = nl;
    }
    v = ((r as u64) << 32) | l as u64;
    permute(v, &FP, 64)
}

/// Turn a password into the 8-byte DES key VNC expects: UTF-8 bytes, cut or
/// zero-padded to 8, every byte bit-reversed (d3des key order).
pub fn vnc_key(password: &str) -> [u8; 8] {
    let mut key = [0u8; 8];
    for (i, b) in password.as_bytes().iter().take(8).enumerate() {
        key[i] = b.reverse_bits();
    }
    key
}

/// The 16-byte answer a VNC server expects for `challenge`.
pub fn vnc_response(password: &str, challenge: &[u8; 16]) -> [u8; 16] {
    let key = u64::from_be_bytes(vnc_key(password));
    let mut out = [0u8; 16];
    for half in 0..2 {
        let mut block = [0u8; 8];
        block.copy_from_slice(&challenge[half * 8..half * 8 + 8]);
        out[half * 8..half * 8 + 8]
            .copy_from_slice(&encrypt_block(key, u64::from_be_bytes(block)).to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fips_test_vectors() {
        // FIPS 46-3 / textbook vectors.
        let cases = [
            (0x0123_4567_89AB_CDEFu64, 0x4E6F_7720_6973_2074u64, 0x3FA4_0E8A_984D_4815u64),
            (0x0E32_9232_EA6D_0D73, 0x8787_8787_8787_8787, 0x0000_0000_0000_0000),
            (0x1334_5779_9BBC_DFF1, 0x0123_4567_89AB_CDEF, 0x85E8_1354_0F0A_B405),
        ];
        for (key, block, want) in cases {
            assert_eq!(encrypt_block(key, block), want, "key {key:016x}");
        }
    }

    #[test]
    fn key_bytes_are_bit_reversed() {
        assert_eq!(vnc_key("AB"), [0x82, 0x42, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn response_is_two_des_blocks() {
        let challenge = [0x11u8; 16];
        let key = u64::from_be_bytes(vnc_key("ADMIN"));
        let a = encrypt_block(key, u64::from_be_bytes([0x11; 8]));
        let out = vnc_response("ADMIN", &challenge);
        assert_eq!(&out[..8], &a.to_be_bytes());
        assert_eq!(&out[8..], &a.to_be_bytes());
    }
}
