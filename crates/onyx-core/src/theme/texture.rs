//! The four noise textures of a space theme, ported from Nook's `FilmGrain.make` (which uses
//! Core Image). Each tile is black and white specks of varying alpha, so tiling it over a
//! colour adds texture without greying the colour. Seeded, so a tile is the same every run;
//! blurs wrap at the edge so the tile repeats seamlessly.

use super::Texture;

/// A square tile of premultiplied RGBA8.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub size: u32,
    pub rgba: Vec<u8>,
}

/// xorshift64*, uniform in [0, 1).
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Core Image's `CIRandomGenerator`: independent uniform noise in R, G and B.
fn random(size: usize, seed: u64) -> Vec<[f64; 3]> {
    let mut n = Noise(seed);
    (0..size * size)
        .map(|_| [n.next(), n.next(), n.next()])
        .collect()
}

/// `CIColorControls` with saturation 0: Rec. 601-ish luma, as Core Image weights it.
fn luma(c: [f64; 3]) -> f64 {
    0.2125 * c[0] + 0.7154 * c[1] + 0.0721 * c[2]
}

/// `CIColorControls` brightness then contrast (around 0.5), clamped.
fn controls(v: f64, brightness: f64, contrast: f64) -> f64 {
    ((v + brightness - 0.5) * contrast + 0.5).clamp(0.0, 1.0)
}

/// `CIGaussianBlur` on a wrapped (periodic) image, `sigma` in pixels.
fn gaussian_wrapped(img: &[[f64; 3]], size: usize, sigma: f64) -> Vec<[f64; 3]> {
    let radius = (sigma * 3.0).ceil() as i64;
    let kernel: Vec<f64> = (-radius..=radius)
        .map(|i| (-(i * i) as f64 / (2.0 * sigma * sigma)).exp())
        .collect();
    let total: f64 = kernel.iter().sum();
    let at = |x: i64, y: i64| {
        img[(y.rem_euclid(size as i64) as usize) * size + x.rem_euclid(size as i64) as usize]
    };
    let pass = |src: &dyn Fn(i64, i64) -> [f64; 3], horizontal: bool| -> Vec<[f64; 3]> {
        (0..size as i64)
            .flat_map(|y| (0..size as i64).map(move |x| (x, y)))
            .map(|(x, y)| {
                let mut acc = [0.0; 3];
                for (k, w) in (-radius..=radius).zip(&kernel) {
                    let c = if horizontal {
                        src(x + k, y)
                    } else {
                        src(x, y + k)
                    };
                    for i in 0..3 {
                        acc[i] += c[i] * w / total;
                    }
                }
                acc
            })
            .collect()
    };
    let horizontal = pass(&at, true);
    let at_h = |x: i64, y: i64| {
        horizontal[(y.rem_euclid(size as i64) as usize) * size + x.rem_euclid(size as i64) as usize]
    };
    pass(&at_h, false)
}

/// `CIMotionBlur` on a wrapped image: the mean along a line of `2 * radius + 1` samples.
fn motion_wrapped(img: &[[f64; 3]], size: usize, radius: i64, angle: f64) -> Vec<[f64; 3]> {
    let (dx, dy) = (angle.cos(), angle.sin());
    let n = size as i64;
    let count = (2 * radius + 1) as f64;
    (0..n)
        .flat_map(|y| (0..n).map(move |x| (x, y)))
        .map(|(x, y)| {
            let mut acc = [0.0; 3];
            for k in -radius..=radius {
                let sx = (x as f64 + dx * k as f64).round() as i64;
                let sy = (y as f64 + dy * k as f64).round() as i64;
                let c = img[(sy.rem_euclid(n) as usize) * size + sx.rem_euclid(n) as usize];
                for i in 0..3 {
                    acc[i] += c[i] / count;
                }
            }
            acc
        })
        .collect()
}

/// The tile for `texture`, or `None` for [`Texture::None`].
pub fn texture_tile(texture: Texture) -> Option<Tile> {
    let (size, grey): (usize, Vec<f64>) = match texture {
        Texture::None => return None,
        Texture::Grain => {
            let size = 256;
            (
                size,
                random(size, 0x6772_6169_6e00_0001)
                    .into_iter()
                    .map(|c| controls(luma(c), 0.0, 1.35))
                    .collect(),
            )
        }
        Texture::Sand => {
            // Clumped speckle: noise blurred a little, then pushed back to full contrast.
            let size = 192;
            let blurred = gaussian_wrapped(&random(size, 0x7361_6e64_0000_0002), size, 0.8);
            (
                size,
                blurred
                    .into_iter()
                    .map(|c| controls(luma(c), 0.0, 3.0))
                    .collect(),
            )
        }
        Texture::Denim => {
            // A diagonal twill: noise smeared along 45 degrees.
            let size = 300;
            let smeared = motion_wrapped(
                &random(size, 0x6465_6e69_6d00_0003),
                size,
                5,
                std::f64::consts::FRAC_PI_4,
            );
            (
                size,
                smeared
                    .into_iter()
                    .map(|c| controls(luma(c), 0.0, 3.5))
                    .collect(),
            )
        }
        Texture::Tweed => {
            // A woven check: two stripe sets crossed (4 px stripes divide the tile),
            // roughened by noise.
            let size = 128;
            let noise = random(size, 0x7477_6565_6400_0004);
            let stripe = |i: usize| -> f64 { if (i / 4).is_multiple_of(2) { 1.0 } else { 0.0 } };
            let grey = (0..size * size)
                .map(|i| {
                    let (x, y) = (i % size, i / size);
                    let weave = controls((stripe(x) + stripe(y)).min(1.0), 0.0, 1.4);
                    let rough = controls(luma(noise[i]), 0.0, 1.2);
                    controls(weave * rough, 0.35, 1.5)
                })
                .collect();
            (size, grey)
        }
    };
    // Above middle grey becomes white, below black, with alpha growing away from the middle.
    let mut rgba = Vec::with_capacity(size * size * 4);
    for g in grey {
        let alpha = ((g - 0.5).abs() * 2.0).min(1.0);
        let value = if g > 0.5 { alpha } else { 0.0 };
        let (v, a) = ((value * 255.0) as u8, (alpha * 255.0) as u8);
        rgba.extend([v, v, v, a]);
    }
    Some(Tile {
        size: size as u32,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [Texture; 4] = [
        Texture::Grain,
        Texture::Sand,
        Texture::Denim,
        Texture::Tweed,
    ];

    #[test]
    fn tiles_have_nook_sizes() {
        for (t, size) in KINDS.into_iter().zip([256, 192, 300, 128]) {
            let tile = texture_tile(t).unwrap();
            assert_eq!(tile.size, size, "{t:?}");
            assert_eq!(tile.rgba.len(), (size * size * 4) as usize);
        }
    }

    #[test]
    fn tile_is_deterministic() {
        for t in KINDS {
            assert_eq!(texture_tile(t), texture_tile(t), "{t:?}");
        }
    }

    #[test]
    fn none_has_no_tile() {
        assert!(texture_tile(Texture::None).is_none());
    }

    #[test]
    fn specks_are_black_or_white() {
        for t in KINDS {
            let tile = texture_tile(t).unwrap();
            assert!(
                tile.rgba.chunks(4).all(|p| p[0] == 0 || p[0] == p[3]),
                "{t:?}"
            );
            // Some of each, so the texture isn't blank.
            assert!(tile.rgba.chunks(4).any(|p| p[3] > 100), "{t:?}");
        }
    }

    /// The mean absolute difference between two columns of a tile, over all channels.
    fn column_diff(tile: &Tile, a: u32, b: u32) -> f64 {
        let s = tile.size as usize;
        let sum: u32 = (0..s)
            .flat_map(|y| (0..4).map(move |c| (y, c)))
            .map(|(y, c)| {
                let (p, q) = (
                    tile.rgba[(y * s + a as usize) * 4 + c],
                    tile.rgba[(y * s + b as usize) * 4 + c],
                );
                u32::from(p.abs_diff(q))
            })
            .sum();
        f64::from(sum) / (s * 4) as f64
    }

    #[test]
    fn tile_wraps_seamlessly() {
        // The wrap (last to first column) must be no rougher than the roughest natural step
        // between two adjacent interior columns, x1.5.
        for t in KINDS {
            let tile = texture_tile(t).unwrap();
            let wrap = column_diff(&tile, tile.size - 1, 0);
            let worst = (1..tile.size - 2)
                .map(|x| column_diff(&tile, x, x + 1))
                .fold(0.0, f64::max);
            assert!(
                wrap <= worst * 1.5,
                "{t:?}: wrap {wrap} interior max {worst}"
            );
        }
    }
}
