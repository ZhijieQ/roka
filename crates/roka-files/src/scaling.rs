//! The points of a picture, made fewer and turned: only what a picture that was sent needs, a row at a time, so that nothing as large
//! as the picture is made beside it.

use image::metadata::Orientation;

/// A picture as its points: from the top left, row by row, a byte for each colour; the last of two or of four says how solid the
/// point is.
pub(crate) struct Raw {
    pub width: u32,
    pub height: u32,
    /// How many bytes a point has.
    pub deep: usize,
    pub points: Vec<u8>,
}

/// Which of the points before become one after, and with what weight each: together one.
struct Taken {
    from: usize,
    with: Vec<f32>,
}

/// Catmull and Rom's curve, which keeps edges sharp; `at` in points.
fn curve(at: f32) -> f32 {
    let at = at.abs();
    if at < 1.0 {
        (1.5 * at - 2.5) * at * at + 1.0
    } else if at < 2.0 {
        ((-0.5 * at + 2.5) * at - 4.0) * at + 2.0
    } else {
        0.0
    }
}

/// For each of `after` points, which of `before` it is made of: the curve is drawn so wide that every one of them counts.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a side is far shorter than what an f32 counts exactly"
)]
fn taken(before: u32, after: u32) -> Vec<Taken> {
    let ratio = before as f32 / after as f32;
    let (wide, reach) = (ratio.max(1.0), 2.0 * ratio.max(1.0));
    let one = |at: u32| {
        let middle = (at as f32 + 0.5) * ratio;
        let from = (middle - reach).floor().max(0.0) as u32;
        let to = ((middle + reach).ceil() as u32).clamp(from + 1, before);
        let with = (from..to).map(|i| curve((i as f32 + 0.5 - middle) / wide));
        let mut with: Vec<f32> = with.collect();
        let sum: f32 = with.iter().sum();
        with.iter_mut().for_each(|w| *w /= sum);
        Taken {
            from: from as usize,
            with,
        }
    };
    (0..after).map(one).collect()
}

impl Raw {
    /// Some of it may be seen through.
    pub fn is_clear(&self) -> bool {
        self.deep.is_multiple_of(2)
    }

    /// The same, so small that neither side is longer than this.
    pub fn within(&self, longest: u32) -> Self {
        let long = u64::from(self.width.max(self.height));
        let side = |side: u32| {
            let side = (u64::from(side) * u64::from(longest) + long / 2) / long;
            u32::try_from(side).unwrap_or(longest).max(1)
        };
        let (width, height) = (side(self.width), side(self.height));
        match self.deep {
            1 => self.scaled::<1>(width, height),
            2 => self.scaled::<2>(width, height),
            3 => self.scaled::<3>(width, height),
            _ => self.scaled::<4>(width, height),
        }
    }

    /// First the rows that become one are laid over each other, then the points of that row: so nearly all the work goes along the
    /// memory. What is clear counts as little as it is seen: else its colour, which nobody saw, would shine at the edges.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it is held between 0 and 255"
    )]
    fn scaled<const DEEP: usize>(&self, width: u32, height: u32) -> Self {
        let clear = self.is_clear();
        let long = self.width as usize * DEEP;
        let across = taken(self.width, width);
        let mut row = vec![0.0_f32; long];
        let mut points = Vec::with_capacity(width as usize * height as usize * DEEP);
        for down in taken(self.height, height) {
            row.fill(0.0);
            let rows = self.points.chunks_exact(long).skip(down.from);
            for (one, &weight) in rows.zip(&down.with) {
                if clear {
                    let (to, _) = row.as_chunks_mut::<DEEP>();
                    for (to, from) in to.iter_mut().zip(one.as_chunks::<DEEP>().0) {
                        let solid = f32::from(from[DEEP - 1]) * weight;
                        for (to, &from) in to.iter_mut().zip(&from[..DEEP - 1]) {
                            *to += f32::from(from) * solid;
                        }
                        to[DEEP - 1] += solid;
                    }
                } else {
                    for (to, &from) in row.iter_mut().zip(one) {
                        *to += f32::from(from) * weight;
                    }
                }
            }
            let (row, _) = row.as_chunks::<DEEP>();
            for one in &across {
                let mut sum = [0.0_f32; DEEP];
                for (from, &weight) in row[one.from..].iter().zip(&one.with) {
                    for (sum, &from) in sum.iter_mut().zip(from) {
                        *sum += from * weight;
                    }
                }
                if clear {
                    let solid = sum[DEEP - 1];
                    let colours = &mut sum[..DEEP - 1];
                    colours
                        .iter_mut()
                        .for_each(|c| *c = if solid > 0.0 { *c / solid } else { 0.0 });
                }
                points.extend(sum.map(|c| (c + 0.5).clamp(0.0, 255.0) as u8));
            }
        }
        Self {
            width,
            height,
            deep: DEEP,
            points,
        }
    }

    /// The same, turned or mirrored so.
    pub fn turned(&self, how: Orientation) -> Self {
        let (w, h) = (self.width as usize, self.height as usize);
        let (last, down, up) = (w * h - 1, w.cast_signed(), -w.cast_signed());
        // The point that comes to the top left, and how far on lies the one that comes to the right of it, and below it.
        let (first, right, below, lies) = match how {
            Orientation::NoTransforms => (0, 1, down, false),
            Orientation::FlipHorizontal => (w - 1, -1, down, false),
            Orientation::Rotate180 => (last, -1, up, false),
            Orientation::FlipVertical => (w * (h - 1), 1, up, false),
            Orientation::Rotate90FlipH => (0, down, 1, true),
            Orientation::Rotate90 => (w * (h - 1), up, 1, true),
            Orientation::Rotate270FlipH => (last, up, -1, true),
            Orientation::Rotate270 => (w - 1, down, -1, true),
        };
        let (width, height) = if lies {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        };
        let mut points = Vec::with_capacity(self.points.len());
        let mut begins = first;
        for _ in 0..height {
            let mut at = begins;
            for _ in 0..width {
                points.extend_from_slice(&self.points[at * self.deep..][..self.deep]);
                at = at.wrapping_add_signed(right);
            }
            begins = begins.wrapping_add_signed(below);
        }
        Self {
            width,
            height,
            deep: self.deep,
            points,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, RgbImage, RgbaImage, imageops::FilterType};

    /// Something with edges, slopes and noise in it.
    fn point(x: u32, y: u32, colour: u32) -> u8 {
        let wave = (x * (3 + colour) + y * 2) % 256;
        let edge = if (x / 37 + y / 23).is_multiple_of(2) {
            90
        } else {
            0
        };
        let noise = (x * 7919 + y * 104_729 + colour * 31).wrapping_mul(2_654_435_761) >> 27;
        u8::try_from((wave / 2 + edge + noise).min(255)).unwrap()
    }
    fn picture(width: u32, height: u32) -> RgbImage {
        RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([point(x, y, 0), point(x, y, 1), point(x, y, 2)])
        })
    }
    fn raw(of: &RgbImage) -> Raw {
        Raw {
            width: of.width(),
            height: of.height(),
            deep: 3,
            points: of.as_raw().clone(),
        }
    }

    /// The library this was taken from says the same, to one of 256 at most: it rounds between the two ways, this does not.
    #[test]
    fn a_picture_is_made_smaller_as_others_make_it() {
        for (width, height, longest) in [
            (640, 480, 200),
            (301, 997, 480),
            (500, 2, 100),
            (90, 90, 89),
        ] {
            let was = picture(width, height);
            let got = raw(&was).within(longest);
            let theirs = DynamicImage::ImageRgb8(was)
                .resize(longest, longest, FilterType::CatmullRom)
                .to_rgb8();
            assert_eq!((got.width, got.height), theirs.dimensions());
            let off = got.points.iter().zip(theirs.as_raw());
            let off = off.map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(off <= 1, "{width}x{height} to {longest}: {off}");
        }
    }

    #[test]
    fn a_picture_is_turned_as_others_turn_it() {
        let was = picture(31, 17);
        for up in 1..=8 {
            let how = Orientation::from_exif(up).unwrap();
            let mut theirs = DynamicImage::ImageRgb8(was.clone());
            theirs.apply_orientation(how);
            let got = raw(&was).turned(how);
            assert_eq!((got.width, got.height), (theirs.width(), theirs.height()));
            assert_eq!(got.points, theirs.into_rgb8().into_raw(), "{up}");
        }
    }

    /// A red disc on nothing, whose nothing is green underneath: no green is seen at its edge.
    #[test]
    fn what_is_clear_gives_no_colour_to_what_is_seen() {
        let was = RgbaImage::from_fn(400, 400, |x, y| {
            let inside = x.abs_diff(200).pow(2) + y.abs_diff(200).pow(2) < 150 * 150;
            image::Rgba(if inside {
                [255, 0, 0, 255]
            } else {
                [0, 255, 0, 0]
            })
        });
        let was = Raw {
            width: 400,
            height: 400,
            deep: 4,
            points: was.into_raw(),
        };
        let small = was.within(50);
        let (points, _) = small.points.as_chunks::<4>();
        assert!(points.iter().all(|p| p[3] == 0 || (p[0] > 250 && p[1] < 5)));
        assert!(points.iter().any(|p| p[3] == 255) && points.iter().any(|p| p[3] == 0));
    }
}
