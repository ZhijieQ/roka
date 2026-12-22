//! What is done with a picture before it is kept: it stands upright, says nothing of where, when and with what it was taken, is
//! no larger than it has to be, and has a small one beside it for lists.

use std::io::Cursor;

use image::{
    DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, ImageResult,
    codecs::{jpeg::JpegEncoder, png::PngEncoder},
    imageops::FilterType,
    metadata::Orientation,
};

/// How pictures are kept.
#[derive(Clone, Copy, Debug)]
pub struct Photos {
    /// One longer or wider than this is made so large, in pixels.
    pub longest: u32,
    /// The same for the small one.
    pub small: u32,
}

impl Default for Photos {
    fn default() -> Self {
        Self {
            longest: 4096,
            small: 480,
        }
    }
}

/// More pixels than this are not looked at: a small file can say it is as large as a wall.
const MOST_PIXELS: u64 = 64_000_000;

pub(crate) struct Kept {
    pub bytes: Vec<u8>,
    pub kind: &'static str,
    pub width: u32,
    pub height: u32,
    pub small: Vec<u8>,
    pub small_kind: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Wrong {
    Broken,
    TooLarge,
}

pub(crate) fn format(kind: &str) -> Option<ImageFormat> {
    match kind {
        "image/jpeg" => Some(ImageFormat::Jpeg),
        "image/png" => Some(ImageFormat::Png),
        "image/webp" => Some(ImageFormat::WebP),
        _ => None,
    }
}

pub(crate) fn keep(sent: Vec<u8>, format: ImageFormat, how: Photos) -> Result<Kept, Wrong> {
    let broken = |_| Wrong::Broken;
    let mut decoder = ImageReader::with_format(Cursor::new(&sent), format)
        .into_decoder()
        .map_err(broken)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MOST_PIXELS {
        return Err(Wrong::TooLarge);
    }
    let turned = decoder.orientation().map_err(broken)?;
    // That of a printer does not fit what is made here, which is red, green and blue.
    let colours = decoder.icc_profile().ok().flatten();
    let colours = colours.filter(|c| c.get(16..20) == Some(b"RGB "));
    let mut picture = DynamicImage::from_decoder(decoder).map_err(broken)?;

    let plain = if turned == Orientation::NoTransforms && width.max(height) <= how.longest {
        bare(&sent, format)
    } else {
        picture.apply_orientation(turned);
        if width.max(height) > how.longest {
            picture = picture.resize(how.longest, how.longest, FilterType::CatmullRom);
        }
        None
    };
    let clear = picture.color().has_alpha();
    let (bytes, kind) = if let Some(bytes) = plain {
        (bytes, format.to_mime_type())
    } else {
        let exact = clear || format == ImageFormat::Png;
        write(&picture, exact, 88, colours.as_deref()).map_err(broken)?
    };
    let (width, height) = (picture.width(), picture.height());
    let small = if width.max(height) > how.small {
        picture.thumbnail(how.small, how.small)
    } else {
        picture
    };
    let (small, small_kind) = write(&small, clear, 80, colours.as_deref()).map_err(broken)?;
    Ok(Kept {
        bytes,
        kind,
        width,
        height,
        small,
        small_kind,
    })
}

/// As PNG where every point counts or some are clear, else as JPEG.
fn write(
    picture: &DynamicImage,
    exact: bool,
    quality: u8,
    colours: Option<&[u8]>,
) -> ImageResult<(Vec<u8>, &'static str)> {
    let mut out = Vec::new();
    let colours = colours.map(<[u8]>::to_vec);
    let eight = if picture.color().has_alpha() {
        DynamicImage::from(picture.to_rgba8())
    } else {
        DynamicImage::from(picture.to_rgb8())
    };
    if exact {
        let mut to = PngEncoder::new(&mut out);
        if let Some(colours) = colours {
            let _ = to.set_icc_profile(colours); // without it the colours are a little off
        }
        eight.write_with_encoder(to)?;
        Ok((out, "image/png"))
    } else {
        let mut to = JpegEncoder::new_with_quality(&mut out, quality);
        if let Some(colours) = colours {
            let _ = to.set_icc_profile(colours);
        }
        eight.write_with_encoder(to)?;
        Ok((out, "image/jpeg"))
    }
}

/// The same picture to the last point, with nothing in the file but what it takes to show it; none where it is put together in a
/// way that is not understood here.
fn bare(file: &[u8], format: ImageFormat) -> Option<Vec<u8>> {
    if format == ImageFormat::Jpeg {
        bare_jpeg(file)
    } else if format == ImageFormat::Png {
        bare_png(file)
    } else {
        bare_webp(file)
    }
}

fn bare_jpeg(file: &[u8]) -> Option<Vec<u8>> {
    let mut out = file.get(..2)?.to_vec();
    let mut at = 2;
    loop {
        if *file.get(at)? != 0xFF {
            return None;
        }
        let marker = *file.get(at + 1)?;
        match marker {
            0xFF => at += 1, // filling
            0xD9 => {
                // What comes after the end (a second picture, with all of its own that it says) stays behind.
                out.extend([0xFF, 0xD9]);
                return Some(out);
            }
            _ => {
                let long =
                    usize::from(u16::from_be_bytes([*file.get(at + 2)?, *file.get(at + 3)?]));
                let part = file.get(at..at + 2 + long)?;
                let says = part.get(4..)?;
                let needed = match marker {
                    0xE0 => says.starts_with(b"JFIF\0"),
                    0xE2 => says.starts_with(b"ICC_PROFILE\0"),
                    0xEE => says.starts_with(b"Adobe"),
                    0xE1..=0xEF | 0xFE => false,
                    _ => true,
                };
                if needed {
                    out.extend(part);
                }
                at += 2 + long;
                if marker == 0xDA {
                    // The points themselves, up to the next marker that is none of theirs.
                    let rest = file.get(at..)?;
                    let theirs = |m: u8| m == 0 || (0xD0..=0xD7).contains(&m);
                    let ends = rest
                        .windows(2)
                        .position(|w| w[0] == 0xFF && w[1] != 0xFF && !theirs(w[1]))?;
                    out.extend(rest.get(..ends)?);
                    at += ends;
                }
            }
        }
    }
}

fn bare_png(file: &[u8]) -> Option<Vec<u8>> {
    const SHOWN: [&[u8]; 12] = [
        b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"iCCP", b"cICP", b"sBIT", b"bKGD", b"pHYs", b"acTL",
        b"fcTL", b"fdAT",
    ];
    let mut out = file.get(..8)?.to_vec();
    let mut at = 8;
    loop {
        let long = u32::from_be_bytes(file.get(at..at + 4)?.try_into().ok()?) as usize;
        let name = file.get(at + 4..at + 8)?;
        let part = file.get(at..at.checked_add(long)?.checked_add(12)?)?;
        // A capital first: it cannot be shown without.
        if name.first()?.is_ascii_uppercase() || SHOWN.contains(&name) {
            out.extend(part);
        }
        if name == b"IEND" {
            return Some(out);
        }
        at += part.len();
    }
}

fn bare_webp(file: &[u8]) -> Option<Vec<u8>> {
    let mut out = file.get(..12)?.to_vec();
    let ends = u32::from_le_bytes(file.get(4..8)?.try_into().ok()?) as usize + 8;
    let file = file.get(..ends)?;
    let mut at = 12;
    while at < file.len() {
        let long = u32::from_le_bytes(file.get(at + 4..at + 8)?.try_into().ok()?) as usize;
        let name = file.get(at..at + 4)?;
        let part = file.get(at..at + 8 + long + long % 2)?;
        if name != b"EXIF" && name != b"XMP " {
            let begins = out.len();
            out.extend(part);
            if name == b"VP8X" {
                // What it says is in the file: neither of the two any more.
                *out.get_mut(begins + 8)? &= !0b1100;
            }
        }
        at += part.len();
    }
    let long = u32::try_from(out.len() - 8).ok()?;
    out.get_mut(4..8)?.copy_from_slice(&long.to_le_bytes());
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbImage;

    /// Wider than high, red on the left and blue on the right.
    fn picture(width: u32, height: u32) -> RgbImage {
        RgbImage::from_fn(width, height, |x, _| {
            image::Rgb(if x < width / 2 {
                [250, 0, 0]
            } else {
                [0, 0, 250]
            })
        })
    }
    fn file(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        picture(width, height).write_to(&mut out, format).unwrap();
        out.into_inner()
    }
    /// With where it was taken in it, and which side was up.
    fn exif(up: u8) -> Vec<u8> {
        let mut e = b"Exif\0\0MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
        e.extend([up, 0, 0, 0, 0, 0, 0]);
        e.extend(b"GPS 31.23 N");
        e
    }
    fn taken(jpeg: &[u8], up: u8) -> Vec<u8> {
        let e = exif(up);
        let long = u16::try_from(e.len() + 2).unwrap().to_be_bytes();
        [
            &jpeg[..2],
            &[0xFF, 0xE1],
            &long,
            &e,
            &jpeg[2..],
            b"after the end GPS",
        ]
        .concat()
    }
    fn says(bytes: &[u8], what: &[u8]) -> bool {
        bytes.windows(what.len()).any(|w| w == what)
    }
    const HOW: Photos = Photos {
        longest: 200,
        small: 40,
    };

    #[test]
    fn a_picture_that_needs_nothing_stays_as_it_is_but_for_what_it_says() {
        for (format, kind) in [
            (ImageFormat::Jpeg, "image/jpeg"),
            (ImageFormat::Png, "image/png"),
            (ImageFormat::WebP, "image/webp"),
        ] {
            let was = file(120, 60, format);
            let sent = if format == ImageFormat::Jpeg {
                taken(&was, 1)
            } else if format == ImageFormat::Png {
                let text = b"\0\0\0\x07tEXtGPS\0 31\0\0\0\0";
                [&was[..33], text, &was[33..]].concat()
            } else {
                let long = u32::try_from(was.len() + 16 - 8).unwrap().to_le_bytes();
                [&was[..4], &long, &was[8..], b"EXIF\x08\0\0\0GPS 31N\0"].concat()
            };
            assert!(says(&sent, b"GPS"));
            let got = keep(sent, format, HOW).unwrap();
            assert_eq!(got.bytes, was, "{kind}: to the last byte");
            assert_eq!((got.kind, got.width, got.height), (kind, 120, 60));
            let small = image::load_from_memory(&got.small).unwrap();
            assert_eq!((small.width(), small.height()), (40, 20));
        }
    }

    #[test]
    fn one_taken_sideways_stands_upright_and_one_too_large_is_made_smaller() {
        // Turned to the right by a quarter to be seen: what was left is up.
        let got = keep(
            taken(&file(120, 60, ImageFormat::Jpeg), 6),
            ImageFormat::Jpeg,
            HOW,
        )
        .unwrap();
        assert!(!says(&got.bytes, b"GPS") && !says(&got.small, b"GPS"));
        let up = image::load_from_memory(&got.bytes).unwrap().to_rgb8();
        assert_eq!(up.dimensions(), (60, 120));
        assert!(up.get_pixel(30, 10)[0] > 200 && up.get_pixel(30, 110)[2] > 200);
        let got = keep(file(800, 400, ImageFormat::Png), ImageFormat::Png, HOW).unwrap();
        assert_eq!((got.kind, got.width, got.height), ("image/png", 200, 100));
    }

    #[test]
    fn what_is_no_picture_or_too_much_of_one_is_refused() {
        let no = |sent: Vec<u8>| keep(sent, ImageFormat::Png, HOW).err();
        assert_eq!(
            no(b"\x89PNG\r\n\x1a\n and no more".to_vec()),
            Some(Wrong::Broken)
        );
        let mut whole = file(120, 60, ImageFormat::Png);
        whole.truncate(whole.len() / 2);
        assert_eq!(no(whole), Some(Wrong::Broken));
        let mut wall = file(1, 1, ImageFormat::Png);
        wall.splice(16..24, [0, 0, 0x7F, 0, 0, 0, 0x7F, 0]);
        // Its sum over the header is wrong now too; either way it is not looked at.
        assert!(no(wall).is_some());
    }
}
