use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{DynamicImage, GenericImageView, imageops::FilterType};
use ratatui::layout::Size;
use ratatui_image::protocol::{iterm2::Iterm2, sixel::Sixel};
use std::{fmt::Write, io::Cursor};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(in crate::tui) enum Protocol {
    Kitty,
    Sixel,
    Iterm,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(in crate::tui) enum FitMode {
    /// Default inline document budget (`height * 2 / 5`).
    Inline,
    /// Taller inline diagram budget for the Plan Visual Summary (`height * 3 / 4`).
    VisualSummary,
    /// Full bounding rect budget for boxed side-by-side previews.
    Fill,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(in crate::tui) struct Format {
    pub cell: (u16, u16),
    pub native: Option<Protocol>,
    pub mode: ModelImages,
    pub width: u16,
    pub height: u16,
    pub ascii: bool,
    pub fit_mode: FitMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Fit {
    pub size: Size,
    pixels: (u32, u32),
}

impl Format {
    pub(super) fn fit(self, (w, h): (u32, u32)) -> Option<Fit> {
        let (cw, ch) = (u32::from(self.cell.0), u32::from(self.cell.1));
        let max_w = u32::from(self.width) * cw;
        let max_h = match self.fit_mode {
            FitMode::Fill => u32::from(self.height) * ch,
            FitMode::VisualSummary => {
                if self.height == 0 {
                    0
                } else {
                    (u32::from(self.height) * 3 / 4).max(1) * ch
                }
            }
            FitMode::Inline => (u32::from(self.height) * 2 / 5) * ch,
        };
        if self.mode == ModelImages::Labels || w == 0 || h == 0 || max_w == 0 || max_h == 0 {
            return None;
        }
        let ratio = (max_w as f64 / w as f64)
            .min(max_h as f64 / h as f64)
            .min(1.);
        let w = ((w as f64 * ratio).round() as u32).max(1);
        let h = ((h as f64 * ratio).round() as u32).max(1);
        Some(Fit {
            size: Size::new(w.div_ceil(cw) as u16, h.div_ceil(ch) as u16),
            pixels: (w, h),
        })
    }
}

#[derive(Debug)]
pub(super) struct Prepared {
    pub dimensions: (u32, u32),
    pub digest: String,
    pub current_file: bool,
    pub blocks: Vec<([u8; 3], [u8; 3])>,
    pub native: Option<Native>,
}

#[derive(Debug)]
pub(super) struct Native {
    pub data: String,
    pub kitty: bool,
}

impl Prepared {
    pub(super) fn bytes(&self) -> usize {
        self.blocks.capacity() * 6
            + self.native.as_ref().map_or(0, |n| n.data.capacity())
            + self.digest.capacity()
            + std::mem::size_of::<Self>()
    }
    pub(super) fn new(source: &OriginalRef, format: Format) -> Result<Self> {
        let (frame, digest, provenance) = source.decode()?;
        // A very short pane can show only the current-file label. Still
        // establish the digest required to safely activate it.
        if format.height < 3 && source.current_file() {
            return Ok(Self {
                dimensions: frame.dimensions(),
                digest,
                current_file: true,
                blocks: vec![],
                native: None,
            });
        }
        let mut prepared = Self::from_frame(frame, digest, format)?;
        prepared.current_file = provenance != image_history::Provenance::Saved;
        Ok(prepared)
    }
    pub(super) fn from_frame(frame: DynamicImage, digest: String, format: Format) -> Result<Self> {
        let dimensions = frame.dimensions();
        let Fit {
            size,
            pixels: (w, h),
        } = format.fit(dimensions).context("No space for preview")?;
        let rows = u32::from(size.height);
        let cols = u32::from(size.width);
        let samples = frame
            .resize_exact(
                cols,
                rows * if format.ascii { 1 } else { 2 },
                FilterType::Triangle,
            )
            .into_rgba8();
        let mut blocks = Vec::with_capacity((rows * cols) as usize);
        let rgb = |x, y| {
            let [r, g, b, a] = samples.get_pixel(x, y).0;
            [r, g, b].map(|v| (u16::from(v) * u16::from(a) / 255) as u8)
        };
        for y in 0..rows {
            for x in 0..cols {
                blocks.push(if format.ascii {
                    (rgb(x, y), rgb(x, y))
                } else {
                    (rgb(x, 2 * y), rgb(x, 2 * y + 1))
                });
            }
        }
        let native = format
            .native
            .filter(|_| format.mode == ModelImages::Auto)
            .and_then(|protocol| {
                std::panic::catch_unwind(|| {
                    let frame = if dimensions == (w, h) {
                        frame
                    } else {
                        frame.resize_exact(w, h, FilterType::Triangle)
                    };
                    encode(protocol, frame, size).ok()
                })
                .ok()
                .flatten()
            });
        let mut preview = Self {
            dimensions,
            digest,
            current_file: false,
            blocks,
            native,
        };
        if preview.bytes() > LIMIT {
            preview.native = None;
        }
        anyhow::ensure!(preview.bytes() <= LIMIT, "Preview exceeds 64 MiB");
        Ok(preview)
    }
}

fn encode(protocol: Protocol, frame: DynamicImage, size: Size) -> Result<Native> {
    // Crossterm assumes the symbol consumes one column, even when the image
    // protocol moves the cursor to another row or leaves it at the origin.
    let mut data = String::from("\x1b7");
    match protocol {
        Protocol::Sixel => data.push_str(&Sixel::new(frame, size, false)?.data),
        Protocol::Iterm => data.push_str(&Iterm2::new(frame, size, false)?.data),
        Protocol::Kitty => {
            // Erase underlying text before placing a transparent image. Bind
            // the ID at paint time since two panes can share this payload.
            for row in 0..size.height {
                if row > 0 {
                    data.push_str("\x1b[B");
                }
                write!(data, "\x1b[{}X", size.width)?;
            }
            data.push_str("\x1b8\x1b_Ga=T,f=100,i={id},q=2,C=1,");
            let mut png = Cursor::new(Vec::new());
            frame.write_to(&mut png, image::ImageFormat::Png)?;
            let encoded = STANDARD.encode(png.into_inner());
            let mut parts = encoded.as_bytes().chunks(4096).peekable();
            while let Some(part) = parts.next() {
                let more = parts.peek().is_some();
                data.push_str(if more { "m=1;" } else { "m=0;" });
                data.push_str(std::str::from_utf8(part)?);
                data.push_str("\x1b\\");
                if more {
                    data.push_str("\x1b_G");
                }
            }
        }
    }
    data.push_str("\x1b8\x1b[C");
    Ok(Native {
        data,
        kitty: protocol == Protocol::Kitty,
    })
}
