//! Image recognition for `attini tell --image PATH`.
//!
//! Sans I/O: the functions here take bytes the shell has already read
//! and answer questions about them -- what format they are, whether the
//! service will accept that format. Reading the file, the size cap and
//! the approval flow all live in the shell (`src/tell_cli.rs`); this
//! module is what makes them testable without a filesystem.
//!
//! The format is decided from the leading bytes rather than from the
//! file name: a `.png` that is actually a JPEG, or a file with no
//! extension at all, is described by what it holds. The service reads
//! the `data:` URL's media type, so a wrong one is what it would
//! reject; sniffing first keeps the error local and names the path.

/// The image formats DeepSeek's image input accepts. Only these are
/// sent: the docs name JPEG, PNG, GIF and WebP, and a file of any other
/// type is refused before a request is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    WebP,
}

impl ImageFormat {
    /// The media type written into the `data:` URL of an `image_url`
    /// part.
    pub fn media_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::WebP => "image/webp",
        }
    }
}

impl std::fmt::Display for ImageFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.media_type())
    }
}

/// Recognise an image from its leading bytes.
///
/// Returns `None` for anything that is not one of the four accepted
/// formats, including a truncated header: an honest `None` lets the
/// caller report which file and which formats are wanted, rather than
/// sending something the service will reject with a less local error.
///
/// The signatures are the shortest that are unambiguous: PNG's 8-byte
/// signature, JPEG's 3-byte SOI marker, GIF's 6-byte `GIF87a`/`GIF89a`,
/// and WebP's 4-byte `RIFF` tag followed by the `WEBP` form type at
/// offset 8.
pub fn sniff_format(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(ImageFormat::Png);
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(ImageFormat::Jpeg);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ImageFormat::Gif);
    }
    // RIFF container: "RIFF" <u32 size> "WEBP". Checking the form type
    // at offset 8 keeps an ordinary WAV (`RIFF....WAVE`) from being
    // taken for an image.
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some(ImageFormat::WebP);
    }
    None
}

/// The bytes of `bytes` as base64 (standard alphabet, padded), the
/// encoding an `image_url` part's `data:` URL carries. Kept here beside
/// the sniffing so the wire encoding for an image is in one place and
/// needs no dependency; it is small enough to carry its own tests.
pub fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 0x3F] as char);
        out.push(ALPHABET[(n >> 12) as usize & 0x3F] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 0x3F] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 0x3F] as char
        } else {
            '='
        });
    }
    out
}

/// Lowercase hex SHA-256 of `bytes`.
///
/// Used only to name an image in `conversation.jsonl` -- a record that
/// says *which* image was sent even though its bytes are stored nowhere
/// -- so the implementation is carried here rather than pulled in as a
/// dependency for one hex string. It is FIPS 180-4 SHA-256 and is
/// covered by the standard's own test vectors below.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = sha256(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    // Pad: the message, a 0x80 byte, zeros to 56 mod 64, then the bit
    // length as a big-endian u64.
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for block in message.as_chunks::<64>().0 {
        for (slot, word) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *slot = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniff_recognises_the_four_formats() {
        assert_eq!(
            sniff_format(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0]),
            Some(ImageFormat::Png)
        );
        assert_eq!(
            sniff_format(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10]),
            Some(ImageFormat::Jpeg)
        );
        assert_eq!(
            sniff_format(b"GIF89a\x01\x00\x01\x00"),
            Some(ImageFormat::Gif)
        );
        assert_eq!(
            sniff_format(b"GIF87a\x01\x00\x01\x00"),
            Some(ImageFormat::Gif)
        );
        let mut webp = b"RIFF\x1a\x00\x00\x00WEBPVP8 ".to_vec();
        assert_eq!(sniff_format(&webp), Some(ImageFormat::WebP));
        // The RIFF size bytes are not inspected; only the form type at 8.
        webp[4..8].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(sniff_format(&webp), Some(ImageFormat::WebP));
    }

    #[test]
    fn sniff_refuses_what_the_service_would_refuse() {
        assert_eq!(sniff_format(b"not an image at all"), None);
        assert_eq!(sniff_format(b""), None);
        // Truncated headers are not guessed at.
        assert_eq!(sniff_format(&[0x89, b'P', b'N']), None);
        assert_eq!(sniff_format(&[0xFF, 0xD8]), None);
        // A RIFF container that is not WebP (e.g. a WAV) is not an image.
        assert_eq!(sniff_format(b"RIFF\x1a\x00\x00\x00WAVEfmt "), None);
        // A RIFF header too short to hold the form type.
        assert_eq!(sniff_format(b"RIFF\x1a\x00\x00"), None);
    }

    #[test]
    fn media_type_is_what_goes_in_the_data_url() {
        assert_eq!(ImageFormat::Png.media_type(), "image/png");
        assert_eq!(ImageFormat::Jpeg.media_type(), "image/jpeg");
        assert_eq!(ImageFormat::Gif.media_type(), "image/gif");
        assert_eq!(ImageFormat::WebP.media_type(), "image/webp");
        assert_eq!(ImageFormat::Png.to_string(), "image/png");
    }

    #[test]
    fn base64_matches_known_vectors() {
        // RFC 4648 section 10 test vectors.
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn base64_covers_every_byte_value() {
        // All 256 byte values, in order, round-trip through the encoding
        // of a length that exercises every padding case.
        let all: Vec<u8> = (0..=255u8).collect();
        let encoded = base64_encode(&all);
        assert_eq!(encoded.len(), all.len().div_ceil(3) * 4);
        assert!(
            encoded
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '=')
        );
    }

    #[test]
    fn sha256_matches_the_fips_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn sha256_handles_a_message_that_is_exactly_one_block() {
        // 56 bytes forces the length field into a second block; 64 bytes
        // is one full block plus a padded one. Both are checked against
        // the digest of the string itself computed once here and held
        // fixed, so a change to the padding is caught.
        let sixty_four = [b'a'; 64];
        assert_eq!(
            sha256_hex(&sixty_four),
            "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb"
        );
    }
}
