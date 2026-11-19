//! Make every cover square.
//!
//! Jellyfin hands back covers in their original shape (often 16:9 video
//! thumbnails, sometimes with flat letterbox bars baked in), and builds playlist
//! images as a 2×2 collage whose tiles are letterboxed the same way. Showing
//! them with `cover` crops the outer shape, but baked-in bars survive. Here we
//! strip such bars and centre-crop to a square, tile by tile for collages.
use image::{imageops, Rgba, RgbaImage};

/// Largest per-channel difference still counted as "the same flat colour" (JPEG noise).
const TOLERANCE: i32 = 26;
/// Share of a line's pixels that must match for it to count as part of a bar.
const FLAT_SHARE: f32 = 0.97;
/// Share of the first line past a bar that must differ from it: a real letterbox
/// ends at a hard edge, while a plain background just fades into the artwork.
const EDGE_SHARE: f32 = 0.5;

/// Square up `img`; `collage` also repairs each tile of a 2×2 playlist collage.
/// Returns `None` when the image is already square with no bars.
pub fn squared(img: &RgbaImage, collage: bool) -> Option<RgbaImage> {
    let mut changed = false;
    let mut out = img.clone();
    if collage && is_square(&out) && out.width() >= 64 {
        changed |= fix_collage_tiles(&mut out);
    }
    match square_content(&out) {
        Some(square) => Some(square),
        None if changed => Some(out),
        None => None,
    }
}

/// A playlist cover made from its tracks' covers: a 2×2 grid when there are four,
/// else the first one. Each cover is squared first (bars removed, centre-cropped),
/// so nothing is squeezed the way Jellyfin's own collages are.
pub fn mosaic(covers: &[RgbaImage], size: u32) -> Option<RgbaImage> {
    let square = |img: &RgbaImage, side: u32| {
        let sq = squared(img, false).unwrap_or_else(|| img.clone());
        imageops::resize(&sq, side, side, imageops::FilterType::CatmullRom)
    };
    match covers.len() {
        0 => None,
        1..=3 => Some(square(&covers[0], size)),
        _ => {
            let half = size / 2;
            let mut out = RgbaImage::new(half * 2, half * 2);
            for (i, cover) in covers.iter().take(4).enumerate() {
                let (x, y) = ((i as u32 % 2) * half, (i as u32 / 2) * half);
                imageops::replace(&mut out, &square(cover, half), x as i64, y as i64);
            }
            Some(out)
        }
    }
}

fn is_square(img: &RgbaImage) -> bool {
    img.width() == img.height()
}

/// Crop away symmetric bars, then the longer side, leaving a centred square.
fn square_content(img: &RgbaImage) -> Option<RgbaImage> {
    let (x, y, w, h) = content_rect(img);
    let side = w.min(h);
    if side == img.width() && side == img.height() {
        return None;
    }
    let (cx, cy) = (x + (w - side) / 2, y + (h - side) / 2);
    Some(imageops::crop_imm(img, cx, cy, side, side).to_image())
}

fn fix_collage_tiles(img: &mut RgbaImage) -> bool {
    let half = img.width() / 2;
    let mut changed = false;
    for (tx, ty) in [(0, 0), (half, 0), (0, half), (half, half)] {
        let tile = imageops::crop_imm(img, tx, ty, half, half).to_image();
        // Only bars count here: a tile's own content is already square.
        let (x, y, w, h) = content_rect(&tile);
        if (w, h) == (half, half) {
            continue;
        }
        let side = w.min(h);
        let square = imageops::crop_imm(&tile, x + (w - side) / 2, y + (h - side) / 2, side, side).to_image();
        let filled = imageops::resize(&square, half, half, imageops::FilterType::CatmullRom);
        imageops::replace(img, &filled, tx as i64, ty as i64);
        changed = true;
    }
    changed
}

/// The region left after removing letterbox (top/bottom) or pillarbox (left/right) bars.
fn content_rect(img: &RgbaImage) -> (u32, u32, u32, u32) {
    let (w, h) = img.dimensions();
    let full = (0, 0, w, h);
    if w < 16 || h < 16 {
        return full;
    }
    let left = flat_run(img, Side::Left);
    let right = flat_run(img, Side::Right);
    let top = flat_run(img, Side::Top);
    let bottom = flat_run(img, Side::Bottom);
    // Bars come in matched pairs on one axis only; flat edges on every side are a
    // plain border that belongs to the artwork.
    if let Some(trim) = paired(left, right, w, top, bottom, h) {
        return (trim.0, 0, w - trim.0 - trim.1, h);
    }
    if let Some(trim) = paired(top, bottom, h, left, right, w) {
        return (0, trim.0, w, h - trim.0 - trim.1);
    }
    full
}

/// Accept bars `a`/`b` across `len` when they mirror each other and the other axis is not flat.
fn paired(a: Run, b: Run, len: u32, c: Run, d: Run, other_len: u32) -> Option<(u32, u32)> {
    let min_bar = (len / 50).max(2);
    let other_flat = c.len > other_len / 100 || d.len > other_len / 100;
    let mirrored = a.len.abs_diff(b.len) <= (len / 25).max(3);
    let content = len.saturating_sub(a.len + b.len);
    let edges = a.edge >= EDGE_SHARE && b.edge >= EDGE_SHARE;
    (a.len >= min_bar && b.len >= min_bar && mirrored && edges && close(a.color, b.color) && !other_flat && content >= len / 5)
        .then_some((a.len, b.len))
}

#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Default)]
struct Run {
    len: u32,
    color: [u8; 3],
    /// Share of the first line past the run that differs from its colour.
    edge: f32,
}

/// How many lines in from `side` are a single flat colour.
fn flat_run(img: &RgbaImage, side: Side) -> Run {
    let (w, h) = img.dimensions();
    let (lines, span) = match side {
        Side::Left | Side::Right => (w, h),
        Side::Top | Side::Bottom => (h, w),
    };
    let pixel = |line: u32, i: u32| -> Rgba<u8> {
        match side {
            Side::Left => *img.get_pixel(line, i),
            Side::Right => *img.get_pixel(w - 1 - line, i),
            Side::Top => *img.get_pixel(i, line),
            Side::Bottom => *img.get_pixel(i, h - 1 - line),
        }
    };
    let color = average((0..span).map(|i| pixel(0, i)));
    let mut len = 0;
    let mut edge = 0.0;
    while len < lines / 2 {
        let matching = (0..span).filter(|&i| close(rgb(pixel(len, i)), color)).count();
        if (matching as f32) < span as f32 * FLAT_SHARE {
            // JPEG blurs the boundary, so judge the edge over the next few lines.
            edge = (len..(len + 4).min(lines))
                .map(|line| {
                    let matching = (0..span).filter(|&i| close(rgb(pixel(line, i)), color)).count();
                    1.0 - matching as f32 / span as f32
                })
                .fold(0.0, f32::max);
            break;
        }
        len += 1;
    }
    Run { len, color, edge }
}

fn rgb(p: Rgba<u8>) -> [u8; 3] {
    [p[0], p[1], p[2]]
}

fn average(pixels: impl Iterator<Item = Rgba<u8>>) -> [u8; 3] {
    let (mut sum, mut n) = ([0u64; 3], 0u64);
    for p in pixels {
        for c in 0..3 {
            sum[c] += p[c] as u64;
        }
        n += 1;
    }
    let n = n.max(1);
    [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]
}

fn close(a: [u8; 3], b: [u8; 3]) -> bool {
    (0..3).all(|c| (a[c] as i32 - b[c] as i32).abs() <= TOLERANCE)
}

#[cfg(test)]
mod tests {
    #[test]
    fn mosaic_keeps_wide_covers_unsqueezed() {
        // A 3:1 cover in red | green | blue bands. Centre-cropped, a tile is all green;
        // squeezed into the tile, its edges would be red and blue.
        let mut wide = RgbaImage::new(300, 100);
        for (x, _, p) in wide.enumerate_pixels_mut() {
            *p = if x < 100 { Rgba([255, 0, 0, 255]) } else if x < 200 { Rgba([0, 255, 0, 255]) } else { Rgba([0, 0, 255, 255]) };
        }
        let covers = vec![wide.clone(), wide.clone(), wide.clone(), wide];
        let m = mosaic(&covers, 200).unwrap();
        assert_eq!(m.dimensions(), (200, 200));
        // Each 100×100 tile is the green middle band only: centre-cropped, not squeezed.
        for (tx, ty) in [(0, 0), (100, 0), (0, 100), (100, 100)] {
            for (dx, dy) in [(5, 50), (50, 50), (95, 50)] {
                let p = m.get_pixel(tx + dx, ty + dy);
                assert!(p[1] > 200 && p[0] < 60 && p[2] < 60, "tile ({tx},{ty}) at ({dx},{dy}) = {p:?}");
            }
        }
    }

    #[test]
    fn mosaic_uses_one_cover_when_fewer_than_four() {
        let img = RgbaImage::from_pixel(50, 80, Rgba([9, 9, 9, 255]));
        assert_eq!(mosaic(&[img.clone(), img], 120).unwrap().dimensions(), (120, 120));
        assert!(mosaic(&[], 120).is_none());
    }

    use super::*;

    /// A busy pattern no edge detector can mistake for a flat bar.
    fn art(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| Rgba([(x * 37 % 251) as u8, (y * 53 % 241) as u8, ((x ^ y) * 11 % 239) as u8, 255]))
    }

    fn framed(inner: &RgbaImage, w: u32, h: u32, bar: [u8; 3]) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(w, h, Rgba([bar[0], bar[1], bar[2], 255]));
        imageops::replace(&mut img, inner, ((w - inner.width()) / 2) as i64, ((h - inner.height()) / 2) as i64);
        img
    }

    #[test]
    fn wide_thumbnail_is_centre_cropped() {
        let out = squared(&art(456, 256), false).unwrap();
        assert_eq!(out.dimensions(), (256, 256));
        assert_eq!(out.get_pixel(0, 0), art(456, 256).get_pixel(100, 0));
    }

    #[test]
    fn pillarbox_bars_are_removed() {
        let cover = art(256, 256);
        let out = squared(&framed(&cover, 456, 256, [88, 52, 28]), false).unwrap();
        assert_eq!(out, cover);
    }

    #[test]
    fn letterbox_inside_a_square_is_removed() {
        let wide = art(300, 200);
        let out = squared(&framed(&wide, 300, 300, [10, 10, 10]), false).unwrap();
        assert_eq!(out.dimensions(), (200, 200));
        assert_eq!(out.get_pixel(0, 0), wide.get_pixel(50, 0));
    }

    #[test]
    fn plain_border_all_round_is_kept() {
        let bordered = framed(&art(200, 200), 256, 256, [250, 250, 250]);
        assert!(squared(&bordered, false).is_none());
    }

    #[test]
    fn collage_tile_with_a_blurred_bar_edge_is_fixed() {
        // Grey bars whose boundary column is a JPEG-style blend of bar and paper.
        let mut tile = RgbaImage::from_pixel(128, 128, Rgba([64, 64, 64, 255]));
        for y in 0..128 {
            for x in 28..100 {
                let paper = Rgba([225, 212, 215, 255]);
                let blend = Rgba([120, 110, 112, 255]);
                let on_edge = (x == 28 || x == 99) && y % 3 != 0;
                tile.put_pixel(x, y, if on_edge { blend } else if (x * 7 + y * 3) % 23 == 0 { Rgba([180, 170, 175, 255]) } else { paper });
            }
        }
        let mut collage = RgbaImage::new(256, 256);
        for (x, y) in [(0, 0), (128, 0), (0, 128), (128, 128)] {
            imageops::replace(&mut collage, &tile, x, y);
        }
        let out = squared(&collage, true).expect("bars should be removed");
        assert_ne!(rgb(*out.get_pixel(2, 64)), [64, 64, 64]);
    }

    #[test]
    fn plain_background_reaching_two_edges_is_kept() {
        // Flat green above and below a design whose lines only partly reach the bands.
        let mut cover = RgbaImage::from_pixel(256, 256, Rgba([40, 90, 60, 255]));
        for y in 20..236 {
            for x in 0..256 {
                if (x + y) % 9 == 0 || y % 40 == 0 {
                    cover.put_pixel(x, y, Rgba([220, 120, 40, 255]));
                }
            }
        }
        assert!(squared(&cover, false).is_none());
    }

    /// Dev check over a real image cache: `CADENZA_ART_DIR=... cargo test -- --ignored real_cache --nocapture`.
    #[test]
    #[ignore]
    fn real_cache_square_covers_report() {
        let dir = std::env::var("CADENZA_ART_DIR").expect("CADENZA_ART_DIR");
        let mut changed = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let Ok(img) = image::open(entry.path()) else { continue };
            let img = img.into_rgba8();
            if img.width() == img.height() && squared(&img, false).is_some() {
                changed.push(entry.file_name());
            }
        }
        println!("square covers that would change: {} {:?}", changed.len(), changed);
    }

    #[test]
    fn square_art_is_left_alone() {
        assert!(squared(&art(256, 256), false).is_none());
        assert!(squared(&art(256, 256), true).is_none());
    }

    #[test]
    fn collage_tiles_lose_their_bars() {
        let tile = art(100, 100);
        let boxed = framed(&imageops::resize(&art(60, 100), 60, 100, imageops::FilterType::Nearest), 100, 100, [90, 90, 40]);
        let mut collage = RgbaImage::new(200, 200);
        imageops::replace(&mut collage, &tile, 0, 0);
        imageops::replace(&mut collage, &boxed, 100, 0);
        imageops::replace(&mut collage, &tile, 0, 100);
        imageops::replace(&mut collage, &tile, 100, 100);
        let out = squared(&collage, true).unwrap();
        assert_eq!(out.dimensions(), (200, 200));
        // The boxed tile's edges are now artwork, not the olive bar.
        for y in [5, 50, 95] {
            assert_ne!(rgb(*out.get_pixel(101, y)), [90, 90, 40]);
            assert_ne!(rgb(*out.get_pixel(198, y)), [90, 90, 40]);
        }
        // Untouched tiles keep their pixels.
        assert_eq!(out.get_pixel(10, 10), tile.get_pixel(10, 10));
    }
}
