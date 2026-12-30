use std::{
    num::NonZeroU32,
    sync::{Arc, Mutex, Weak, mpsc},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use gpu_video::{
    BytesDecoderH264, BytesEncoderH264, DecoderEvent, EncodedInputChunk, InputFrame, OutputFrame,
    RawFrameData, RawFrameRef, VideoDevice, VideoInstance,
    parameters::{
        ColorRange, ColorSpace, DecoderParameters, DecoderUsage, EncoderParametersH264,
        EncoderUsage, ProfileH264, RateControl, VideoAdapterDescriptor, VideoDeviceDescriptor,
        VideoParameters,
    },
};
use yuv::{
    BufferStoreMut, YuvBiPlanarImage, YuvBiPlanarImageMut, YuvConversionMode, YuvRange,
    YuvStandardMatrix,
};

use super::{Quality, RgbaFrame};

const DEADLINE: Duration = Duration::from_millis(80);
static DEVICE: Mutex<[Weak<VideoDevice>; 2]> = Mutex::new([Weak::new(), Weak::new()]);

pub(super) fn device(encode: bool) -> Result<Arc<VideoDevice>> {
    ensure!(
        std::env::var("RELAY_VIDEO_SOFTWARE_ONLY").as_deref() != Ok("1"),
        "software video selected"
    );
    let mut devices = DEVICE
        .lock()
        .map_err(|_| anyhow::anyhow!("video device lock unavailable"))?;
    let index = usize::from(encode);
    if let Some(device) = devices[index].upgrade() {
        return Ok(device);
    }
    let instance = VideoInstance::new(&Default::default())?;
    let adapter = instance
        .create_adapter(&VideoAdapterDescriptor::default())
        .or_else(|_| {
            instance.create_adapter(&VideoAdapterDescriptor {
                supports_encoding: encode,
                supports_decoding: !encode,
            })
        })?;
    let name = adapter.info().name.clone();
    let supported = [adapter.supports_decoding(), adapter.supports_encoding()];
    let device = Arc::new(adapter.create_device(&VideoDeviceDescriptor::default())?);
    tracing::debug!(adapter = %name, "opened Vulkan Video device");
    for (index, supported) in supported.into_iter().enumerate() {
        if supported {
            devices[index] = Arc::downgrade(&device);
        }
    }
    Ok(device)
}

pub(super) struct HardwareEncoder {
    encoder: BytesEncoderH264,
    output: mpsc::Receiver<Vec<u8>>,
    nv12: Vec<u8>,
    width: u32,
    height: u32,
    level_42: bool,
    _device: Arc<VideoDevice>,
}

impl HardwareEncoder {
    pub fn new(quality: Quality, width: u32, height: u32) -> Result<Self> {
        let device = device(true)?;
        let mut output_parameters = VideoDevice::encoder_output_parameters_low_latency(
            ProfileH264::Baseline,
            RateControl::VariableBitrate {
                average_bitrate: u64::from(quality.bps) * 9 / 10,
                max_bitrate: u64::from(quality.bps),
                virtual_buffer_size: Duration::from_millis(400),
            },
        );
        output_parameters.idr_period = NonZeroU32::new(quality.fps);
        output_parameters.max_references = NonZeroU32::new(1);
        output_parameters.usage_flags = Some(EncoderUsage::Conferencing);
        output_parameters.inline_stream_params = Some(true);
        output_parameters.color_space = Some(ColorSpace::BT601Ntsc);
        let (send, output) = mpsc::sync_channel(1);
        let encoder = device.create_bytes_encoder_h264(
            EncoderParametersH264 {
                input_parameters: VideoParameters {
                    width: NonZeroU32::new(width).context("zero video width")?,
                    height: NonZeroU32::new(height).context("zero video height")?,
                    target_framerate: quality.fps.into(),
                },
                output_parameters,
                max_in_flight_submissions: Some(0),
            },
            move |chunk| {
                let _ = send.try_send(chunk.data);
            },
        )?;
        Ok(Self {
            encoder,
            output,
            nv12: vec![0; width as usize * height as usize * 3 / 2],
            width,
            height,
            level_42: quality.requires_level_42(),
            _device: device,
        })
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn encode(&mut self, rgba: &[u8], keyframe: bool) -> Result<Bytes> {
        let stride = self.width;
        let (y, uv) = self.nv12.split_at_mut((self.width * self.height) as usize);
        let mut image = YuvBiPlanarImageMut {
            y_plane: BufferStoreMut::Borrowed(y),
            y_stride: stride,
            uv_plane: BufferStoreMut::Borrowed(uv),
            uv_stride: stride,
            width: self.width,
            height: self.height,
        };
        yuv::rgba_to_yuv_nv12(
            &mut image,
            rgba,
            stride * 4,
            YuvRange::Limited,
            YuvStandardMatrix::Bt601,
            YuvConversionMode::Balanced,
        )?;
        self.encoder.encode(
            &InputFrame {
                data: RawFrameRef {
                    frame: &self.nv12,
                    width: self.width,
                    height: self.height,
                },
                pts: None,
            },
            keyframe,
        )?;
        let mut data = self
            .output
            .recv_timeout(DEADLINE)
            .context("hardware encoder produced no frame before its deadline")?;
        if self.level_42 {
            // gpu-video 0.5 emits a fixed Level 4.1 SPS even for 1080p60.
            // Declare the actual macroblock rate in each inline parameter set.
            for offset in 0..data.len().saturating_sub(6) {
                if data[offset..offset + 3] == [0, 0, 1] && data[offset + 3] & 31 == 7 {
                    data[offset + 6] = data[offset + 6].max(42);
                }
            }
        }
        Ok(Bytes::from(data))
    }
}

pub(super) struct HardwareDecoder {
    decoder: BytesDecoderH264,
    output: mpsc::Receiver<OutputFrame<RawFrameData>>,
    _device: Arc<VideoDevice>,
}

impl HardwareDecoder {
    pub fn new() -> Result<Self> {
        let device = device(false)?;
        let (send, output) = mpsc::sync_channel(1);
        let decoder = device.create_bytes_decoder_h264(
            DecoderParameters {
                usage_flags: DecoderUsage::Streaming,
                max_in_flight_submissions: 0,
                ..Default::default()
            },
            move |frame| {
                let _ = send.try_send(frame);
            },
        )?;
        Ok(Self {
            decoder,
            output,
            _device: device,
        })
    }

    pub fn decode(&mut self, annex_b: &[u8], present: bool) -> Result<Option<RgbaFrame>> {
        self.decoder.decode(EncodedInputChunk {
            data: annex_b,
            pts: None,
        })?;
        self.decoder.process_event(DecoderEvent::SignalFrameEnd)?;
        let Ok(output) = self.output.try_recv() else {
            return Ok(None);
        };
        if !present {
            return Ok(None);
        }
        let RawFrameData {
            frame,
            width,
            height,
        } = output.data;
        let luma = width as usize * height as usize;
        ensure!(
            width <= 1920
                && height <= 1080
                && width.is_multiple_of(2)
                && height.is_multiple_of(2)
                && width >= 2
                && height >= 2
                && frame.len() >= luma + luma / 2,
            "unexpected hardware video surface"
        );
        let (y_plane, uv_plane) = frame.split_at(luma);
        let image = YuvBiPlanarImage {
            y_plane,
            y_stride: width,
            uv_plane,
            uv_stride: width,
            width,
            height,
        };
        let mut pixels = vec![0; luma * 4];
        let matrix = match output.metadata.color_space {
            ColorSpace::BT709 => YuvStandardMatrix::Bt709,
            _ => YuvStandardMatrix::Bt601,
        };
        let range = if output.metadata.color_range == ColorRange::Full {
            YuvRange::Full
        } else {
            YuvRange::Limited
        };
        yuv::yuv_nv12_to_rgba(
            &image,
            &mut pixels,
            width * 4,
            range,
            matrix,
            YuvConversionMode::Balanced,
        )?;
        Ok(Some(RgbaFrame {
            width,
            height,
            pixels,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::codec::{self, ProfilePreset, SoftwareDecoder};
    use std::time::Instant;

    #[test]
    #[ignore = "requires a Vulkan Video H.264 encoder and decoder"]
    fn hardware_round_trip() {
        let quality = ProfilePreset::Video.quality();
        let (width, height) = (1280, 720);
        let rgba = [38, 90, 180, 255].repeat(width as usize * height as usize);
        let mut encoder = HardwareEncoder::new(quality, width, height).unwrap();
        let mut hardware = HardwareDecoder::new().unwrap();
        let mut software = SoftwareDecoder::new().unwrap();
        let start = Instant::now();
        for index in 0..20 {
            let encoded = encoder.encode(&rgba, index == 0).unwrap();
            codec::check_stream_format(&encoded).unwrap();
            let decoded = software
                .decode(&encoded)
                .unwrap()
                .expect("software H.264 interop");
            assert_eq!((decoded.width, decoded.height), (width, height));
            let decoded = hardware
                .decode(&encoded, true)
                .unwrap()
                .expect("Vulkan H.264 frame");
            assert_eq!((decoded.width, decoded.height), (width, height));
            assert!(decoded.pixels[2] > decoded.pixels[0]);
        }
        eprintln!(
            "20 Vulkan encode/decode and software interop iterations in {:?}",
            start.elapsed()
        );
    }
}
