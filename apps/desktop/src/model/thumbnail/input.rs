use super::*;
use image::{
    AnimationDecoder,
    codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
};
use std::{
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const VIDEO_ERROR: &str =
    "Cannot read video. Choose a local MP4, MOV or WebM with a supported codec.";
const MAX_VIDEO: u64 = 32 * 1024 * 1024;
const MAX_OUTPUT: u64 = LOOP_FRAMES as u64 * (384 * 384 * 4 + 128);

#[derive(Debug)]
pub struct Source {
    pub poster: Arc<RgbaImage>,
    pub frames: Vec<Arc<RgbaImage>>,
}

impl From<RgbaImage> for Source {
    fn from(image: RgbaImage) -> Self {
        Self {
            poster: Arc::new(image),
            frames: Vec::new(),
        }
    }
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits
}

pub fn load(path: &Path) -> Result<Arc<Source>, &'static str> {
    let file = File::open(path).map_err(|_| INVALID)?;
    let metadata = file.metadata().map_err(|_| INVALID)?;
    if !metadata.is_file() {
        return Err(INVALID);
    }
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["mp4", "m4v", "mov", "webm", "mkv"]
                .iter()
                .any(|v| ext.eq_ignore_ascii_case(v))
        })
    {
        if metadata.len() > MAX_VIDEO {
            return Err("Choose a video up to 32 MB.");
        }
        return video(file).map(Arc::new);
    }
    if metadata.len() > MAX_FILE {
        return Err(TOO_LARGE);
    }
    let mut data = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut data)
        .map_err(|_| INVALID)?;
    if data.len() as u64 > MAX_FILE {
        return Err(TOO_LARGE);
    }
    let mut reader = ImageReader::new(Cursor::new(&data))
        .with_guessed_format()
        .map_err(|_| INVALID)?;
    let format = reader.format().ok_or(INVALID)?;
    if !matches!(
        format,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Gif
    ) {
        return Err(INVALID);
    }
    reader.limits(limits());
    let mut decoder = reader.into_decoder().map_err(|_| INVALID)?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || width.saturating_mul(height) > 16_000_000 {
        return Err(TOO_LARGE);
    }
    let cursor = Cursor::new(&data);
    match format {
        ImageFormat::Gif => {
            drop(decoder);
            let mut gif = GifDecoder::new(cursor).map_err(|_| INVALID)?;
            gif.set_limits(limits()).map_err(|_| TOO_LARGE)?;
            return animation(gif.into_frames());
        }
        ImageFormat::WebP => {
            let webp = WebPDecoder::new(cursor).map_err(|_| INVALID)?;
            if webp.has_animation() {
                drop(decoder);
                return animation(webp.into_frames());
            }
        }
        ImageFormat::Png => {
            let png = PngDecoder::with_limits(cursor, limits()).map_err(|_| INVALID)?;
            if png.is_apng().map_err(|_| INVALID)? {
                drop(decoder);
                return animation(png.apng().map_err(|_| INVALID)?.into_frames());
            }
        }
        _ => {}
    }
    let orientation = decoder.orientation().map_err(|_| INVALID)?;
    let mut decoded = DynamicImage::from_decoder(decoder).map_err(|_| INVALID)?;
    decoded.apply_orientation(orientation);
    if width.max(height) > 1024 {
        decoded = decoded.thumbnail(1024, 1024);
    }
    Ok(Arc::new(decoded.into_rgba8().into()))
}

fn animation(input: image::Frames<'_>) -> Result<Arc<Source>, &'static str> {
    let mut frames = Vec::new();
    let mut elapsed = 0.;
    let mut work = 0u64;
    for frame in input.take(180) {
        let frame = frame.map_err(|_| INVALID)?;
        let (num, den) = frame.delay().numer_denom_ms();
        elapsed += if num == 0 {
            100.
        } else {
            f64::from(num) / f64::from(den)
        };
        let pixels = frame.into_buffer();
        work += u64::from(pixels.width()) * u64::from(pixels.height());
        if work > 96_000_000 {
            return Err("Choose a smaller animation or reduce its frame rate.");
        }
        if f64::from(frames.len() as u32 * FRAME_MS) < elapsed {
            let scaled = if pixels.width().max(pixels.height()) > 384 {
                DynamicImage::ImageRgba8(pixels)
                    .thumbnail(384, 384)
                    .into_rgba8()
            } else {
                pixels
            };
            let frame = Arc::new(scaled);
            while frames.len() < LOOP_FRAMES && f64::from(frames.len() as u32 * FRAME_MS) < elapsed
            {
                frames.push(frame.clone());
            }
        }
        if frames.len() == LOOP_FRAMES {
            break;
        }
    }
    let poster = frames.first().ok_or(INVALID)?.clone();
    if frames.iter().all(|frame| Arc::ptr_eq(frame, &poster)) {
        frames.clear();
    }
    Ok(Arc::new(Source { poster, frames }))
}

#[cfg(all(windows, target_arch = "x86_64"))]
fn bundled_importer() -> std::io::Result<(tempfile::TempDir, Command)> {
    use flate2::read::GzDecoder;
    use ring::digest::{SHA256, digest};
    const ARCHIVE: &[u8] = include_bytes!("../../../assets/ffmpeg/ffmpeg-windows-x86_64.exe.gz");
    const HASH: &str = "393162d4132769fc98a62c00b7491edbbfd0f56cd10a8d80142ce0f7bf633ee7";

    let mut executable = Vec::with_capacity(5 * 1024 * 1024);
    GzDecoder::new(ARCHIVE)
        .take(8 * 1024 * 1024)
        .read_to_end(&mut executable)?;
    if hex::encode(digest(&SHA256, &executable)) != HASH {
        return Err(std::io::Error::other("Invalid bundled FFmpeg executable"));
    }
    let directory = tempfile::Builder::new().prefix("relay-video-").tempdir()?;
    let path = directory.path().canonicalize()?.join("ffmpeg.exe");
    File::create_new(&path)?.write_all(&executable)?;
    let mut command = Command::new(path);
    command
        .current_dir(directory.path())
        .env_remove("FFREPORT")
        .env("PATH", "");
    Ok((directory, command))
}

#[test]
#[cfg(all(windows, target_arch = "x86_64"))]
fn bundled_video_import() {
    let source = load(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets/ffmpeg/test-pattern.mp4")
            .as_path(),
    )
    .unwrap();
    assert_eq!(source.frames.len(), 5);
    assert_eq!(source.poster.dimensions(), (384, 256));
    assert_ne!(source.poster, source.frames[4]);
}

// The inherited file descriptor is seekable for MP4. Never pass a user path or a URL
// to a demuxer. Keep the temporary directory alive until the process exits.
fn video(file: File) -> Result<Source, &'static str> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    let (_directory, mut cmd) = bundled_importer().map_err(|_| "Cannot prepare the bundled video importer. Check temporary storage or reinstall Relay.")?;
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    let mut cmd = Command::new("ffmpeg");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "fd",
            "-format_whitelist",
            "mov,matroska,webm",
            "-threads",
            "1",
            "-max_pixels",
            "16000000",
            "-i",
            "fd:",
            "-map",
            "0:v:0",
            "-an",
            "-sn",
            "-dn",
            "-filter_threads",
            "1",
            "-vf",
            "fps=10,scale=384:384:force_original_aspect_ratio=decrease",
            "-frames:v",
            &LOOP_FRAMES.to_string(),
            "-threads",
            "1",
            "-c:v",
            "pam",
            "-pix_fmt",
            "rgba",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .stdin(Stdio::from(file))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Cannot start the video importer. You can also choose a GIF or WebP.")?;
    let stdout = child.stdout.take().ok_or(VIDEO_ERROR)?;
    let read = thread::Builder::new()
        .spawn(move || {
            let mut bytes = Vec::new();
            stdout
                .take(MAX_OUTPUT + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| VIDEO_ERROR)?;
            Ok::<_, &'static str>(bytes)
        })
        .map_err(|_| {
            let _ = child.kill();
            let _ = child.wait();
            VIDEO_ERROR
        })?;
    let deadline = Instant::now() + Duration::from_secs(12);
    let success = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(30)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let bytes = read.join().map_err(|_| VIDEO_ERROR)??;
    if !success || bytes.len() as u64 > MAX_OUTPUT {
        return Err(VIDEO_ERROR);
    }
    let mut input = bytes.as_slice();
    let mut frames = Vec::new();
    while !input.is_empty() && frames.len() < LOOP_FRAMES {
        let end = input
            .iter()
            .take(128)
            .enumerate()
            .find(|(i, _)| input[*i..].starts_with(b"ENDHDR\n"))
            .map(|(i, _)| i + 7)
            .ok_or(VIDEO_ERROR)?;
        let header = std::str::from_utf8(&input[..end]).map_err(|_| VIDEO_ERROR)?;
        let dimension = |key| {
            header
                .lines()
                .find_map(|line| line.strip_prefix(key)?.parse::<u32>().ok())
                .filter(|n| (1..=384).contains(n))
                .ok_or(VIDEO_ERROR)
        };
        let (w, h) = (dimension("WIDTH ")?, dimension("HEIGHT ")?);
        let len = (w * h * 4) as usize;
        let data = input.get(end..end + len).ok_or(VIDEO_ERROR)?;
        frames.push(Arc::new(
            RgbaImage::from_raw(w, h, data.to_vec()).ok_or(VIDEO_ERROR)?,
        ));
        input = &input[end + len..];
    }
    let poster = frames.first().ok_or(VIDEO_ERROR)?.clone();
    if frames.len() == 1 {
        frames.clear();
    }
    Ok(Source { poster, frames })
}
