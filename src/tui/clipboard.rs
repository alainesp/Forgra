use super::*;

#[cfg(test)]
use std::cell::RefCell;
#[cfg(any(test, windows))]
use std::io::Cursor;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ClipboardImage {
    pub(in crate::tui) width: usize,
    pub(in crate::tui) height: usize,
    pub(in crate::tui) bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum ClipboardContent {
    Image(ClipboardImage),
    Text(String),
    UnsupportedImage(String),
}

#[cfg(all(windows, not(test)))]
const UNSUPPORTED_CLIPBOARD_IMAGE_MESSAGE: &str = "unsupported clipboard image format";

#[cfg(test)]
thread_local! {
    static TEST_CLIPBOARD: RefCell<TestClipboardState> = const { RefCell::new(TestClipboardState {
        text: None,
        image: None,
        unsupported_image: None,
    }) };
}

#[cfg(test)]
struct TestClipboardState {
    text: Option<String>,
    image: Option<ClipboardImage>,
    unsupported_image: Option<String>,
}

#[cfg(not(test))]
pub(in crate::tui) fn set_clipboard_text(text: &str) -> Result<()> {
    let mut clipboard = arboard::Clipboard::new().context("opening system clipboard")?;
    clipboard
        .set_text(text.to_owned())
        .context("writing system clipboard")
}

#[cfg(not(test))]
pub(in crate::tui) fn read_clipboard_content() -> Result<Option<ClipboardContent>> {
    let mut clipboard = arboard::Clipboard::new().context("opening system clipboard")?;
    if let Some(image) =
        ignore_content_not_available(clipboard.get_image(), "reading system clipboard image")?
    {
        return Ok(Some(ClipboardContent::Image(ClipboardImage {
            width: image.width,
            height: image.height,
            bytes: image.bytes.into_owned(),
        })));
    }
    #[cfg(windows)]
    if let Some(content) = read_windows_bitmap_clipboard_content()? {
        return Ok(Some(content));
    }
    Ok(
        ignore_content_not_available(clipboard.get_text(), "reading system clipboard text")?
            .map(ClipboardContent::Text),
    )
}

#[cfg(not(test))]
fn ignore_content_not_available<T>(
    result: std::result::Result<T, arboard::Error>,
    context: &'static str,
) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(arboard::Error::ContentNotAvailable) => Ok(None),
        Err(error) => Err(error).context(context),
    }
}

#[cfg(test)]
pub(in crate::tui) fn set_clipboard_text(text: &str) -> Result<()> {
    TEST_CLIPBOARD.with(|clipboard| {
        clipboard.borrow_mut().text = Some(text.to_owned());
    });
    Ok(())
}

#[cfg(test)]
pub(in crate::tui) fn read_clipboard_content() -> Result<Option<ClipboardContent>> {
    Ok(TEST_CLIPBOARD.with(|clipboard| {
        let clipboard = clipboard.borrow();
        clipboard
            .image
            .clone()
            .map(ClipboardContent::Image)
            .or_else(|| {
                clipboard
                    .unsupported_image
                    .clone()
                    .map(ClipboardContent::UnsupportedImage)
            })
            .or_else(|| clipboard.text.clone().map(ClipboardContent::Text))
    }))
}

#[cfg(test)]
pub(in crate::tui) fn take_test_clipboard_text() -> Option<String> {
    TEST_CLIPBOARD.with(|clipboard| clipboard.borrow_mut().text.take())
}

#[cfg(test)]
pub(in crate::tui) fn set_test_clipboard_image(image: Option<ClipboardImage>) {
    TEST_CLIPBOARD.with(|clipboard| {
        let mut clipboard = clipboard.borrow_mut();
        if image.is_none() {
            clipboard.unsupported_image = None;
        }
        clipboard.image = image;
    });
}

#[cfg(test)]
pub(in crate::tui) fn set_test_clipboard_unsupported_image(message: Option<String>) {
    TEST_CLIPBOARD.with(|clipboard| {
        let mut clipboard = clipboard.borrow_mut();
        clipboard.image = None;
        clipboard.unsupported_image = message;
    });
}

#[cfg(all(windows, not(test)))]
fn read_windows_bitmap_clipboard_content() -> Result<Option<ClipboardContent>> {
    use clipboard_win::{Getter, formats};

    let _clipboard =
        clipboard_win::Clipboard::new_attempts(10).context("opening Windows clipboard")?;
    let mut unsupported_image = None;

    if clipboard_win::is_format_avail(formats::CF_DIB) {
        let mut dib = Vec::new();
        formats::RawData(formats::CF_DIB)
            .read_clipboard(&mut dib)
            .context("reading Windows CF_DIB clipboard image")?;
        match decode_dib_clipboard_image(&dib) {
            Ok(image) => return Ok(Some(ClipboardContent::Image(image))),
            Err(_) => {
                unsupported_image = Some(UNSUPPORTED_CLIPBOARD_IMAGE_MESSAGE.to_owned());
            }
        }
    }

    if clipboard_win::is_format_avail(formats::CF_BITMAP) {
        let mut bmp = Vec::new();
        formats::Bitmap
            .read_clipboard(&mut bmp)
            .context("reading Windows CF_BITMAP clipboard image")?;
        match decode_bmp_clipboard_image(&bmp) {
            Ok(image) => return Ok(Some(ClipboardContent::Image(image))),
            Err(_) => {
                unsupported_image = Some(UNSUPPORTED_CLIPBOARD_IMAGE_MESSAGE.to_owned());
            }
        }
    }

    Ok(unsupported_image.map(ClipboardContent::UnsupportedImage))
}

#[cfg(any(test, windows))]
fn decode_dib_clipboard_image(bytes: &[u8]) -> Result<ClipboardImage> {
    let decoder = image::codecs::bmp::BmpDecoder::new_without_file_header(Cursor::new(bytes))
        .context("decoding DIB clipboard image")?;
    dynamic_image_to_clipboard_image(
        image::DynamicImage::from_decoder(decoder).context("decoding DIB clipboard image")?,
    )
}

#[cfg(any(test, windows))]
fn decode_bmp_clipboard_image(bytes: &[u8]) -> Result<ClipboardImage> {
    dynamic_image_to_clipboard_image(
        image::load_from_memory_with_format(bytes, image::ImageFormat::Bmp)
            .context("decoding BMP clipboard image")?,
    )
}

#[cfg(any(test, windows))]
fn dynamic_image_to_clipboard_image(image: image::DynamicImage) -> Result<ClipboardImage> {
    let image = image.to_rgba8();
    let (width, height) = image.dimensions();
    Ok(ClipboardImage {
        width: usize::try_from(width).context("clipboard image width is too large")?,
        height: usize::try_from(height).context("clipboard image height is too large")?,
        bytes: image.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_raw_dib_to_clipboard_image() {
        assert_eq!(
            decode_dib_clipboard_image(&tiny_dib_bytes()).unwrap(),
            tiny_clipboard_image()
        );
    }

    #[test]
    fn decodes_full_bmp_to_clipboard_image() {
        assert_eq!(
            decode_bmp_clipboard_image(&tiny_bmp_bytes()).unwrap(),
            tiny_clipboard_image()
        );
    }

    fn tiny_clipboard_image() -> ClipboardImage {
        ClipboardImage {
            width: 2,
            height: 1,
            bytes: vec![255, 0, 0, 255, 0, 255, 0, 255],
        }
    }

    fn tiny_dib_bytes() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&40u32.to_le_bytes());
        bytes.extend_from_slice(&2i32.to_le_bytes());
        bytes.extend_from_slice(&1i32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&32u16.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&8u32.to_le_bytes());
        bytes.extend_from_slice(&0i32.to_le_bytes());
        bytes.extend_from_slice(&0i32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&[0, 0, 255, 255, 0, 255, 0, 255]);
        bytes
    }

    fn tiny_bmp_bytes() -> Vec<u8> {
        let dib = tiny_dib_bytes();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"BM");
        bytes.extend_from_slice(&(14u32 + dib.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&54u32.to_le_bytes());
        bytes.extend_from_slice(&dib);
        bytes
    }
}
