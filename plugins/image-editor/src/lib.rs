#![deny(clippy::pedantic, clippy::all, clippy::nursery, clippy::perf)]
//! Image transforms for Palim, as a WebAssembly plugin.
//!
//! The host decodes an image file and sends raw RGBA pixels
//! in horizontal bands through the byte convention of the
//! plugin host: the host allocates input with `palim_alloc`,
//! calls `transform_image`, reads the packed output range,
//! and releases both buffers with `palim_free`. One band per
//! call keeps every payload inside the host byte cap however
//! tall the image is; the host places a flipped band at the
//! mirrored position, so `flip_vertical` only reverses rows
//! within the band it receives.
//!
//! Wire format, both directions, little-endian:
//!
//! - bytes 0..8: magic `PALIMIMG`
//! - byte 8: protocol version, 1
//! - byte 9: operation (see [`OP_GRAYSCALE`] and friends);
//!   [`OP_ERROR`] in a reply means the input was rejected
//!   and the parameter field carries an error code
//! - bytes 10..12: parameter, `i16`; the brightness delta
//!   for [`OP_BRIGHTNESS`], zero for the other operations
//! - bytes 12..16: band width in pixels, `u32`
//! - bytes 16..20: band height in rows, `u32`
//! - bytes 20..: `width * rows * 4` bytes of RGBA pixels,
//!   row-major, no padding
//!
//! Alpha is preserved by every operation. A rejected input
//! replies with the header alone, operation [`OP_ERROR`],
//! and one of the `ERR_*` codes in the parameter field;
//! nothing is partially transformed.

/// Magic prefix of every request and reply.
pub const MAGIC: &[u8; 8] = b"PALIMIMG";
/// Protocol version this plugin speaks.
pub const PROTOCOL_VERSION: u8 = 1;
/// Header size in bytes; pixels follow it.
pub const HEADER_BYTES: usize = 20;

/// Convert to grayscale (ITU-R BT.601 luma, rounded).
pub const OP_GRAYSCALE: u8 = 1;
/// Invert the color channels.
pub const OP_INVERT: u8 = 2;
/// Add the parameter (-255..=255) to each color channel,
/// clamped to 0..=255.
pub const OP_BRIGHTNESS: u8 = 3;
/// Mirror each row left to right.
pub const OP_FLIP_HORIZONTAL: u8 = 4;
/// Reverse the rows within the band.
pub const OP_FLIP_VERTICAL: u8 = 5;
/// Reply operation for a rejected input.
pub const OP_ERROR: u8 = 0xff;

/// The input was shorter than the header.
pub const ERR_SHORT_INPUT: i16 = 1;
/// The magic or protocol version did not match.
pub const ERR_BAD_MAGIC: i16 = 2;
/// The operation byte is not one this plugin implements.
pub const ERR_UNKNOWN_OPERATION: i16 = 3;
/// Width or rows was zero, or the pixel bytes did not
/// match the declared dimensions exactly.
pub const ERR_BAD_DIMENSIONS: i16 = 4;
/// The parameter was outside the operation's range.
pub const ERR_BAD_PARAMETER: i16 = 5;

/// Transforms one band of RGBA pixels per the wire format
/// in the crate documentation. Always returns a reply:
/// the transformed band, or an [`OP_ERROR`] header naming
/// why the input was rejected.
///
/// # Example
///
/// ```
/// use palim_image_editor::{transform, HEADER_BYTES, MAGIC, OP_INVERT};
///
/// let mut input = Vec::new();
/// input.extend_from_slice(MAGIC);
/// input.extend_from_slice(&[1, OP_INVERT]);
/// input.extend_from_slice(&0i16.to_le_bytes());
/// input.extend_from_slice(&1u32.to_le_bytes());
/// input.extend_from_slice(&1u32.to_le_bytes());
/// input.extend_from_slice(&[10, 20, 30, 40]);
/// let output = transform(&input);
/// assert_eq!(&output[HEADER_BYTES..], &[245, 235, 225, 40]);
/// ```
#[must_use]
pub fn transform(input: &[u8]) -> Vec<u8> {
    match parse(input) {
        Ok(band) => {
            let mut output = input.to_vec();
            apply(&band, &mut output[HEADER_BYTES..]);
            output
        }
        Err(code) => error_reply(code),
    }
}

struct Band {
    operation: u8,
    parameter: i16,
    width: usize,
    rows: usize,
}

fn parse(input: &[u8]) -> Result<Band, i16> {
    if input.len() < HEADER_BYTES {
        return Err(ERR_SHORT_INPUT);
    }
    if &input[0..8] != MAGIC || input[8] != PROTOCOL_VERSION {
        return Err(ERR_BAD_MAGIC);
    }
    let operation = input[9];
    if !matches!(
        operation,
        OP_GRAYSCALE | OP_INVERT | OP_BRIGHTNESS | OP_FLIP_HORIZONTAL | OP_FLIP_VERTICAL
    ) {
        return Err(ERR_UNKNOWN_OPERATION);
    }
    let parameter = i16::from_le_bytes([input[10], input[11]]);
    if operation == OP_BRIGHTNESS && !(-255..=255).contains(&parameter) {
        return Err(ERR_BAD_PARAMETER);
    }
    let width = u32::from_le_bytes([input[12], input[13], input[14], input[15]]);
    let rows = u32::from_le_bytes([input[16], input[17], input[18], input[19]]);
    let pixels = u64::from(width)
        .checked_mul(u64::from(rows))
        .and_then(|count| count.checked_mul(4));
    let expected = pixels.and_then(|bytes| usize::try_from(bytes).ok());
    if width == 0 || rows == 0 || expected != Some(input.len() - HEADER_BYTES) {
        return Err(ERR_BAD_DIMENSIONS);
    }
    Ok(Band {
        operation,
        parameter,
        width: usize::try_from(width).map_err(|_| ERR_BAD_DIMENSIONS)?,
        rows: usize::try_from(rows).map_err(|_| ERR_BAD_DIMENSIONS)?,
    })
}

fn error_reply(code: i16) -> Vec<u8> {
    let mut reply = Vec::with_capacity(HEADER_BYTES);
    reply.extend_from_slice(MAGIC);
    reply.push(PROTOCOL_VERSION);
    reply.push(OP_ERROR);
    reply.extend_from_slice(&code.to_le_bytes());
    reply.extend_from_slice(&0u32.to_le_bytes());
    reply.extend_from_slice(&0u32.to_le_bytes());
    reply
}

fn apply(band: &Band, pixels: &mut [u8]) {
    match band.operation {
        OP_GRAYSCALE => {
            for pixel in pixels.as_chunks_mut::<4>().0.iter_mut() {
                let luma = (299 * u32::from(pixel[0])
                    + 587 * u32::from(pixel[1])
                    + 114 * u32::from(pixel[2])
                    + 500)
                    / 1000;
                let gray = u8::try_from(luma).unwrap_or(u8::MAX);
                pixel[0] = gray;
                pixel[1] = gray;
                pixel[2] = gray;
            }
        }
        OP_INVERT => {
            for pixel in pixels.as_chunks_mut::<4>().0.iter_mut() {
                pixel[0] = 255 - pixel[0];
                pixel[1] = 255 - pixel[1];
                pixel[2] = 255 - pixel[2];
            }
        }
        OP_BRIGHTNESS => {
            let delta = i32::from(band.parameter);
            for pixel in pixels.as_chunks_mut::<4>().0.iter_mut() {
                for channel in &mut pixel[0..3] {
                    let shifted = (i32::from(*channel) + delta).clamp(0, 255);
                    *channel = u8::try_from(shifted).unwrap_or(u8::MAX);
                }
            }
        }
        OP_FLIP_HORIZONTAL => {
            let row_bytes = band.width * 4;
            for row in pixels.chunks_exact_mut(row_bytes) {
                for left in 0..band.width / 2 {
                    let right = band.width - 1 - left;
                    for channel in 0..4 {
                        row.swap(left * 4 + channel, right * 4 + channel);
                    }
                }
            }
        }
        OP_FLIP_VERTICAL => {
            let row_bytes = band.width * 4;
            for top in 0..band.rows / 2 {
                let bottom = band.rows - 1 - top;
                for offset in 0..row_bytes {
                    pixels.swap(top * row_bytes + offset, bottom * row_bytes + offset);
                }
            }
        }
        /* parse() admits only the operations above. */
        _ => {}
    }
}

/// Reserves `len` bytes for the host to write a request
/// into, per the plugin byte convention. Returns -1 when
/// the length is not positive or allocation fails.
///
/// # Safety
///
/// The returned pointer is owned by the caller until it is
/// released with [`palim_free`] at the same length. This is
/// the host-facing allocator export; Rust callers use
/// [`transform`] instead.
#[no_mangle]
pub extern "C" fn palim_alloc(len: i32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return -1;
    };
    if len == 0 {
        return -1;
    }
    let mut buffer = vec![0u8; len].into_boxed_slice();
    let ptr = buffer.as_mut_ptr();
    std::mem::forget(buffer);
    i32::try_from(ptr as usize).unwrap_or(-1)
}

/// Releases a buffer from [`palim_alloc`] or from
/// [`transform_image`], per the plugin byte convention.
///
/// # Safety
///
/// `ptr` and `len` must be exactly a pair this module
/// handed out, released once. The host guarantees this;
/// Rust callers use [`transform`] instead.
#[no_mangle]
pub unsafe extern "C" fn palim_free(ptr: i32, len: i32) {
    let (Ok(ptr), Ok(len)) = (usize::try_from(ptr), usize::try_from(len)) else {
        return;
    };
    if ptr == 0 || len == 0 {
        return;
    }
    // SAFETY: the caller contract above; both hand-out
    // paths leak a boxed slice of exactly this length.
    drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr as *mut u8, len)) });
}

/// Transforms the band at `ptr..ptr + len` and returns the
/// reply range packed as `(out_ptr << 32) | out_len`, per
/// the plugin byte convention.
///
/// # Safety
///
/// `ptr..ptr + len` must be readable guest memory the host
/// allocated with [`palim_alloc`]. The host guarantees
/// this; Rust callers use [`transform`] instead.
#[no_mangle]
pub unsafe extern "C" fn transform_image(ptr: i32, len: i32) -> i64 {
    let (Ok(ptr), Ok(len)) = (usize::try_from(ptr), usize::try_from(len)) else {
        return pack(error_reply(ERR_SHORT_INPUT));
    };
    // SAFETY: the caller contract above.
    let input = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
    pack(transform(input))
}

fn pack(reply: Vec<u8>) -> i64 {
    let mut reply = reply.into_boxed_slice();
    let len = reply.len();
    let ptr = reply.as_mut_ptr();
    std::mem::forget(reply);
    let packed = ((ptr as u64) << 32) | (len as u64);
    i64::from_ne_bytes(packed.to_ne_bytes())
}

#[cfg(test)]
mod tests {
    use super::{
        transform, ERR_BAD_DIMENSIONS, ERR_BAD_MAGIC, ERR_BAD_PARAMETER, ERR_SHORT_INPUT,
        ERR_UNKNOWN_OPERATION, HEADER_BYTES, MAGIC, OP_BRIGHTNESS, OP_ERROR, OP_FLIP_HORIZONTAL,
        OP_FLIP_VERTICAL, OP_GRAYSCALE, OP_INVERT,
    };

    fn band(operation: u8, parameter: i16, width: u32, rows: u32, pixels: &[u8]) -> Vec<u8> {
        let mut input = Vec::new();
        input.extend_from_slice(MAGIC);
        input.extend_from_slice(&[1, operation]);
        input.extend_from_slice(&parameter.to_le_bytes());
        input.extend_from_slice(&width.to_le_bytes());
        input.extend_from_slice(&rows.to_le_bytes());
        input.extend_from_slice(pixels);
        input
    }

    fn pixels(output: &[u8]) -> &[u8] {
        &output[HEADER_BYTES..]
    }

    #[test]
    fn grayscale_uses_bt601_luma_and_keeps_alpha() {
        /* Pure red: (299 * 255 + 500) / 1000 = 76. */
        let output = transform(&band(
            OP_GRAYSCALE,
            0,
            2,
            1,
            &[255, 0, 0, 128, 0, 0, 0, 255],
        ));
        assert_eq!(pixels(&output), &[76, 76, 76, 128, 0, 0, 0, 255]);
    }

    #[test]
    fn invert_and_brightness_clamp_and_keep_alpha() {
        let output = transform(&band(OP_INVERT, 0, 1, 1, &[0, 128, 255, 7]));
        assert_eq!(pixels(&output), &[255, 127, 0, 7]);
        let output = transform(&band(OP_BRIGHTNESS, 30, 1, 1, &[250, 10, 0, 7]));
        assert_eq!(pixels(&output), &[255, 40, 30, 7]);
        let output = transform(&band(OP_BRIGHTNESS, -30, 1, 1, &[250, 10, 0, 7]));
        assert_eq!(pixels(&output), &[220, 0, 0, 7]);
    }

    #[test]
    fn flips_move_whole_pixels() {
        let row = [1, 0, 0, 255, 2, 0, 0, 255, 3, 0, 0, 255];
        let output = transform(&band(OP_FLIP_HORIZONTAL, 0, 3, 1, &row));
        assert_eq!(pixels(&output), &[3, 0, 0, 255, 2, 0, 0, 255, 1, 0, 0, 255]);
        let column = [1, 0, 0, 255, 2, 0, 0, 255];
        let output = transform(&band(OP_FLIP_VERTICAL, 0, 1, 2, &column));
        assert_eq!(pixels(&output), &[2, 0, 0, 255, 1, 0, 0, 255]);
    }

    #[test]
    fn hostile_inputs_are_rejected_whole() {
        let cases: Vec<(Vec<u8>, i16)> = vec![
            (vec![0; 4], ERR_SHORT_INPUT),
            (band(OP_INVERT, 0, 1, 1, &[0, 0, 0, 0])[..].to_vec(), 0),
            (band(99, 0, 1, 1, &[0, 0, 0, 0]), ERR_UNKNOWN_OPERATION),
            (
                band(OP_BRIGHTNESS, 256, 1, 1, &[0, 0, 0, 0]),
                ERR_BAD_PARAMETER,
            ),
            (band(OP_INVERT, 0, 0, 1, &[]), ERR_BAD_DIMENSIONS),
            (band(OP_INVERT, 0, 2, 1, &[0, 0, 0, 0]), ERR_BAD_DIMENSIONS),
            (
                band(OP_INVERT, 0, u32::MAX, u32::MAX, &[]),
                ERR_BAD_DIMENSIONS,
            ),
        ];
        for (input, code) in cases {
            let output = transform(&input);
            if code == 0 {
                assert_ne!(output[9], OP_ERROR);
                continue;
            }
            assert_eq!(output.len(), HEADER_BYTES);
            assert_eq!(output[9], OP_ERROR);
            assert_eq!(i16::from_le_bytes([output[10], output[11]]), code);
        }
        let mut wrong_magic = band(OP_INVERT, 0, 1, 1, &[0, 0, 0, 0]);
        wrong_magic[0] = b'X';
        let output = transform(&wrong_magic);
        assert_eq!(output[9], OP_ERROR);
        assert_eq!(i16::from_le_bytes([output[10], output[11]]), ERR_BAD_MAGIC);
    }
}
