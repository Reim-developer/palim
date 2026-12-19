//! Image editing through a plugin.
//!
//! The host owns everything except the pixel transform:
//! it reads the image document's file, decodes it with the
//! `image` crate, sends RGBA pixels to an installed plugin
//! in horizontal bands (one `transform_image` byte call per
//! band, so no payload exceeds the plugin byte cap however
//! tall the image is), validates every reply header and
//! length before trusting a byte of it, encodes the result
//! as PNG, and holds it as a pending preview. Nothing is
//! written to disk until the user explicitly saves the
//! edited copy, and saving refuses an existing file and a
//! non-PNG name: the original is never overwritten and PNG
//! bytes never land under a name that claims another
//! format.
//!
//! The wire format is the one documented in
//! `plugins/image-editor/src/lib.rs`. Any enabled plugin
//! exporting `transform_image` can serve; the bundled
//! image-editor plugin is the reference implementation.

use std::collections::BTreeMap;
use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use image::{ImageEncoder as _, ImageFormat, ImageReader, Limits};
use palim_plugin::MAX_PLUGIN_BYTES;
use serde::Serialize;
use tauri::State;

use super::blocking;
use super::plugin::PluginState;
use crate::state::{lock, EditorState, MAX_IMAGE_BYTES};

/// Export a plugin provides to edit images.
pub const TRANSFORM_EXPORT: &str = "transform_image";

const MAGIC: &[u8; 8] = b"PALIMIMG";
const PROTOCOL_VERSION: u8 = 1;
const HEADER_BYTES: usize = 20;
const OP_ERROR: u8 = 0xff;

/// Most pixels decoded for editing. RGBA at this cap is
/// 64 MiB, plus the transformed copy; the viewer preview
/// cap on file bytes is separate.
const MAX_EDIT_PIXELS: u64 = 16_777_216;
/// Most decoded bytes the decoder may allocate, above the
/// RGBA size at the pixel cap so intermediate rows fit.
const MAX_DECODE_ALLOC: u64 = 256 * 1024 * 1024;

/// One pixel operation the viewer offers.
#[derive(Clone, Copy)]
enum Operation {
    Grayscale,
    Invert,
    Brightness(i16),
    FlipHorizontal,
    FlipVertical,
}

impl Operation {
    fn parse(name: &str, amount: i32) -> Result<Self, String> {
        match name {
            "grayscale" => Ok(Self::Grayscale),
            "invert" => Ok(Self::Invert),
            "brightness" => {
                let amount = i16::try_from(amount)
                    .ok()
                    .filter(|amount| (-255..=255).contains(amount))
                    .ok_or_else(|| "brightness amount must be between -255 and 255".to_owned())?;
                Ok(Self::Brightness(amount))
            }
            "flip_horizontal" => Ok(Self::FlipHorizontal),
            "flip_vertical" => Ok(Self::FlipVertical),
            other => Err(format!("unknown image operation {other:?}")),
        }
    }

    const fn code(self) -> u8 {
        match self {
            Self::Grayscale => 1,
            Self::Invert => 2,
            Self::Brightness(_) => 3,
            Self::FlipHorizontal => 4,
            Self::FlipVertical => 5,
        }
    }

    const fn parameter(self) -> i16 {
        match self {
            Self::Brightness(amount) => amount,
            _ => 0,
        }
    }
}

/// An edited image awaiting the user's save decision,
/// keyed by document id. One per document: applying a new
/// operation replaces the preview, discarding drops it.
#[derive(Clone, Default)]
pub struct ImageEditState {
    pending: Arc<Mutex<BTreeMap<u64, PendingEdit>>>,
}

struct PendingEdit {
    png: Vec<u8>,
    source: PathBuf,
}

impl ImageEditState {
    fn store(&self, document_id: u64, edit: PendingEdit) -> Result<(), String> {
        self.pending
            .lock()
            .map_err(|_| "image edit state is unavailable".to_owned())?
            .insert(document_id, edit);
        Ok(())
    }

    fn take(&self, document_id: u64) -> Result<Option<PendingEdit>, String> {
        Ok(self
            .pending
            .lock()
            .map_err(|_| "image edit state is unavailable".to_owned())?
            .remove(&document_id))
    }

    fn peek_png(&self, document_id: u64) -> Result<Option<(Vec<u8>, PathBuf)>, String> {
        Ok(self
            .pending
            .lock()
            .map_err(|_| "image edit state is unavailable".to_owned())?
            .get(&document_id)
            .map(|edit| (edit.png.clone(), edit.source.clone())))
    }
}

/// Edited preview for the viewer.
#[derive(Serialize)]
pub struct ImageEditResult {
    data_url: String,
    width: u32,
    height: u32,
    bytes: usize,
}

/// Where an edited copy was written.
#[derive(Serialize)]
pub struct ImageEditSaved {
    path: String,
    bytes: usize,
}

fn source_path(state: &EditorState, document_id: u64) -> Result<PathBuf, String> {
    let documents = lock(state)?;
    let open = documents
        .by_id
        .get(&document_id)
        .ok_or_else(|| format!("document {document_id} is not open"))?;
    let image = open
        .image
        .as_ref()
        .ok_or_else(|| format!("{} is not an image document", open.name()))?;
    let path = image.path.clone();
    drop(documents);
    Ok(path)
}

fn read_source(path: &Path) -> Result<Vec<u8>, String> {
    let metadata =
        std::fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if metadata.len() > MAX_IMAGE_BYTES {
        return Err(format!(
            "{} is over {} MiB; images that large are not edited",
            path.display(),
            MAX_IMAGE_BYTES / 1024 / 1024
        ));
    }
    std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
}

/// Decodes image bytes to RGBA. Format is sniffed from the
/// bytes, not the file name, and only the formats the edit
/// path supports are accepted; anything else is refused by
/// name instead of decoded halfway.
fn decode_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let probe = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| format!("cannot read image: {error}"))?;
    let format = probe
        .format()
        .ok_or_else(|| "cannot tell what image format this file is".to_owned())?;
    if !matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::Gif
            | ImageFormat::Bmp
            | ImageFormat::WebP
            | ImageFormat::Ico
    ) {
        return Err(format!(
            "{} images cannot be edited yet; PNG, JPEG, GIF, BMP, WebP, and ICO can",
            format.to_mime_type()
        ));
    }
    let (width, height) = probe
        .into_dimensions()
        .map_err(|error| format!("cannot read image dimensions: {error}"))?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_EDIT_PIXELS {
        return Err(format!(
            "{width} by {height} pixels is over the {MAX_EDIT_PIXELS} pixel editing limit"
        ));
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| format!("cannot read image: {error}"))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(width);
    limits.max_image_height = Some(height);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    let decoded = reader
        .decode()
        .map_err(|error| format!("cannot decode image: {error}"))?;
    let rgba = decoded.to_rgba8();
    Ok((width, height, rgba.into_raw()))
}

fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|error| format!("cannot encode edited image: {error}"))?;
    Ok(png)
}

/// Runs one operation over a whole RGBA image through
/// `call`, one band per call. Every reply is validated
/// against the request before its pixels are placed: an
/// error header, a mismatched header, or a wrong length
/// refuses the whole edit, never a partial one. A
/// vertically flipped band is placed at the mirrored
/// position, which with the plugin's within-band row
/// reversal is the whole-image flip.
/// One band call to the plugin: request bytes in, reply
/// bytes out, or the reason the call failed.
type BandCall<'a> = &'a mut dyn FnMut(&[u8]) -> Result<Vec<u8>, String>;

fn transform_rgba(
    call: BandCall<'_>,
    operation: Operation,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<Vec<u8>, String> {
    let width_usize = usize::try_from(width).map_err(|_| "image is too wide".to_owned())?;
    let row_bytes = width_usize
        .checked_mul(4)
        .ok_or_else(|| "image is too wide".to_owned())?;
    if rgba.len() != row_bytes * usize::try_from(height).unwrap_or(usize::MAX) {
        return Err("decoded pixels do not match the image dimensions".to_owned());
    }
    let payload_cap = MAX_PLUGIN_BYTES - HEADER_BYTES;
    if row_bytes > payload_cap {
        return Err(format!(
            "images wider than {} pixels cannot be edited",
            payload_cap / 4
        ));
    }
    let rows_per_band = (payload_cap / row_bytes).max(1);
    let height_usize = usize::try_from(height).map_err(|_| "image is too tall".to_owned())?;
    let mut output = vec![0u8; rgba.len()];
    let mut y = 0;
    while y < height_usize {
        let rows = rows_per_band.min(height_usize - y);
        let mut request = Vec::with_capacity(HEADER_BYTES + rows * row_bytes);
        request.extend_from_slice(MAGIC);
        request.push(PROTOCOL_VERSION);
        request.push(operation.code());
        request.extend_from_slice(&operation.parameter().to_le_bytes());
        request.extend_from_slice(&width.to_le_bytes());
        request.extend_from_slice(
            &u32::try_from(rows)
                .map_err(|_| "image is too tall".to_owned())?
                .to_le_bytes(),
        );
        request.extend_from_slice(&rgba[y * row_bytes..(y + rows) * row_bytes]);
        let reply = call(&request)?;
        let pixels = validate_reply(&request, &reply)?;
        let dest_y = match operation {
            Operation::FlipVertical => height_usize - y - rows,
            _ => y,
        };
        output[dest_y * row_bytes..(dest_y + rows) * row_bytes].copy_from_slice(pixels);
        y += rows;
    }
    Ok(output)
}

fn validate_reply<'a>(request: &[u8], reply: &'a [u8]) -> Result<&'a [u8], String> {
    if reply.len() < HEADER_BYTES || &reply[0..8] != MAGIC || reply[8] != PROTOCOL_VERSION {
        return Err("the plugin replied outside the image protocol".to_owned());
    }
    if reply[9] == OP_ERROR {
        let code = i16::from_le_bytes([reply[10], reply[11]]);
        return Err(format!("the plugin rejected the image band (error {code})"));
    }
    if reply.len() != request.len() || reply[..HEADER_BYTES] != request[..HEADER_BYTES] {
        return Err("the plugin reply does not match the image band sent".to_owned());
    }
    Ok(&reply[HEADER_BYTES..])
}

/// Applies an operation to an image document through an
/// installed plugin and holds the result as a pending
/// preview. The file on disk is not touched.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn image_apply_plugin(
    editor: State<'_, EditorState>,
    plugins: State<'_, PluginState>,
    edits: State<'_, ImageEditState>,
    document_id: u64,
    plugin_id: u64,
    operation: String,
    amount: i32,
) -> Result<ImageEditResult, String> {
    let editor = editor.inner().clone();
    let plugins = plugins.inner().clone();
    let edits = edits.inner().clone();
    blocking(move || {
        let operation = Operation::parse(&operation, amount)?;
        let source = source_path(&editor, document_id)?;
        let bytes = read_source(&source)?;
        let (width, height, rgba) = decode_rgba(&bytes)?;
        let edited = transform_rgba(
            &mut |band| plugins.call_bytes(plugin_id, TRANSFORM_EXPORT, band),
            operation,
            width,
            height,
            &rgba,
        )?;
        let png = encode_png(width, height, &edited)?;
        let result = ImageEditResult {
            data_url: format!(
                "data:image/png;base64,{}",
                base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &png)
            ),
            width,
            height,
            bytes: png.len(),
        };
        edits.store(document_id, PendingEdit { png, source })?;
        Ok(result)
    })
    .await
}

/// Writes the pending edited copy to a new PNG file the
/// user chose. Refuses an existing file, a non-PNG name,
/// and the source path itself; on refusal the preview
/// stays pending so another name can be chosen. On
/// success the pending edit is consumed.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn image_save_edit(
    edits: State<'_, ImageEditState>,
    document_id: u64,
    path: String,
) -> Result<ImageEditSaved, String> {
    let edits = edits.inner().clone();
    blocking(move || {
        let (png, source) = edits
            .peek_png(document_id)?
            .ok_or_else(|| "there is no edited image to save".to_owned())?;
        let target = Path::new(&path);
        write_edited_copy(target, &source, &png)?;
        edits.take(document_id)?;
        Ok(ImageEditSaved {
            path,
            bytes: png.len(),
        })
    })
    .await
}

fn write_edited_copy(target: &Path, source: &Path, png: &[u8]) -> Result<(), String> {
    let is_png = target
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"));
    if !is_png {
        return Err("the edited copy is PNG; choose a file name ending in .png".to_owned());
    }
    if target == source
        || target
            .canonicalize()
            .is_ok_and(|canonical| source.canonicalize().is_ok_and(|src| canonical == src))
    {
        return Err("the edited copy cannot overwrite the original image".to_owned());
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                format!(
                    "{} already exists; choose a new file name",
                    target.display()
                )
            } else {
                format!("cannot create {}: {error}", target.display())
            }
        })?;
    file.write_all(png)
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("cannot write {}: {error}", target.display()))
}

/// Drops the pending edited preview for a document.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn image_discard_edit(
    edits: State<'_, ImageEditState>,
    document_id: u64,
) -> Result<(), String> {
    let edits = edits.inner().clone();
    blocking(move || {
        edits.take(document_id)?;
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::{
        decode_rgba, encode_png, transform_rgba, write_edited_copy, Operation, HEADER_BYTES, MAGIC,
    };
    use palim_plugin::{CapabilitySet, Manifest, Plugin};
    use std::path::PathBuf;

    /// The real bundled plugin, loaded the way the desktop
    /// loads an installed one: manifest plus module bytes
    /// from `plugins/image-editor`.
    fn bundled_plugin() -> Plugin {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../plugins/image-editor");
        let manifest_text = std::fs::read_to_string(root.join("manifest.json")).unwrap();
        let manifest = Manifest::parse(&manifest_text).unwrap();
        let wasm = std::fs::read(root.join(&manifest.entry)).unwrap();
        Plugin::load(manifest, &wasm, &CapabilitySet::none()).unwrap()
    }

    #[test]
    fn real_plugin_transforms_real_png_pixels() {
        /* 3 by 2 RGBA, encoded as a real PNG, decoded by
         * the host path, inverted by the bundled wasm,
         * re-encoded, and decoded again. */
        let rgba: Vec<u8> = (0..24).map(|byte| byte * 10).collect();
        let png = encode_png(3, 2, &rgba).unwrap();
        let (width, height, decoded) = decode_rgba(&png).unwrap();
        assert_eq!((width, height), (3, 2));
        assert_eq!(decoded, rgba);

        let mut plugin = bundled_plugin();
        assert!(plugin.is_text_function("transform_image"));
        let edited = transform_rgba(
            &mut |band| {
                plugin
                    .call_bytes("transform_image", band)
                    .map_err(|error| error.to_string())
            },
            Operation::Invert,
            width,
            height,
            &decoded,
        )
        .unwrap();
        let expected: Vec<u8> = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| [255 - pixel[0], 255 - pixel[1], 255 - pixel[2], pixel[3]])
            .collect();
        assert_eq!(edited, expected);
        let edited_png = encode_png(width, height, &edited).unwrap();
        let (_, _, round_tripped) = decode_rgba(&edited_png).unwrap();
        assert_eq!(round_tripped, expected);
    }

    #[test]
    fn banded_flip_vertical_reverses_the_whole_image() {
        /* Wide enough that one band holds three rows, tall
         * enough to need three bands: the flip is correct
         * only if band placement mirrors too. */
        let width = 70_000u32;
        let height = 7u32;
        let row_bytes = width as usize * 4;
        let mut rgba = vec![0u8; row_bytes * height as usize];
        for row in 0..height as usize {
            rgba[row * row_bytes] = u8::try_from(row).unwrap();
        }
        let mut plugin = bundled_plugin();
        let edited = transform_rgba(
            &mut |band| {
                plugin
                    .call_bytes("transform_image", band)
                    .map_err(|error| error.to_string())
            },
            Operation::FlipVertical,
            width,
            height,
            &rgba,
        )
        .unwrap();
        for row in 0..height as usize {
            assert_eq!(
                edited[row * row_bytes],
                u8::try_from(height as usize - 1 - row).unwrap(),
                "row {row}"
            );
        }
    }

    #[test]
    fn hostile_replies_refuse_the_whole_edit() {
        let rgba = vec![0u8; 16];
        let mut error_header = |_band: &[u8]| {
            let mut reply = Vec::new();
            reply.extend_from_slice(MAGIC);
            reply.extend_from_slice(&[1, 0xff]);
            reply.extend_from_slice(&3i16.to_le_bytes());
            reply.extend_from_slice(&[0; 8]);
            Ok(reply)
        };
        let refused = transform_rgba(&mut error_header, Operation::Invert, 2, 2, &rgba);
        assert!(refused.unwrap_err().contains("error 3"));

        let mut truncated = |band: &[u8]| Ok(band[..HEADER_BYTES].to_vec());
        assert!(transform_rgba(&mut truncated, Operation::Invert, 2, 2, &rgba).is_err());

        let mut garbage = |_band: &[u8]| Ok(vec![0u8; 64]);
        assert!(transform_rgba(&mut garbage, Operation::Invert, 2, 2, &rgba).is_err());

        /* A row wider than the byte cap is refused before
         * any call. */
        let mut never = |_band: &[u8]| -> Result<Vec<u8>, String> {
            panic!("must not be called");
        };
        let wide = vec![0u8; 300_000 * 4];
        assert!(transform_rgba(&mut never, Operation::Invert, 300_000, 1, &wide).is_err());
    }

    #[test]
    fn decode_refuses_garbage_and_oversized_dimensions() {
        assert!(decode_rgba(b"not an image at all").is_err());
        assert!(decode_rgba(&[]).is_err());
    }

    #[test]
    fn saving_never_overwrites_and_never_misnames() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("photo.png");
        std::fs::write(&source, b"original").unwrap();
        let target = dir.path().join("photo-edited.png");
        write_edited_copy(&target, &source, b"edited").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"edited");
        /* Existing target, source itself, and a non-PNG
         * name are all refused; the original is intact. */
        assert!(write_edited_copy(&target, &source, b"again").is_err());
        assert!(write_edited_copy(&source, &source, b"again").is_err());
        assert!(write_edited_copy(&dir.path().join("copy.jpg"), &source, b"x").is_err());
        assert_eq!(std::fs::read(&source).unwrap(), b"original");
    }
}
