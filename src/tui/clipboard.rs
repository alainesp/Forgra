use super::*;

#[cfg(any(unix, test))]
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
#[cfg(test)]
use std::cell::RefCell;
#[cfg(any(test, windows))]
use std::io::Cursor;
#[cfg(all(unix, not(test)))]
use std::io::IsTerminal;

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

const UNSUPPORTED_CLIPBOARD_IMAGE_MESSAGE: &str = "unsupported clipboard image format";

#[cfg(any(unix, test))]
const OSC52_MAX_ENCODED_BYTES: usize = 100_000;

#[cfg(all(target_os = "linux", not(test)))]
static LINUX_CLIPBOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

#[cfg(test)]
thread_local! {
    static TEST_CLIPBOARD: RefCell<TestClipboardState> = const { RefCell::new(TestClipboardState {
        text: None,
        image: None,
        unsupported_image: None,
        error: None,
    }) };
}

#[cfg(test)]
struct TestClipboardState {
    text: Option<String>,
    image: Option<ClipboardImage>,
    unsupported_image: Option<String>,
    error: Option<String>,
}

#[cfg(all(target_os = "linux", not(test)))]
fn with_system_clipboard<T>(
    mut op: impl FnMut(&mut arboard::Clipboard) -> std::result::Result<T, arboard::Error>,
) -> std::result::Result<T, arboard::Error> {
    let mut slot = LINUX_CLIPBOARD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(clipboard) = slot.as_mut() {
        match op(clipboard) {
            Ok(value) => return Ok(value),
            Err(
                error @ (arboard::Error::ContentNotAvailable | arboard::Error::ConversionFailure),
            ) => return Err(error),
            Err(_) => {
                *slot = None;
            }
        }
    }
    let mut clipboard = arboard::Clipboard::new()?;
    let result = op(&mut clipboard);
    if result.is_ok()
        || matches!(
            result,
            Err(arboard::Error::ContentNotAvailable | arboard::Error::ConversionFailure)
        )
    {
        *slot = Some(clipboard);
    }
    result
}

#[cfg(all(not(target_os = "linux"), not(test)))]
fn with_system_clipboard<T>(
    mut op: impl FnMut(&mut arboard::Clipboard) -> std::result::Result<T, arboard::Error>,
) -> std::result::Result<T, arboard::Error> {
    let mut clipboard = arboard::Clipboard::new()?;
    op(&mut clipboard)
}

pub(in crate::tui) fn copy_png(bytes: &[u8]) -> Result<()> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)?.into_rgba8();
    let width = image.width() as usize;
    let height = image.height() as usize;
    #[cfg(not(test))]
    with_system_clipboard(|clipboard| {
        clipboard.set_image(arboard::ImageData {
            width,
            height,
            bytes: std::borrow::Cow::Borrowed(image.as_raw()),
        })
    })?;
    #[cfg(test)]
    set_test_clipboard_image(Some(ClipboardImage {
        width,
        height,
        bytes: image.into_raw(),
    }));
    Ok(())
}

#[cfg(not(test))]
pub(in crate::tui) fn set_clipboard_text(text: &str) -> Result<()> {
    let result = with_system_clipboard(|clipboard| clipboard.set_text(text.to_owned()));
    match result {
        Ok(()) => Ok(()),
        Err(error) => {
            #[cfg(unix)]
            {
                if io::stdout().is_terminal() {
                    let sequence = osc52_copy_sequence(text).with_context(|| {
                        format!("system clipboard unavailable ({error}) and OSC 52 fallback failed")
                    })?;
                    let mut stdout = io::stdout().lock();
                    stdout
                        .write_all(sequence.as_bytes())
                        .and_then(|_| stdout.flush())
                        .with_context(|| {
                            format!(
                                "system clipboard unavailable ({error}) and writing OSC 52 fallback failed"
                            )
                        })?;
                    return Ok(());
                }
            }
            Err(error).context("writing system clipboard")
        }
    }
}

#[cfg(not(test))]
pub(in crate::tui) fn read_clipboard_content() -> Result<Option<ClipboardContent>> {
    if let Some(content) = read_clipboard_image_content()? {
        return Ok(Some(content));
    }
    Ok(ignore_content_not_available(
        with_system_clipboard(|clipboard| clipboard.get_text()),
        "reading system clipboard text",
    )?
    .map(ClipboardContent::Text))
}

#[cfg(not(test))]
pub(in crate::tui) fn read_clipboard_image_content() -> Result<Option<ClipboardContent>> {
    if let Some(content) = classify_arboard_image_result(
        with_system_clipboard(|clipboard| clipboard.get_image()),
        cfg!(windows),
    )? {
        return Ok(Some(content));
    }
    #[cfg(windows)]
    if let Some(content) = read_windows_bitmap_clipboard_content()? {
        return Ok(Some(content));
    }
    Ok(None)
}

fn classify_arboard_image_result(
    result: std::result::Result<arboard::ImageData<'_>, arboard::Error>,
    allow_windows_bitmap_fallback: bool,
) -> Result<Option<ClipboardContent>> {
    match result {
        Ok(image) => Ok(Some(ClipboardContent::Image(ClipboardImage {
            width: image.width,
            height: image.height,
            bytes: image.bytes.into_owned(),
        }))),
        Err(arboard::Error::ContentNotAvailable) => Ok(None),
        Err(arboard::Error::ConversionFailure) if allow_windows_bitmap_fallback => Ok(None),
        Err(arboard::Error::ConversionFailure) => Ok(Some(ClipboardContent::UnsupportedImage(
            UNSUPPORTED_CLIPBOARD_IMAGE_MESSAGE.to_owned(),
        ))),
        Err(error) => Err(error).context("reading system clipboard image"),
    }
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

#[cfg(any(unix, test))]
fn osc52_copy_sequence(text: &str) -> Result<String> {
    let encoded_len = text.len().div_ceil(3).saturating_mul(4);
    if encoded_len > OSC52_MAX_ENCODED_BYTES {
        bail!(
            "clipboard text ({} bytes, {} base64 bytes) exceeds OSC 52 fallback limit ({OSC52_MAX_ENCODED_BYTES} base64 bytes)",
            text.len(),
            encoded_len
        );
    }
    let encoded = BASE64_STANDARD.encode(text.as_bytes());
    Ok(format!("\x1b]52;c;{encoded}\x07"))
}

#[cfg(test)]
pub(in crate::tui) fn set_clipboard_text(text: &str) -> Result<()> {
    TEST_CLIPBOARD.with(|clipboard| {
        let mut clipboard = clipboard.borrow_mut();
        if let Some(error) = clipboard.error.as_deref() {
            bail!("{error}");
        }
        clipboard.text = Some(text.to_owned());
        Ok(())
    })
}

#[cfg(test)]
pub(in crate::tui) fn read_clipboard_content() -> Result<Option<ClipboardContent>> {
    if let Some(content) = read_clipboard_image_content()? {
        return Ok(Some(content));
    }
    Ok(
        TEST_CLIPBOARD
            .with(|clipboard| clipboard.borrow().text.clone().map(ClipboardContent::Text)),
    )
}

#[cfg(test)]
pub(in crate::tui) fn read_clipboard_image_content() -> Result<Option<ClipboardContent>> {
    TEST_CLIPBOARD.with(|clipboard| {
        let clipboard = clipboard.borrow();
        if let Some(error) = clipboard.error.as_deref() {
            bail!("{error}");
        }
        Ok(clipboard
            .image
            .clone()
            .map(ClipboardContent::Image)
            .or_else(|| {
                clipboard
                    .unsupported_image
                    .clone()
                    .map(ClipboardContent::UnsupportedImage)
            }))
    })
}

#[cfg(all(test, feature = "tui-harness-tests"))]
pub(in crate::tui) fn set_test_clipboard_error(error: Option<String>) {
    TEST_CLIPBOARD.with(|clipboard| {
        clipboard.borrow_mut().error = error;
    });
}

#[cfg(all(test, feature = "tui-harness-tests"))]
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

#[cfg(all(test, feature = "tui-harness-tests"))]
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

    #[test]
    fn osc52_copy_sequence_encodes_standard_sequence() {
        assert_eq!(
            osc52_copy_sequence("hello").unwrap(),
            "\x1b]52;c;aGVsbG8=\x07"
        );
    }

    #[test]
    fn osc52_copy_sequence_enforces_encoded_payload_limit() {
        let max_raw = (OSC52_MAX_ENCODED_BYTES / 4) * 3;
        let max_payload = "x".repeat(max_raw);
        assert!(osc52_copy_sequence(&max_payload).is_ok());

        let oversized = "x".repeat(max_raw + 1);
        let error = osc52_copy_sequence(&oversized).unwrap_err();
        assert!(error.to_string().contains("OSC 52 fallback limit"));
    }

    #[test]
    fn arboard_image_conversion_failure_maps_to_unsupported_image_on_non_windows() {
        assert_eq!(
            classify_arboard_image_result(Err(arboard::Error::ConversionFailure), false).unwrap(),
            Some(ClipboardContent::UnsupportedImage(
                UNSUPPORTED_CLIPBOARD_IMAGE_MESSAGE.to_owned()
            ))
        );
        assert_eq!(
            classify_arboard_image_result(Err(arboard::Error::ConversionFailure), true).unwrap(),
            None
        );
        assert_eq!(
            classify_arboard_image_result(Err(arboard::Error::ContentNotAvailable), false).unwrap(),
            None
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
