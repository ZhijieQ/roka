//! What is done with a picture before it is kept: it stands upright, says nothing of where, when and with what it was taken, is
//! no larger than it has to be, and has a small one beside it for lists.

use std::io::Cursor;

use image::{
    ColorType, ExtendedColorType, ImageDecoder, ImageEncoder, ImageFormat, ImageReader,
    ImageResult,
    codecs::{jpeg::JpegEncoder, png::PngEncoder},
    metadata::Orientation,
};

use crate::scaling::Raw;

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
/// Nor more of them than fit in so many megabytes while they are worked on. All that are worked on at once share this: the
/// memory one instance has beside what it needs anyway.
pub(crate) const MEMORY: u32 = 512;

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

fn open(sent: &[u8], format: ImageFormat) -> Result<impl ImageDecoder, Wrong> {
    ImageReader::with_format(Cursor::new(sent), format)
        .into_decoder()
        .map_err(|_| Wrong::Broken)
}

/// So many megabytes it takes at most while it is worked on, read from its head; refused where that is too many.
pub(crate) fn weight(sent: &[u8], format: ImageFormat, how: Photos) -> Result<u32, Wrong> {
    let decoder = open(sent, format)?;
    let (width, height) = decoder.dimensions();
    let points = u64::from(width) * u64::from(height);
    if points > MOST_PIXELS {
        return Err(Wrong::TooLarge);
    }
    let colours = u64::from(decoder.color_type().channel_count());
    let while_read = if format == ImageFormat::Jpeg && ever_sharper(sent) {
        // One that comes ever sharper is put together in the memory first, two bytes for each colour of each point.
        2 * colours * points
    } else if format == ImageFormat::WebP {
        4 * points
    } else {
        0
    };
    let longest = u64::from(how.longest);
    let made = 2 * colours * points.min(longest * longest);
    let decoded = decoder.total_bytes();
    let all = decoded + while_read.max(made) + sent.len() as u64;
    let all = u32::try_from(all >> 20).unwrap_or(u32::MAX);
    if all > MEMORY {
        return Err(Wrong::TooLarge);
    }
    Ok(all + 1)
}

/// Whether a JPEG is a progressive one: the marker its frame begins with.
fn ever_sharper(jpeg: &[u8]) -> bool {
    let mut at = 2;
    while let Some(&[0xFF, marker, a, b]) = jpeg.get(at..at + 4) {
        match marker {
            0xC2 | 0xC6 | 0xCA | 0xCE => return true,
            0xC0 | 0xC1 | 0xDA => return false,
            0xFF => at += 1,
            _ => at += 2 + usize::from(u16::from_be_bytes([a, b])),
        }
    }
    false
}

pub(crate) fn keep(sent: Vec<u8>, format: ImageFormat, how: Photos) -> Result<Kept, Wrong> {
    let mut decoder = open(&sent, format)?;
    let turned = decoder.orientation().map_err(|_| Wrong::Broken)?;
    // That of a printer does not fit what is made here, which is red, green and blue.
    let colours = decoder.icc_profile().ok().flatten();
    let colours = colours.filter(|c| c.get(16..20) == Some(b"RGB "));
    let mut picture = decode(decoder)?;

    let too_large = picture.width.max(picture.height) > how.longest;
    let plain = if turned == Orientation::NoTransforms && !too_large {
        bare(&sent, format)
    } else {
        None
    };
    drop(sent);
    if plain.is_none() {
        if too_large {
            picture = picture.within(how.longest);
        }
        if turned != Orientation::NoTransforms {
            picture = picture.turned(turned);
        }
    }
    let clear = picture.is_clear();
    let (bytes, kind) = if let Some(bytes) = plain {
        (bytes, format.to_mime_type())
    } else {
        let exact = clear || format == ImageFormat::Png;
        write(&picture, exact, 88, colours.as_deref()).map_err(|_| Wrong::Broken)?
    };
    let (width, height) = (picture.width, picture.height);
    let small = if width.max(height) > how.small {
        picture.within(how.small)
    } else {
        picture
    };
    let written = write(&small, clear, 80, colours.as_deref());
    let (small, small_kind) = written.map_err(|_| Wrong::Broken)?;
    Ok(Kept {
        bytes,
        kind,
        width,
        height,
        small,
        small_kind,
    })
}

/// Its points, a byte for each colour: what was finer is made so where it lies.
fn decode(decoder: impl ImageDecoder) -> Result<Raw, Wrong> {
    let (width, height) = decoder.dimensions();
    let (deep, fine) = match decoder.color_type() {
        ColorType::L8 => (1, false),
        ColorType::La8 => (2, false),
        ColorType::Rgb8 => (3, false),
        ColorType::Rgba8 => (4, false),
        ColorType::L16 => (1, true),
        ColorType::La16 => (2, true),
        ColorType::Rgb16 => (3, true),
        ColorType::Rgba16 => (4, true),
        ColorType::Rgb32F | ColorType::Rgba32F | _ => return Err(Wrong::Broken),
    };
    let size = usize::try_from(decoder.total_bytes()).map_err(|_| Wrong::TooLarge)?;
    let mut points = vec![0; size];
    let read = decoder.read_image(&mut points);
    read.map_err(|_| Wrong::Broken)?;
    if fine {
        for at in 0..size / 2 {
            let one = u16::from_ne_bytes([points[2 * at], points[2 * at + 1]]);
            points[at] = u8::try_from((u32::from(one) + 128) / 257).unwrap_or(u8::MAX);
        }
        points.truncate(size / 2);
        points.shrink_to_fit();
    }
    Ok(Raw {
        width,
        height,
        deep,
        points,
    })
}

/// As PNG where every point counts or some are clear, else as JPEG.
fn write(
    picture: &Raw,
    exact: bool,
    quality: u8,
    colours: Option<&[u8]>,
) -> ImageResult<(Vec<u8>, &'static str)> {
    let mut out = Vec::new();
    let as_what = match picture.deep {
        1 => ExtendedColorType::L8,
        2 => ExtendedColorType::La8,
        3 => ExtendedColorType::Rgb8,
        _ => ExtendedColorType::Rgba8,
    };
    let colours = colours.map(<[u8]>::to_vec);
    let kind = if exact {
        let mut to = PngEncoder::new(&mut out);
        if let Some(colours) = colours {
            let _ = to.set_icc_profile(colours); // without it the colours are a little off
        }
        to.write_image(&picture.points, picture.width, picture.height, as_what)?;
        "image/png"
    } else {
        let mut to = JpegEncoder::new_with_quality(&mut out, quality);
        if let Some(colours) = colours {
            let _ = to.set_icc_profile(colours);
        }
        to.write_image(&picture.points, picture.width, picture.height, as_what)?;
        "image/jpeg"
    };
    Ok((out, kind))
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
        assert!(weight(&wall, ImageFormat::Png, HOW).is_err());
    }

    /// The head of a PNG that says it is so large, of so many bits a colour, with clear points.
    fn says_it_is(width: u32, height: u32, bits: u8) -> Vec<u8> {
        let sum = |of: &[u8]| {
            !of.iter().fold(u32::MAX, |sum, &b| {
                (0..8).fold(sum ^ u32::from(b), |s, _| {
                    (s >> 1) ^ (0xEDB8_8320 * (s & 1))
                })
            })
        };
        let mut out = file(1, 1, ImageFormat::Png);
        out[16..20].copy_from_slice(&width.to_be_bytes());
        out[20..24].copy_from_slice(&height.to_be_bytes());
        out[24..26].copy_from_slice(&[bits, 6]);
        let sum = sum(&out[12..29]);
        out[29..33].copy_from_slice(&sum.to_be_bytes());
        out
    }

    #[test]
    fn what_takes_too_much_memory_while_it_is_worked_on_is_refused_by_its_head() {
        let of = |file: &[u8]| weight(file, ImageFormat::Png, Photos::default());
        assert_eq!(of(&says_it_is(7990, 7990, 16)), Err(Wrong::TooLarge));
        assert!(of(&says_it_is(6000, 4000, 16)).unwrap() < MEMORY);
        assert!(of(&says_it_is(120, 60, 8)).unwrap() == 1);
        // That of a camera of 48 million points.
        let mut camera = file(16, 16, ImageFormat::Jpeg);
        let frame = camera.windows(2).position(|two| two == [0xFF, 0xC0]);
        let at = frame.unwrap() + 5;
        camera[at..at + 2].copy_from_slice(&6000_u16.to_be_bytes());
        camera[at + 2..at + 4].copy_from_slice(&8000_u16.to_be_bytes());
        let weighs = weight(&camera, ImageFormat::Jpeg, Photos::default()).unwrap();
        assert!((200..300).contains(&weighs), "{weighs}");
    }

    #[test]
    fn sixteen_bits_a_colour_are_kept_as_eight() {
        let fine = image::ImageBuffer::from_fn(300, 200, |x, y| {
            image::Rgb([
                u16::try_from(x * 218).unwrap(),
                65535,
                u16::try_from(y).unwrap(),
            ])
        });
        let mut sent = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb16(fine.clone())
            .write_to(&mut sent, ImageFormat::Png)
            .unwrap();
        let sent = sent.into_inner();
        let raw = decode(open(&sent, ImageFormat::Png).unwrap()).unwrap();
        let eight = image::DynamicImage::ImageRgb16(fine).to_rgb8();
        assert_eq!(raw.points, eight.into_raw());
    }
}
