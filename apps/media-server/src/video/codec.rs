//! Bounded H.264 encoding and decoding outside the transport executor.

use std::time::Duration;

use anyhow::{Result, ensure};
use bytes::Bytes;
use openh264::{
    OpenH264API,
    decoder::Decoder,
    encoder::{
        BitRate, Complexity, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, Level, Profile,
        RateControlMode, UsageType,
    },
    formats::{RgbaSliceU8, YUVBuffer, YUVSource},
};

use super::{SourceKind, VOICE_RESERVE_BPS};

#[cfg(all(windows, feature = "hardware-video"))]
mod hardware;

/// Keep the shared device alive while a preview or subscription is active.
/// Initialization is optional and belongs on a blocking worker.
pub fn prepare_hardware(encode: bool) -> impl Send {
    #[cfg(all(windows, feature = "hardware-video"))]
    {
        hardware::device(encode).ok()
    }
    #[cfg(not(all(windows, feature = "hardware-video")))]
    let _ = encode;
}

fn check_stream_format(annex_b: &[u8]) -> Result<()> {
    use h264_reader::nal::{Nal, RefNal, sps::SeqParameterSet};

    for nal in openh264::nal_units(annex_b) {
        let first = nal.iter().position(|byte| *byte != 0).unwrap_or(nal.len());
        let Some(payload) = nal.get(first + 1..) else {
            continue;
        };
        if payload.first().is_some_and(|header| header & 31 == 7) {
            let sps = SeqParameterSet::from_bits(RefNal::new(payload, &[], true).rbsp_bits())
                .map_err(|_| anyhow::anyhow!("invalid H.264 sequence parameters"))?;
            // Cap coded dimensions as well as the visible crop before a decoder allocates.
            let (width, height) = sps
                .pixel_dimensions()
                .map_err(|_| anyhow::anyhow!("invalid H.264 dimensions"))?;
            ensure!(
                (2..=1920).contains(&width)
                    && (2..=1080).contains(&height)
                    && sps.pic_width_in_mbs_minus1 < 120
                    && sps.pic_height_in_map_units_minus1 < 68,
                "H.264 resolution exceeds the receive budget"
            );
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProfilePreset {
    Documents,
    Games,
    Motion,
    FullHdMotion,
    #[default]
    Video,
    Economy,
}

impl ProfilePreset {
    pub const ALL: [Self; 6] = [
        Self::Documents,
        Self::Games,
        Self::Motion,
        Self::FullHdMotion,
        Self::Video,
        Self::Economy,
    ];

    pub fn quality(self) -> Quality {
        match self {
            Self::Documents => Quality {
                width: 1920,
                height: 1080,
                fps: 15,
                bps: 2_000_000,
            },
            Self::Games => Quality {
                width: 1280,
                height: 720,
                fps: 30,
                bps: 3_500_000,
            },
            Self::Motion => Quality {
                width: 1280,
                height: 720,
                fps: 60,
                bps: 6_000_000,
            },
            Self::FullHdMotion => Quality {
                width: 1920,
                height: 1080,
                fps: 60,
                bps: 10_000_000,
            },
            Self::Video => Quality {
                width: 1920,
                height: 1080,
                fps: 30,
                bps: 4_500_000,
            },
            Self::Economy => Quality {
                width: 1280,
                height: 720,
                fps: 15,
                bps: 1_000_000,
            },
        }
    }
}

impl std::fmt::Display for ProfilePreset {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output.write_str(match self {
            Self::Documents => "Documents",
            Self::Games => "Games",
            Self::Motion => "720p 60 FPS",
            Self::FullHdMotion => "1080p 60 FPS",
            Self::Video => "Video playback",
            Self::Economy => "Economy",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quality {
    pub width: usize,
    pub height: usize,
    pub fps: u32,
    pub bps: u32,
}

impl Quality {
    pub fn interval(self) -> Duration {
        Duration::from_secs_f64(1.0 / f64::from(self.fps))
    }

    pub fn fit(self, width: usize, height: usize) -> (usize, usize) {
        if width <= self.width && height <= self.height {
            return (width & !1, height & !1);
        }
        if width * self.height > height * self.width {
            (self.width & !1, (height * self.width / width) & !1)
        } else {
            ((width * self.height / height) & !1, self.height & !1)
        }
    }
}

/// Quantize the GCC allocation so that minor estimate changes do not restart encoders.
pub fn allocation(
    preset: ProfilePreset,
    uplink: Option<u64>,
    publishers: u64,
    pressured: bool,
) -> Option<Quality> {
    let budget = uplink.map_or(800_000, |rate| {
        rate.saturating_sub(VOICE_RESERVE_BPS) / publishers.max(1)
    });
    quality_for_budget(preset, budget, pressured)
}

/// Share one uplink between a 30 FPS camera and a 60 FPS presentation.
/// Leave room for RTP headers and retransmissions before allocating payload.
pub fn source_allocation(
    kind: SourceKind,
    preset: ProfilePreset,
    uplink: Option<u64>,
    publishers: u64,
    pressured: bool,
) -> Option<Quality> {
    if preset != ProfilePreset::FullHdMotion || publishers != 2 {
        return allocation(preset, uplink, publishers, pressured);
    }
    let payload = uplink.map_or(1_600_000, |bps| {
        bps.saturating_sub(VOICE_RESERVE_BPS) / 9 * 8
    });
    let camera = (payload / 2).min(u64::from(ProfilePreset::Video.quality().bps));
    match kind {
        SourceKind::Camera if camera >= 4_000_000 => {
            quality_for_budget(ProfilePreset::Video, camera, pressured)
        }
        SourceKind::Camera => quality_for_budget(ProfilePreset::Games, camera, pressured),
        SourceKind::Screen => quality_for_budget(preset, payload - camera, pressured),
    }
}

fn quality_for_budget(preset: ProfilePreset, budget: u64, pressured: bool) -> Option<Quality> {
    let mut quality = preset.quality();
    if budget < 240_000 {
        return None;
    }
    if quality.fps == 60 && (pressured || budget < 4_500_000) {
        quality = ProfilePreset::Games.quality();
    } else if preset == ProfilePreset::FullHdMotion && budget < 7_500_000 {
        quality = ProfilePreset::Motion.quality();
    }
    if budget < 650_000 || (pressured && preset.quality().fps < 60) {
        quality.width = 640;
        quality.height = 360;
        quality.fps = 10;
    } else if budget < 1_800_000 {
        quality.width = quality.width.min(1280);
        quality.height = quality.height.min(720);
        quality.fps = quality.fps.min(20);
    }
    quality.bps = quality
        .bps
        .min((budget.min(10_000_000) as u32 / 100_000) * 100_000);
    Some(quality)
}

pub struct SoftwareEncoder {
    encoder: Encoder,
    yuv: Option<YUVBuffer>,
}

impl SoftwareEncoder {
    pub fn new(quality: Quality, kind: SourceKind) -> Result<Self> {
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(quality.bps))
            .max_frame_rate(FrameRate::from_hz(quality.fps as f32))
            .intra_frame_period(IntraFramePeriod::from_num_frames(quality.fps))
            .num_threads(1)
            .complexity(Complexity::Low)
            .adaptive_quantization(kind != SourceKind::Screen)
            .background_detection(kind != SourceKind::Screen)
            .profile(Profile::Baseline)
            .level(if quality.requires_level_42() {
                Level::Level_4_2
            } else {
                Level::Level_4_0
            })
            .rate_control_mode(RateControlMode::Bitrate)
            .usage_type(match kind {
                SourceKind::Screen => UsageType::ScreenContentRealTime,
                SourceKind::Camera => UsageType::CameraVideoRealTime,
            });
        Ok(Self {
            encoder: Encoder::with_api_config(OpenH264API::from_source(), config)?,
            yuv: None,
        })
    }

    pub fn encode_rgba(
        &mut self,
        rgba: &[u8],
        width: usize,
        height: usize,
        force_keyframe: bool,
    ) -> Result<Bytes> {
        ensure!(
            (2..=1920).contains(&width)
                && (2..=1080).contains(&height)
                && width.is_multiple_of(2)
                && height.is_multiple_of(2)
                && rgba.len() == width * height * 4,
            "unsupported video frame geometry"
        );
        if self
            .yuv
            .as_ref()
            .is_none_or(|yuv| yuv.dimensions() != (width, height))
        {
            self.yuv = Some(YUVBuffer::new(width, height));
        }
        let yuv = self
            .yuv
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("missing video buffer"))?;
        yuv.read_rgba8(RgbaSliceU8::new(rgba, (width, height)));
        if force_keyframe {
            self.encoder.force_intra_frame();
        }
        Ok(Bytes::from(self.encoder.encode(yuv)?.to_vec()))
    }
}

impl Quality {
    fn requires_level_42(self) -> bool {
        self.width.div_ceil(16) * self.height.div_ceil(16) * self.fps as usize > 245_760
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    #[test]
    fn paired_full_hd_keeps_camera_at_thirty_and_reserves_voice_and_packet_overhead() {
        let pair = |bps| {
            SourceKind::ALL.map(|kind| {
                source_allocation(kind, ProfilePreset::FullHdMotion, Some(bps), 2, false)
            })
        };
        assert_eq!(
            pair(18_000_000),
            [
                Some(ProfilePreset::Video.quality()),
                Some(ProfilePreset::FullHdMotion.quality())
            ]
        );
        assert_eq!(pair(300_000), [None, None]);
        let [camera, screen] = pair(12_000_000);
        assert_eq!(camera.unwrap().fps, 30);
        assert_eq!(screen.unwrap().height, 720);
        for rate in (300_000..=18_000_000).step_by(50_000) {
            let payload: u64 = pair(rate)
                .into_iter()
                .flatten()
                .map(|q| u64::from(q.bps))
                .sum();
            assert!(payload * 9 / 8 + VOICE_RESERVE_BPS <= rate);
        }
    }

    #[test]
    fn motion_preserves_voice_and_reduces_work_before_suspending() {
        let mode = ProfilePreset::FullHdMotion;
        assert!(mode.quality().requires_level_42());
        assert!(!ProfilePreset::Motion.quality().requires_level_42());
        assert_eq!(
            allocation(mode, Some(11_000_000), 1, false),
            Some(mode.quality())
        );
        let paired = allocation(mode, Some(11_000_000), 2, false).unwrap();
        assert_eq!((paired.height, paired.fps), (720, 60));
        assert!(u64::from(paired.bps) * 2 + VOICE_RESERVE_BPS <= 11_000_000);
        assert_eq!(
            allocation(mode, Some(11_000_000), 1, true),
            Some(ProfilePreset::Games.quality())
        );
        assert!(allocation(mode, Some(300_000), 1, false).is_none());
    }

    #[test]
    fn motion_software_interop_for_camera_and_screen() {
        let mode = ProfilePreset::FullHdMotion.quality();
        let pixels = [50, 105, 192, 255].repeat(mode.width * mode.height);
        for kind in SourceKind::ALL {
            let mut encoder = SoftwareEncoder::new(mode, kind).unwrap();
            let bytes = encoder
                .encode_rgba(&pixels, mode.width, mode.height, true)
                .unwrap();
            let frame = SoftwareDecoder::new()
                .unwrap()
                .decode(&bytes)
                .unwrap()
                .unwrap();
            assert_eq!((frame.width, frame.height), (1920, 1080));
            assert!(frame.pixels[2].abs_diff(192) < 15);
        }
    }
}

pub struct RgbaFrame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

pub struct SoftwareDecoder(Decoder);

impl SoftwareDecoder {
    pub fn new() -> Result<Self> {
        Ok(Self(Decoder::new()?))
    }

    pub fn decode(&mut self, annex_b: &[u8]) -> Result<Option<RgbaFrame>> {
        check_stream_format(annex_b)?;
        self.decode_checked(annex_b, true)
    }

    fn decode_checked(&mut self, annex_b: &[u8], present: bool) -> Result<Option<RgbaFrame>> {
        let Some(frame) = self.0.decode(annex_b)? else {
            return Ok(None);
        };
        if !present {
            return Ok(None);
        }
        let (width, height) = frame.dimensions();
        ensure!(
            (2..=1920).contains(&width) && (2..=1080).contains(&height),
            "unsupported decoded resolution"
        );
        let mut pixels = vec![0; width * height * 4];
        frame.write_rgba8(&mut pixels);
        Ok(Some(RgbaFrame {
            width: width as u32,
            height: height as u32,
            pixels,
        }))
    }
}

pub struct PreferredEncoder {
    quality: Quality,
    kind: SourceKind,
    software: Option<SoftwareEncoder>,
    #[cfg(all(windows, feature = "hardware-video"))]
    hardware: Option<hardware::HardwareEncoder>,
}

impl PreferredEncoder {
    pub fn new(quality: Quality, kind: SourceKind) -> Self {
        Self {
            quality,
            kind,
            software: None,
            #[cfg(all(windows, feature = "hardware-video"))]
            hardware: None,
        }
    }

    pub fn backend(&self) -> &'static str {
        #[cfg(all(windows, feature = "hardware-video"))]
        if self.hardware.is_some() {
            return "Vulkan Video";
        }
        "OpenH264 software"
    }

    pub fn encode(&mut self, frame: &RgbaFrame, keyframe: bool) -> Result<Bytes> {
        let (width, height) = (frame.width as usize, frame.height as usize);
        ensure!(
            (2..=1920).contains(&width)
                && (2..=1080).contains(&height)
                && width.is_multiple_of(2)
                && height.is_multiple_of(2)
                && frame.pixels.len() == width * height * 4,
            "unsupported video frame geometry"
        );
        #[cfg(all(windows, feature = "hardware-video"))]
        if self.software.is_none() {
            let dimensions = (frame.width, frame.height);
            let result = (|| {
                if self
                    .hardware
                    .as_ref()
                    .is_none_or(|encoder| encoder.dimensions() != dimensions)
                {
                    self.hardware = Some(hardware::HardwareEncoder::new(
                        self.quality,
                        dimensions.0,
                        dimensions.1,
                    )?);
                }
                self.hardware
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("missing hardware encoder"))?
                    .encode(&frame.pixels, keyframe)
            })();
            match result {
                Ok(output) => return Ok(output),
                Err(error) => {
                    tracing::debug!(%error, "using software video encoding");
                    self.hardware = None;
                }
            }
        }
        if self.software.is_none() {
            self.software = Some(SoftwareEncoder::new(self.quality, self.kind)?);
        }
        self.software
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("missing software encoder"))?
            .encode_rgba(&frame.pixels, width, height, keyframe)
    }
}

#[derive(Default)]
pub struct PreferredDecoder {
    software: Option<SoftwareDecoder>,
    #[cfg(all(windows, feature = "hardware-video"))]
    hardware: Option<hardware::HardwareDecoder>,
    waiting_for_keyframe: bool,
}

impl PreferredDecoder {
    pub fn backend(&self) -> &'static str {
        #[cfg(all(windows, feature = "hardware-video"))]
        if self.hardware.is_some() {
            return "Vulkan Video";
        }
        "OpenH264 software"
    }

    pub fn decode(
        &mut self,
        annex_b: &[u8],
        keyframe: bool,
        present: bool,
    ) -> Result<Option<RgbaFrame>> {
        check_stream_format(annex_b)?;
        #[cfg(all(windows, feature = "hardware-video"))]
        if self.software.is_none() {
            let result = (|| {
                if self.hardware.is_none() {
                    self.hardware = Some(hardware::HardwareDecoder::new()?);
                }
                self.hardware
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("missing hardware decoder"))?
                    .decode(annex_b, present)
            })();
            match result {
                Ok(output) => return Ok(output),
                Err(error) => {
                    tracing::debug!(%error, "using software video decoding");
                    self.hardware = None;
                    self.waiting_for_keyframe = !keyframe;
                }
            }
        }
        if self.software.is_none() {
            self.software = Some(SoftwareDecoder::new()?);
        }
        if self.waiting_for_keyframe && !keyframe {
            return Ok(None);
        }
        self.waiting_for_keyframe = false;
        self.software
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("missing software decoder"))?
            .decode_checked(annex_b, present)
    }
}
