//! Offline QR codec: image bytes -> text payload, and payload -> QR images.
//!
//! Mirrors `archived/go/internal/qrimg` for decoding: PNG/JPEG only, size guards, single symbol.
//! The decoded payload is NOT interpreted here; callers must pass it through
//! `totpvault_totp::parse_uri` so non-TOTP content fails closed.
//!
//! Encoding supports multi-symbol transfers (`TQ1` framing), the same idea the old Google
//! Authenticator backup flow used: each QR carries one numbered slice plus a whole-payload
//! checksum, so a short recovery key is one symbol and an arbitrarily large blob can be
//! carried as a slideshow.

use base64::Engine;
use std::io::Cursor;

pub const MAX_IMAGE_BYTES: usize = 5 << 20;
pub const MAX_DIMENSION: u32 = 4000;
pub const MAX_PIXELS: u64 = 16_000_000;
pub const MAX_TEXT_LEN: usize = 8192;
/// Screenshots get their own size guards: a captured desktop may be a 5K/8K image, while a
/// clipboard image stays at the tighter limits above.
pub const MAX_SCREEN_BYTES: usize = 48 << 20;
pub const MAX_SCREEN_DIMENSION: u32 = 8192;
pub const MAX_SCREEN_PIXELS: u64 = 40_000_000;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("image is empty")]
    Empty,
    #[error("image exceeds 5 MiB limit")]
    TooBig,
    #[error("clipboard does not hold a readable PNG/JPEG image")]
    Unreadable,
    #[error("image dimensions out of range")]
    BadDims,
    #[error("image has too many pixels")]
    TooManyPixels,
    #[error("no QR code found in image")]
    NotFound,
    #[error("could not decode QR code")]
    DecodeFailed,
    #[error("QR code holds no text")]
    NoText,
    #[error("QR code content is too long")]
    TooLong,
    #[error("malformed QR transfer frame")]
    BadFrame,
    #[error("QR transfer set has a missing frame")]
    MissingFrame,
    #[error("QR transfer checksum mismatch")]
    ChecksumMismatch,
    #[error("QR transfer has too many frames")]
    TooManyFrames,
    #[error("could not encode QR code")]
    EncodeFailed,
}

/// Decode PNG/JPEG bytes holding a single QR code into its text.
pub fn decode_bytes(data: &[u8]) -> Result<String, Error> {
    if data.is_empty() {
        return Err(Error::Empty);
    }
    if data.len() > MAX_IMAGE_BYTES {
        return Err(Error::TooBig);
    }
    let reader = image::ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|_| Error::Unreadable)?;
    match reader.format() {
        Some(image::ImageFormat::Png) | Some(image::ImageFormat::Jpeg) => {}
        _ => return Err(Error::Unreadable),
    }
    let (w, h) = reader.into_dimensions().map_err(|_| Error::Unreadable)?;
    if w == 0 || h == 0 || w > MAX_DIMENSION || h > MAX_DIMENSION {
        return Err(Error::BadDims);
    }
    if (w as u64) * (h as u64) > MAX_PIXELS {
        return Err(Error::TooManyPixels);
    }
    let img = image::load_from_memory(data).map_err(|_| Error::Unreadable)?;
    decode_gray(&img.to_luma8())
}

/// Decode a screenshot of the user's own desktop.
///
/// A screen is trusted input (the app just captured it), and a 5K or 8K display is normal, so
/// this path is looser than the clipboard one: a 4000 px width limit would reject every
/// ultra-wide desktop. The pixel ceiling still bounds the luma allocation, and the payload is
/// not interpreted here — callers run it through the same strict per-target parser as a camera
/// frame, so arbitrary QR content fails closed.
pub fn decode_screen_bytes(data: &[u8]) -> Result<String, Error> {
    if data.is_empty() {
        return Err(Error::Empty);
    }
    if data.len() > MAX_SCREEN_BYTES {
        return Err(Error::TooBig);
    }
    let reader = image::ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|_| Error::Unreadable)?;
    match reader.format() {
        Some(image::ImageFormat::Png) | Some(image::ImageFormat::Jpeg) => {}
        _ => return Err(Error::Unreadable),
    }
    let (w, h) = reader.into_dimensions().map_err(|_| Error::Unreadable)?;
    if w == 0 || h == 0 || w > MAX_SCREEN_DIMENSION || h > MAX_SCREEN_DIMENSION {
        return Err(Error::BadDims);
    }
    if (w as u64) * (h as u64) > MAX_SCREEN_PIXELS {
        return Err(Error::TooManyPixels);
    }
    let img = image::load_from_memory(data).map_err(|_| Error::Unreadable)?;
    let gray = img.to_luma8();
    decode_gray(&gray)
}

/// Decode a live camera frame (straight-alpha RGBA8, rows top-to-bottom) into its text.
///
/// This is the camera twin of `decode_bytes`: the webcam produces raw pixels, not a PNG,
/// so going through the image encoder/decoder on every frame would waste work. The same
/// size guards apply, and the payload is still *not* interpreted here — callers must run
/// it through `totpvault_totp::parse_uri` (or the TQ1/Google parsers) so arbitrary QR
/// content fails closed.
pub fn decode_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<String, Error> {
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(Error::BadDims);
    }
    if (width as u64) * (height as u64) > MAX_PIXELS {
        return Err(Error::TooManyPixels);
    }
    if rgba.len() != width as usize * height as usize * 4 {
        return Err(Error::Unreadable);
    }
    let img = image::RgbaImage::from_raw(width, height, rgba.to_vec()).ok_or(Error::Unreadable)?;
    let gray = image::DynamicImage::ImageRgba8(img).to_luma8();
    decode_gray(&gray)
}

/// Shared QR detection for both byte and camera inputs.
///
/// `TryHarder` covers skewed, blurred and rescaled captures (a photo of a screen), and
/// `AlsoInverted` retries white-on-black symbols, which only costs a second pass when the
/// normal orientation failed. The caller still parses the text strictly, so arbitrary QR
/// content fails closed.
fn decode_gray(gray: &image::GrayImage) -> Result<String, Error> {
    use rxing::common::HybridBinarizer;
    use rxing::{BarcodeFormat, BinaryBitmap, DecodeHints, Exceptions, MultiFormatReader, Reader};

    let (width, height) = gray.dimensions();
    let source = rxing::Luma8LuminanceSource::new(gray.as_raw().clone(), width, height)
        .map_err(|_| Error::Unreadable)?;
    let mut bitmap = BinaryBitmap::new(HybridBinarizer::new(source));
    let hints = DecodeHints {
        TryHarder: Some(true),
        AlsoInverted: Some(true),
        PossibleFormats: Some(std::collections::HashSet::from([BarcodeFormat::QR_CODE])),
        ..Default::default()
    };
    let mut reader = MultiFormatReader::default();
    let result = match reader.decode_with_hints(&mut bitmap, &hints) {
        Ok(result) => result,
        Err(Exceptions::NotFoundException(_)) => return Err(Error::NotFound),
        Err(_) => return Err(Error::DecodeFailed),
    };
    let text = result.getText().trim().to_string();
    if text.is_empty() {
        return Err(Error::NoText);
    }
    if text.len() > MAX_TEXT_LEN {
        return Err(Error::TooLong);
    }
    Ok(text)
}

// ---- Multi-symbol encoding (TQ1) -------------------------------------------------------

/// Maximum bytes of raw payload carried by one symbol. Sized so a whole vault container
/// fits into a handful of frames: the receive side captures one screenshot per frame, so
/// frame count is the cost that matters, not per-symbol density.
pub const CHUNK_BYTES: usize = 700;
/// Whole-payload ceiling of one transfer (`CHUNK_BYTES * MAX_FRAMES` ≈ 44 KiB), which is
/// several times the largest plausible vault and still inside a single-byte count field.
pub const MAX_FRAMES: usize = 64;
const FRAME_PREFIX: &str = "TQ1";

fn b64url() -> base64::engine::general_purpose::GeneralPurpose {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in bytes {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Split an arbitrary byte payload into numbered QR frame strings. Each frame is
/// `TQ1/<total>/<index>/<crc32>/<base64url chunk>` — self-describing, so frames may be
/// displayed in any order and a partial set is detected rather than silently accepted.
pub fn encode_frames(payload: &[u8]) -> Vec<String> {
    encode_frames_with_chunk(payload, CHUNK_BYTES)
}

fn encode_frames_with_chunk(payload: &[u8], chunk: usize) -> Vec<String> {
    let chunk = chunk.clamp(1, 4096);
    let chunks: Vec<&[u8]> = if payload.is_empty() {
        vec![&[]]
    } else {
        payload.chunks(chunk).collect()
    };
    let total = chunks.len();
    let checksum = crc32(payload);
    chunks
        .iter()
        .enumerate()
        .map(|(i, part)| {
            format!(
                "{FRAME_PREFIX}/{total}/{}/{checksum:08x}/{}",
                i + 1,
                b64url().encode(part)
            )
        })
        .collect()
}

/// Reassemble a payload from QR frames, in any order. Fails closed on duplicates, gaps,
/// mixed sessions and checksum mismatch.
pub fn decode_frames(frames: &[String]) -> Result<Vec<u8>, Error> {
    if frames.is_empty() {
        return Err(Error::MissingFrame);
    }
    let mut parts: Vec<Option<&str>> = Vec::new();
    let mut checksum = None;
    for frame in frames {
        let mut it = frame.split('/');
        let (Some(prefix), Some(total), Some(index), Some(crc), Some(chunk), None) = (
            it.next(),
            it.next(),
            it.next(),
            it.next(),
            it.next(),
            it.next(),
        ) else {
            return Err(Error::BadFrame);
        };
        if prefix != FRAME_PREFIX {
            return Err(Error::BadFrame);
        }
        let total: usize = total.parse().map_err(|_| Error::BadFrame)?;
        let index: usize = index.parse().map_err(|_| Error::BadFrame)?;
        if total == 0 || total > MAX_FRAMES || index == 0 || index > total {
            return Err(Error::BadFrame);
        }
        let crc = u32::from_str_radix(crc, 16).map_err(|_| Error::BadFrame)?;
        if let Some(expected) = checksum {
            if expected != crc || parts.len() != total {
                return Err(Error::BadFrame);
            }
        } else {
            checksum = Some(crc);
            parts.resize(total, None);
        }
        if parts[index - 1].is_some() {
            return Err(Error::BadFrame);
        }
        parts[index - 1] = Some(chunk);
    }
    let checksum = checksum.ok_or(Error::MissingFrame)?;
    if parts.iter().any(Option::is_none) {
        return Err(Error::MissingFrame);
    }
    let mut out = Vec::new();
    for part in parts {
        out.extend_from_slice(
            &b64url()
                .decode(part.unwrap_or_default())
                .map_err(|_| Error::BadFrame)?,
        );
    }
    if crc32(&out) != checksum {
        return Err(Error::ChecksumMismatch);
    }
    Ok(out)
}

/// Render one frame to a square RGBA buffer (black modules on white, four-module quiet
/// zone). `module_px` is the integer pixel size of one module; 6 or 8 works well on screen.
pub fn frame_to_rgba(frame: &str, module_px: u32) -> Result<(u32, u32, Vec<u8>), Error> {
    use qrcode::{EcLevel, QrCode, types::Color};

    let code = QrCode::with_error_correction_level(frame.as_bytes(), EcLevel::M)
        .map_err(|_| Error::EncodeFailed)?;
    let modules = code.width() as u32;
    let px = module_px.clamp(1, 32) as usize;
    let side = (modules + 8) as usize * px; // 4 modules of quiet zone on each side
    let mut rgba = vec![255u8; side * side * 4];
    for y in 0..modules as usize {
        for x in 0..modules as usize {
            if code[(x, y)] == Color::Dark {
                for py in (y + 4) * px..(y + 5) * px {
                    for pxx in (x + 4) * px..(x + 5) * px {
                        let at = (py * side + pxx) * 4;
                        rgba[at] = 0;
                        rgba[at + 1] = 0;
                        rgba[at + 2] = 0;
                    }
                }
            }
        }
    }
    Ok((side as u32, side as u32, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Uses only the public RFC 6238 test secret, never real user data.
    const TEST_URI: &str = "otpauth://totp/Example:alice?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Example&digits=6&period=30&algorithm=SHA1";

    fn encode_uri(text: &str) -> Vec<u8> {
        let code = qrcode::QrCode::new(text.as_bytes()).unwrap();
        let img = code.render::<image::Luma<u8>>().build();
        let mut buf = Vec::new();
        let mut cur = Cursor::new(&mut buf);
        img.write_to(&mut cur, image::ImageFormat::Png).unwrap();
        buf
    }

    #[test]
    fn round_trip() {
        let png = encode_uri(TEST_URI);
        let text = decode_bytes(&png).unwrap();
        assert_eq!(text, TEST_URI);
        assert!(totpvault_totp::parse_uri(&text).is_ok());
    }

    #[test]
    fn camera_rgba_frame_decodes_without_a_png_round_trip() {
        let (w, h, rgba) = frame_to_rgba(TEST_URI, 4).unwrap();
        assert_eq!(decode_rgba(w, h, &rgba).unwrap(), TEST_URI);
        // Wrong buffer length and zero dimensions fail closed like decode_bytes.
        assert_eq!(
            decode_rgba(w, h, &rgba[..10]).unwrap_err(),
            Error::Unreadable
        );
        assert_eq!(decode_rgba(0, h, &rgba).unwrap_err(), Error::BadDims);
    }

    /// A 5K desktop is normal input for the screen-capture path, while the clipboard
    /// limits still refuse that image; the symbol must be found in the larger page.
    #[test]
    fn screen_capture_reads_a_wide_desktop_that_the_clipboard_path_rejects() {
        let png = encode_uri(TEST_URI);
        let symbol = image::load_from_memory(&png).unwrap().to_rgba8();
        let mut page = image::RgbaImage::from_pixel(5000, 900, image::Rgba([20, 20, 24, 255]));
        image::imageops::overlay(&mut page, &symbol, 300, 100);
        let mut wide = Vec::new();
        page.write_to(&mut Cursor::new(&mut wide), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(decode_screen_bytes(&wide).unwrap(), TEST_URI);
        assert_eq!(decode_bytes(&wide).unwrap_err(), Error::BadDims);
    }

    #[test]
    fn non_totp_decodes_but_caller_rejects() {
        let png = encode_uri("https://example.com");
        let text = decode_bytes(&png).unwrap();
        assert_eq!(text, "https://example.com");
        assert!(totpvault_totp::parse_uri(&text).is_err());
    }

    /// Phone screens in dark mode show the same payload as white modules on black. The
    /// decoder retries inverted symbols, so a screenshot of that screen must still read.
    #[test]
    fn inverted_symbol_decodes_to_the_same_text() {
        let png = encode_uri(TEST_URI);
        let mut gray = image::load_from_memory(&png).unwrap().to_luma8();
        for pixel in gray.pixels_mut() {
            pixel[0] = 255 - pixel[0];
        }
        let mut buf = Vec::new();
        gray.write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(decode_bytes(&buf).unwrap(), TEST_URI);
    }

    fn solid_png(w: u32, h: u32) -> Vec<u8> {
        let img = image::GrayImage::from_pixel(w, h, image::Luma([255u8]));
        let mut buf = Vec::new();
        let mut cur = Cursor::new(&mut buf);
        img.write_to(&mut cur, image::ImageFormat::Png).unwrap();
        buf
    }

    #[test]
    fn rejects() {
        assert_eq!(decode_bytes(&[]).unwrap_err(), Error::Empty);
        assert_eq!(
            decode_bytes(b"not an image").unwrap_err(),
            Error::Unreadable
        );
        assert_eq!(
            decode_bytes(&solid_png(100, 100)).unwrap_err(),
            Error::NotFound
        );
        assert_eq!(
            decode_bytes(&vec![0u8; (5 << 20) + 1]).unwrap_err(),
            Error::TooBig
        );
        // A single QR symbol holds at most ~7089 chars, below the 8192 text
        // guard, so overlong payloads are rejected downstream by
        // totpvault-totp (covered in totp tests). The length check in
        // decode_bytes stays as defense-in-depth.
    }

    /// Deterministic xorshift64 (fixed seed): reproducible hostile inputs.
    fn xorshift(state: &mut u64) -> u64 {
        let mut x = *state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *state = x;
        x
    }

    /// Hostile image bytes must fail closed, never panic: this is the
    /// untrusted-clipboard surface (malicious screenshots hit the PNG/JPEG
    /// decoder and QR detector before any validation). Deterministic
    /// complement to libFuzzer.
    #[test]
    fn hostile_images_never_panic() {
        let corpus: Vec<Vec<u8>> = vec![
            encode_uri(TEST_URI),
            solid_png(64, 64),
            vec![],
            b"not an image".to_vec(),
            vec![0u8; 128],
            vec![0xffu8; 256],
            b"\x89PNG\r\n\x1a\n".to_vec(),
        ];
        let mut st = 0x27d4eb2f165667c5u64;
        for _ in 0..600 {
            let src = &corpus[(xorshift(&mut st) as usize) % corpus.len()];
            let mut b = src.clone();
            let ops = 1 + (xorshift(&mut st) % 3) as usize;
            for _ in 0..ops {
                if b.is_empty() {
                    b.push((xorshift(&mut st) & 0xff) as u8);
                    continue;
                }
                match xorshift(&mut st) % 4 {
                    0 => {
                        let p = (xorshift(&mut st) as usize) % b.len();
                        b[p] = (xorshift(&mut st) & 0xff) as u8;
                    }
                    1 => {
                        let p = (xorshift(&mut st) as usize) % (b.len() + 1);
                        b.insert(p, (xorshift(&mut st) & 0xff) as u8);
                    }
                    2 => {
                        let p = (xorshift(&mut st) as usize) % b.len();
                        b.remove(p);
                    }
                    _ => {
                        let cut = (xorshift(&mut st) as usize) % (b.len() + 1);
                        b.truncate(cut);
                    }
                }
            }
            let _ = decode_bytes(&b);
        }
    }

    #[test]
    fn recovery_key_fits_one_frame() {
        let rk = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567ABCDEFGHIJKLMNOPQRSTUV";
        let frames = encode_frames(rk);
        assert_eq!(frames.len(), 1);
        assert!(frames[0].starts_with("TQ1/1/1/"));
        assert_eq!(decode_frames(&frames).unwrap(), rk);
    }

    #[test]
    fn large_payload_round_trips_in_any_order() {
        let payload: Vec<u8> = (0..600u32).map(|i| (i % 251) as u8).collect();
        let mut frames = encode_frames_with_chunk(&payload, 120);
        assert_eq!(frames.len(), 5);
        frames.reverse();
        assert_eq!(decode_frames(&frames).unwrap(), payload);
    }

    #[test]
    fn transfer_fails_closed_on_gaps_and_mixed_sessions() {
        let payload = vec![7u8; 300];
        let frames = encode_frames_with_chunk(&payload, 120);
        let missing = frames[..2].to_vec();
        assert_eq!(decode_frames(&missing).unwrap_err(), Error::MissingFrame);
        let mut mixed = frames[..2].to_vec();
        mixed.push(encode_frames_with_chunk(b"other", 120)[0].clone());
        assert_eq!(decode_frames(&mixed).unwrap_err(), Error::BadFrame);
        let mut corrupt = frames.clone();
        corrupt[1].push('A');
        let e = decode_frames(&corrupt).unwrap_err();
        assert!(matches!(e, Error::ChecksumMismatch | Error::BadFrame));
    }

    #[test]
    fn worst_case_frame_encodes_and_decodes_as_an_image() {
        let payload = vec![b'z'; 64 * CHUNK_BYTES];
        let frames = encode_frames(&payload);
        assert_eq!(frames.len(), MAX_FRAMES);
        let (w, h, rgba) = frame_to_rgba(&frames[63], 6).unwrap();
        let img = image::RgbaImage::from_raw(w, h, rgba).unwrap();
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(decode_bytes(&png).unwrap(), frames[63]);
    }

    /// The receive side captures a screenshot, not a cropped symbol: one code on a dark page
    /// with margins. rxing must find it there, or the whole transfer flow is theoretical.
    #[test]
    fn a_frame_is_found_inside_a_dark_screenshot() {
        let frames = encode_frames(&vec![b's'; 8 * 1024]);
        let frame = frames.first().unwrap().clone();
        let (w, h, rgba) = frame_to_rgba(&frame, 3).unwrap();
        let sym = image::RgbaImage::from_raw(w, h, rgba).unwrap();
        let mut page =
            image::RgbaImage::from_pixel(w + 80, h + 240, image::Rgba([18, 18, 20, 255]));
        image::imageops::overlay(&mut page, &sym, 40, 120);
        let mut png = Vec::new();
        page.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(decode_bytes(&png).unwrap(), frame);
    }
    /// A dense frame shown at the smallest module size the backup screen uses must still
    /// survive a screenshot round trip: the receive side reads exact pixels, not a camera.
    #[test]
    fn dense_frame_survives_the_smallest_on_screen_render() {
        let payload = vec![b'q'; 12 * 1024];
        let frames = encode_frames(&payload);
        assert_eq!(frames.len(), 18, "12 KiB must stay a short slideshow");
        let last = frames.last().unwrap().clone();
        let (w, h, rgba) = frame_to_rgba(&last, 2).unwrap();
        assert!(
            w <= 340,
            "smallest render must fit the phone-width body: {w}px"
        );
        let img = image::RgbaImage::from_raw(w, h, rgba).unwrap();
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(decode_bytes(&png).unwrap(), last);
    }
}
