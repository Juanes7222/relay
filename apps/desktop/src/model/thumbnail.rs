mod input;
use flate2::{Compression, write::ZlibEncoder};
pub use input::{Source, load};
use std::io::Write;
use std::{
    fs::File,
    io::{Cursor, Read},
    path::Path,
    sync::Arc,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use iced::widget::image::Handle;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage, imageops};
use relay_protocol::control::{
    AVATAR_FRAME, BANNER_BYTES, BANNER_FRAME, BANNER_HEIGHT, BANNER_WIDTH, FRAME_MS, LOOP_FRAMES,
    PICTURE_BYTES, PICTURE_SIDE as SIDE, loop_limit,
};

const MAX_FILE: u64 = 8 * 1024 * 1024;
const INVALID: &str = "Choose a readable PNG, JPEG, GIF or WebP.";
const TOO_LARGE: &str = "Choose an image up to 8 MB and 16 megapixels, at most 8192 px per side.";

#[derive(Clone)]
pub struct Thumbnail {
    pub preview: Handle,
    pub encoded: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Crop {
    pub banner: bool,
    pub zoom: u32,
    pub x: u32,
    pub y: u32,
}

impl Default for Crop {
    fn default() -> Self {
        Self {
            banner: false,
            zoom: 100,
            x: 50,
            y: 50,
        }
    }
}

impl Crop {
    pub fn region(self, (width, height): (u32, u32)) -> (u32, u32) {
        let aspect = if self.banner { 3 } else { 1 };
        let h = ((width / aspect).min(height) * 100 / self.zoom.clamp(100, 300)).max(1);
        ((h * aspect).min(width), h)
    }

    /// Movement is expressed as a fraction of each visible dimension.
    pub fn dragged(self, (width, height): (u32, u32), dx: f32, dy: f32) -> Self {
        let (w, h) = self.region((width, height));
        let shift = |position: u32, length: u32, visible: u32, drag: f32| {
            if length <= visible {
                return position;
            }
            let offset = drag * 100. * visible as f32 / (length - visible) as f32;
            (position as f32 - offset).round().clamp(0., 100.) as u32
        };
        Self {
            x: shift(self.x, width, w, dx),
            y: shift(self.y, height, h, dy),
            ..self
        }
    }
}

fn resize(source: &RgbaImage, crop: Crop, round: bool, (out_w, out_h): (u32, u32)) -> Vec<u8> {
    let (width, height) = source.dimensions();
    let (w, h) = crop.region((width, height));
    let x = (width - w) * crop.x.min(100) / 100;
    let y = (height - h) * crop.y.min(100) / 100;
    let region = imageops::crop_imm(source, x, y, w, h);
    let mut data =
        imageops::resize(&*region, out_w, out_h, imageops::FilterType::Triangle).into_raw();
    if !crop.banner {
        mask(&mut data, round, out_w);
    }
    data
}

pub fn render(source: &RgbaImage, crop: Crop, round: bool) -> Thumbnail {
    let (w, h) = if crop.banner {
        (BANNER_WIDTH, BANNER_HEIGHT)
    } else {
        (SIDE, SIDE)
    };
    let pixels = resize(source, crop, round, (w, h));
    Thumbnail {
        encoded: STANDARD.encode(&pixels),
        preview: Handle::from_rgba(w, h, pixels),
    }
}

#[derive(Clone)]
pub struct Motion {
    pub frames: Arc<[Handle]>,
    pub encoded: String,
}

pub fn encode_motion(
    source: &Source,
    crop: Crop,
    round: bool,
    current: impl Fn() -> bool,
) -> Option<Motion> {
    let (w, h) = if crop.banner {
        BANNER_FRAME
    } else {
        AVATAR_FRAME
    };
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    let mut frames = Vec::new();
    for frame in source.frames.iter().take(LOOP_FRAMES) {
        if !current() {
            return None;
        }
        let data = resize(frame, crop, round, (w, h));
        encoder.write_all(&data).ok()?;
        frames.push(Handle::from_rgba(w, h, data));
    }
    let bytes = encoder.finish().ok()?;
    if bytes.len() > loop_limit(crop.banner) || frames.len() < 2 {
        return None;
    }
    Some(Motion {
        frames: frames.into(),
        encoded: STANDARD.encode(bytes),
    })
}

pub fn decode_motion(value: &str, round: bool, banner: bool) -> Option<Arc<[Handle]>> {
    let bytes = STANDARD.decode(value).ok()?;
    let mut data = relay_protocol::control::unpack_loop(&bytes, banner)?;
    let (w, h) = if banner { BANNER_FRAME } else { AVATAR_FRAME };
    let size = (w * h * 4) as usize;
    Some(
        data.chunks_exact_mut(size)
            .map(|frame| {
                if !banner {
                    mask(frame, round, w);
                }
                Handle::from_rgba(w, h, frame.to_vec())
            })
            .collect(),
    )
}

pub fn decode(value: &str, round: bool, banner: bool) -> Option<Handle> {
    let mut pixels = STANDARD.decode(value).ok()?;
    if banner {
        return (pixels.len() == BANNER_BYTES)
            .then(|| Handle::from_rgba(BANNER_WIDTH, BANNER_HEIGHT, pixels));
    }
    if pixels.len() != PICTURE_BYTES {
        return None;
    }
    mask(&mut pixels, round, SIDE);
    Some(Handle::from_rgba(SIDE, SIDE, pixels))
}

// Tiny Skia does not clip raster images to a border radius.
fn mask(pixels: &mut [u8], round: bool, side: u32) {
    let half = side as f32 / 2.;
    let radius = if round { half } else { half * 0.46 };
    for (index, pixel) in pixels.chunks_exact_mut(4).enumerate() {
        let edge = |n: usize| ((n as f32 + 0.5 - half).abs() - half + radius).max(0.);
        let distance = edge(index % side as usize).hypot(edge(index / side as usize));
        let opacity = (radius + 0.5 - distance).clamp(0., 1.);
        pixel[3] = pixel[3].min((255. * opacity).round() as u8);
        if pixel[3] == 0 {
            // Do not transmit hidden RGB data outside the visible crop.
            pixel.fill(0);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dragging_follows_the_pointer_and_stops_at_the_image_edges() {
        let crop = super::Crop::default();
        let wide = crop.dragged((300, 150), 0.25, -0.5);
        assert_eq!((wide.x, wide.y), (25, 50));
        let zoomed = super::Crop { zoom: 200, ..crop };
        let moved = zoomed.dragged((150, 150), -0.25, 0.1);
        assert_eq!((moved.x, moved.y), (75, 40));
        let edge = moved.dragged((150, 150), -2., 2.);
        assert_eq!((edge.x, edge.y), (100, 0));
    }

    use super::*;

    #[test]
    fn crop_can_select_either_edge_and_round_trip() {
        let source = RgbaImage::from_fn(40, 20, |x, _| {
            image::Rgba([if x < 20 { 10 } else { 240 }, 10, 0, 255])
        });
        for (x, expected) in [(0, 10), (100, 240)] {
            let thumb = render(
                &source,
                Crop {
                    x,
                    zoom: 200,
                    ..Crop::default()
                },
                true,
            );
            let data = STANDARD.decode(&thumb.encoded).unwrap();
            assert_eq!(data.len(), PICTURE_BYTES);
            assert_eq!(&data[0..4], &[0; 4]);
            assert_eq!(data[PICTURE_BYTES / 2 + 64 * 4], expected);
            assert!(
                data.chunks_exact(4)
                    .all(|pixel| pixel[3] == 0 || pixel[0] == expected)
            );
            assert!(decode(&thumb.encoded, true, false).is_some());
        }
        assert!(decode("AAAA", true, false).is_none());
    }

    #[test]
    fn input_is_identified_by_file_contents_and_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        std::fs::write(&path, b"bad image").unwrap();
        assert!(load(&path).is_err());
        RgbaImage::new(40, 80)
            .save_with_format(&path, ImageFormat::Png)
            .unwrap();
        assert_eq!(load(&path).unwrap().poster.dimensions(), (40, 80));
        File::create(&path).unwrap().set_len(MAX_FILE + 1).unwrap();
        assert_eq!(load(&path).unwrap_err(), TOO_LARGE);
    }

    #[test]
    fn banner_crop_and_drag_use_three_to_one_geometry() {
        let crop = Crop {
            banner: true,
            ..Crop::default()
        };
        assert_eq!(crop.region((600, 400)), (600, 200));
        let moved = crop.dragged((600, 400), 0.5, -0.25);
        assert_eq!((moved.x, moved.y), (50, 75));
        let thumb = render(&RgbaImage::new(36, 24), moved, false);
        assert!(decode(&thumb.encoded, false, true).is_some());
        assert!(decode(&thumb.encoded, false, false).is_none());
    }

    #[test]
    fn gif_timing_and_bounded_motion_round_trip_for_both_shapes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.gif");
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(File::create(&path).unwrap());
            for (value, ms) in [(10, 200), (220, 100)] {
                let pixels = RgbaImage::from_pixel(36, 18, image::Rgba([value, 0, 0, 255]));
                encoder
                    .encode_frame(image::Frame::from_parts(
                        pixels,
                        0,
                        0,
                        image::Delay::from_numer_denom_ms(ms, 1),
                    ))
                    .unwrap();
            }
        }
        let source = load(&path).unwrap();
        assert_eq!(source.frames.len(), 3);
        assert!(Arc::ptr_eq(&source.frames[0], &source.frames[1]));
        assert_ne!(source.frames[0], source.frames[2]);
        for banner in [false, true] {
            let crop = Crop {
                banner,
                ..Crop::default()
            };
            assert!(encode_motion(&source, crop, true, || false).is_none());
            let clip = encode_motion(&source, crop, true, || true).unwrap();
            assert_eq!(decode_motion(&clip.encoded, true, banner).unwrap().len(), 3);
            let mut bytes = STANDARD.decode(clip.encoded).unwrap();
            bytes.pop();
            assert!(relay_protocol::control::unpack_loop(&bytes, banner).is_none());
        }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder
            .write_all(&vec![0; LOOP_FRAMES * 96 * 96 * 4 + 1])
            .unwrap();
        let invalid = encoder.finish().unwrap();
        assert!(relay_protocol::control::unpack_loop(&invalid, false).is_none());
    }

    #[test]
    #[ignore = "requires a development FFmpeg with encoders to generate fixtures"]
    fn import_local_video_formats_without_audio() {
        let dir = tempfile::tempdir().unwrap();
        for ext in ["mp4", "mov", "webm", "mkv", "apng", "webp"] {
            let file = dir.path().join(format!("clip.{ext}"));
            let status = std::process::Command::new("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=120x80:rate=10",
                    "-t",
                    "0.5",
                    "-an",
                ])
                .arg(&file)
                .status()
                .unwrap();
            assert!(status.success(), "{ext}");
            let source = load(&file).unwrap_or_else(|err| panic!("{ext} {err}"));
            assert!(source.frames.len() >= 4, "{ext}");
        }
    }
}
