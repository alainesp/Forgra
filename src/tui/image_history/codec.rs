use std::io::Cursor;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageDecoder, ImageFormat, ImageReader, Limits};

use crate::hashing::sha256_hex;

use super::{MAX_BYTES, Original};

pub(super) fn check_encoded_size(data: &str) -> Result<()> {
    ensure!(
        data.len() <= (MAX_BYTES as usize).div_ceil(3) * 4,
        "Image exceeds 20 MiB"
    );
    Ok(())
}

pub(super) fn inline(data: &str) -> Result<Vec<u8>> {
    check_encoded_size(data)?;
    let bytes = STANDARD.decode(data).context("Corrupt base64 image")?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "Image exceeds 20 MiB");
    Ok(bytes)
}

pub(super) fn data_url(url: &str) -> Result<Vec<u8>> {
    let (header, data) = url.split_once(',').context("Corrupt image URL")?;
    ensure!(
        header.to_ascii_lowercase().starts_with("data:image/")
            && header.to_ascii_lowercase().ends_with(";base64"),
        "Unsupported image URL"
    );
    inline(data)
}

// image-webp allocates a VP8 frame from its own header before comparing
// it to VP8X / ANMF dimensions. Walk only the chunks leading to frame one.
fn check_webp_frame(bytes: &[u8], canvas: (u32, u32), animated: bool) -> Result<()> {
    let mut chunks = bytes.get(12..).context("Missing WebP header")?;
    let mut dimensions = canvas;
    let mut inside_frame = false;
    loop {
        let (header, rest) = chunks.split_at_checked(8).context("Missing WebP frame")?;
        let size = u32::from_le_bytes(header[4..].try_into()?) as usize;
        let data = rest.get(..size).context("Truncated WebP chunk")?;
        chunks = rest.get(size + (size & 1)..).unwrap_or_default();
        match &header[..4] {
            b"ANMF" if animated && !inside_frame => {
                let (frame, inner) = data.split_at_checked(16).context("Invalid WebP frame")?;
                let side = |i| 1 + u32::from_le_bytes([frame[i], frame[i + 1], frame[i + 2], 0]);
                dimensions = (side(6), side(9));
                ensure!(
                    dimensions.0 <= canvas.0 && dimensions.1 <= canvas.1,
                    "Invalid WebP frame size"
                );
                chunks = inner;
                inside_frame = true;
            }
            b"VP8 " if animated == inside_frame => {
                let frame = data.get(..10).context("Missing VP8 header")?;
                let side = |i| u32::from(u16::from_le_bytes([frame[i], frame[i + 1]]) & 0x3fff);
                ensure!(
                    (side(6), side(8)) == dimensions,
                    "Mismatched WebP frame size"
                );
                return Ok(());
            }
            b"VP8L" if animated == inside_frame => return Ok(()),
            b"ALPH" if inside_frame => {
                ensure!(chunks.starts_with(b"VP8 "), "Missing opaque WebP frame");
            }
            _ if inside_frame => bail!("Invalid WebP frame chunk"),
            _ => {}
        }
    }
}

pub(super) fn inspect(bytes: &[u8]) -> Result<Original> {
    decode(bytes).map(|(meta, _)| meta)
}

pub(in crate::tui::image_history) fn decode(
    bytes: &[u8],
) -> Result<(Original, Option<image::DynamicImage>)> {
    ensure!(bytes.len() as u64 <= MAX_BYTES, "Image exceeds 20 MiB");
    let format = image::guess_format(bytes).context("Unsupported image format")?;
    let extension = match format {
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Png => "png",
        ImageFormat::WebP => "webp",
        ImageFormat::Gif => "gif",
        ImageFormat::Bmp => "bmp",
        _ => bail!("Unsupported image format"),
    };
    let mut limits = Limits::default();
    limits.max_alloc = Some(DECODE);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().context("Corrupt image header")?;
    let (width, height) = decoder.dimensions();
    ensure!(width > 0 && height > 0, "Corrupt image dimensions");
    // WebP ignores the remaining allocation limit. Allow for its RGBA
    // scratch frame and, for animated VP8X, the compositing canvas too.
    let mut bytes_per_pixel = u64::from(decoder.color_type().bytes_per_pixel().max(4));
    if format == ImageFormat::WebP {
        bytes_per_pixel += 4;
        if bytes.get(12..16) == Some(b"VP8X") {
            let animated = bytes.get(20).is_some_and(|b| b & 2 != 0);
            check_webp_frame(bytes, (width, height), animated)?;
            if animated {
                bytes_per_pixel += 4;
            }
        }
    }
    // The JPEG decoder's allocation limit doesn't cover progressive DCT
    // coefficients. Budget for four padded component planes of i16 values
    // alongside the output, even when the scan type isn't known yet.
    let (stride, rows) = if format == ImageFormat::Jpeg {
        bytes_per_pixel += 8;
        (
            u64::from(width).next_multiple_of(16),
            u64::from(height).next_multiple_of(16),
        )
    } else {
        (width.into(), height.into())
    };
    let preview = width <= SIDE
        && height <= SIDE
        && stride
            .checked_mul(rows)
            .and_then(|pixels| pixels.checked_mul(bytes_per_pixel))
            .is_some_and(|size| size <= DECODE);
    let preview = if preview {
        limits.max_image_width = Some(SIDE);
        limits.max_image_height = Some(SIDE);
        // Reserve the output buffer before handing the remaining budget to
        // the decoder. A partial GIF frame can need a second scratch buffer.
        let decoded = limits
            .reserve(decoder.total_bytes())
            .and_then(|()| decoder.set_limits(limits))
            // The still-image decoder reads only the first frame.
            .and_then(|()| image::DynamicImage::from_decoder(decoder));
        match decoded {
            Ok(frame) => Some(frame),
            Err(image::ImageError::Limits(_)) => None,
            Err(_) => bail!("Corrupt image data"),
        }
    } else {
        None
    };
    Ok((
        Original {
            digest: sha256_hex(bytes),
            extension: extension.into(),
            width,
            height,
            size: bytes.len() as u64,
            preview: preview.is_some(),
        },
        preview,
    ))
}
const DECODE: u64 = 64 * 1024 * 1024;
const SIDE: u32 = 16384;
