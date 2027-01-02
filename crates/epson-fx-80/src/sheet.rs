//! One sheet of paper, and the ink on it.

use std::io::Cursor;

/// The print head moves in steps of 1/720 inch, which every dot density the
/// printer has divides into.
pub(crate) const ACROSS: u32 = 720;
/// The paper moves in steps of 1/216 inch.
pub(crate) const DOWN: u32 = 216;

/// Pixels to the inch. The pins are 1/72 inch apart, so five pixels.
const RESOLUTION: u32 = 360;
/// Paper 8½ inches wide, once the strips with the holes are torn off, holding
/// eight inches of print.
const WIDTH: u32 = RESOLUTION * 17 / 2;
const MARGIN: u32 = RESOLUTION / 4;

/// A dot is about 1/72 inch across: the *LX-80 Printer User's Manual* (Epson,
/// 1984), of a printer with the same nine pins.
const DOT_RADIUS: f32 = RESOLUTION as f32 / 72.0 / 2.0;
const DOT_BOX: usize = 6;
type Dot = [u8; DOT_BOX * DOT_BOX];

/// The ribbon's four bands.
pub(crate) const BLACK: u8 = 1;
pub(crate) const MAGENTA: u8 = 2;
pub(crate) const CYAN: u8 = 4;
pub(crate) const YELLOW: u8 = 8;
const BANDS: usize = 4;
/// What each ink makes of white paper. These are ordinary printing inks, not
/// measurements of an Epson ribbon.
const INKS: [[u8; 3]; BANDS] = [[0, 0, 0], [236, 0, 140], [0, 174, 239], [255, 242, 0]];

/// A dot's place on the paper: `across` from the left edge of the print, and
/// `down` from the top of the sheet.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Strike {
    pub(crate) across: u32,
    pub(crate) down: u32,
    pub(crate) ink: u8,
}

/// A printed sheet, 8½ inches wide at 360 pixels to the inch.
pub struct Sheet {
    height: u32,
    /// How dark each ink is at each pixel, for the inks that have been used.
    ink: [Vec<u8>; BANDS],
}

impl Sheet {
    /// A blank sheet, its length in 1/216 inch.
    pub(crate) fn blank(length: u32) -> Self {
        Self {
            height: length * RESOLUTION / DOWN,
            ink: Default::default(),
        }
    }

    pub(crate) fn is_blank(&self) -> bool {
        self.ink.iter().all(Vec::is_empty)
    }

    /// The sheet's width in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        WIDTH
    }

    /// The sheet's height in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    pub(crate) fn strike(&mut self, dot: &Strike, shapes: &DotShapes) {
        // The dot's box starts where pin 1 would at the very top of the sheet.
        let left = MARGIN + dot.across / 2;
        let top = dot.down * 5 / 3;
        let shape = &shapes.0[(dot.down % 3) as usize][(dot.across % 2) as usize];
        for (band, plane) in self.ink.iter_mut().enumerate() {
            if dot.ink & (1 << band) == 0 {
                continue;
            }
            if plane.is_empty() {
                *plane = vec![0; (WIDTH * self.height) as usize];
            }
            for (row, line) in (top..self.height).zip(shape.as_chunks::<DOT_BOX>().0) {
                let start = (row * WIDTH + left) as usize;
                for (pixel, &dark) in plane[start..start + DOT_BOX].iter_mut().zip(line) {
                    let light = u32::from(255 - *pixel) * u32::from(255 - dark);
                    *pixel = 255 - (light / 255) as u8;
                }
            }
        }
    }

    /// The sheet as a PNG: greyscale, unless it has colour on it.
    ///
    /// # Errors
    ///
    /// When the picture can't be encoded.
    pub fn png(&self) -> Result<Vec<u8>, png::EncodingError> {
        let colour = self.ink[1..].iter().any(|plane| !plane.is_empty());
        let size = (WIDTH * self.height) as usize;
        let pixels = if colour {
            let mut pixels = vec![255; size * 3];
            for (plane, ink) in self.ink.iter().zip(INKS) {
                for (pixel, &dark) in pixels.as_chunks_mut::<3>().0.iter_mut().zip(plane) {
                    for (channel, ink) in pixel.iter_mut().zip(ink) {
                        let light = 255 * 255 - u32::from(dark) * u32::from(255 - ink);
                        *channel = (u32::from(*channel) * light / (255 * 255)) as u8;
                    }
                }
            }
            pixels
        } else if self.is_blank() {
            vec![255; size]
        } else {
            self.ink[0].iter().map(|dark| 255 - dark).collect()
        };

        let mut file = Cursor::new(Vec::new());
        let mut encoder = png::Encoder::new(&mut file, WIDTH, self.height);
        encoder.set_color(if colour {
            png::ColorType::Rgb
        } else {
            png::ColorType::Grayscale
        });
        encoder.set_compression(png::Compression::Fast);
        // 360 pixels to the inch, which a PNG counts by the metre.
        encoder.set_pixel_dims(Some(png::PixelDimensions {
            xppu: 14173,
            yppu: 14173,
            unit: png::Unit::Meter,
        }));
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&pixels)?;
        writer.finish()?;
        Ok(file.into_inner())
    }
}

/// A round dot, smoothed at the edge, for each place a strike can fall within a
/// pixel: thirds of one down, and halves across.
pub(crate) struct DotShapes([[Dot; 2]; 3]);

impl DotShapes {
    pub(crate) fn new() -> Self {
        const SAMPLES: usize = 8;
        let shape = |down: f32, across: f32| {
            let mut dot = [0; DOT_BOX * DOT_BOX];
            for (at, pixel) in dot.iter_mut().enumerate() {
                let inside = (0..SAMPLES * SAMPLES)
                    .filter(|sample| {
                        let x = (at % DOT_BOX) as f32 + (sample % SAMPLES) as f32 / 8.0 + 0.0625;
                        let y = (at / DOT_BOX) as f32 + (sample / SAMPLES) as f32 / 8.0 + 0.0625;
                        (x - DOT_RADIUS - across).hypot(y - DOT_RADIUS - down) <= DOT_RADIUS
                    })
                    .count();
                *pixel = (inside * 255 / (SAMPLES * SAMPLES)) as u8;
            }
            dot
        };
        // Five pixels to three steps, so the fraction left is 0, ⅔ or ⅓.
        Self([0.0, 2.0 / 3.0, 1.0 / 3.0].map(|down| [0.0, 0.5].map(|across| shape(down, across))))
    }
}
