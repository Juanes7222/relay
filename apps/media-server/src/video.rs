//! Video tracks carried alongside the existing Opus session.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use bytes::Bytes;
use relay_protocol::v1::{VideoCatalog, VideoIntent, VideoSourceKind};
use rtc::{media::Sample, rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication};
use tokio::sync::{mpsc, watch};
use webrtc::media_stream::{
    track_local::{TrackLocal, TrackLocalEvent, static_sample::TrackLocalStaticSample},
    track_remote::{TrackRemote, TrackRemoteEvent},
};

use crate::{
    client::FRAME_DURATION,
    transport::{H264_PAYLOAD, OPUS_PAYLOAD, audio_track, video_track},
};

pub(crate) const SHARE_AUDIO_UPLINK: &str = "relay-share-audio";
pub const SHARE_AUDIO_PREFIX: &str = "share-";

pub const MAX_VIDEO_SUBSCRIPTIONS: usize = 4;
pub const VOICE_RESERVE_BPS: u64 = 256_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Camera,
    Screen,
}

impl SourceKind {
    pub const ALL: [Self; 2] = [Self::Camera, Self::Screen];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub fn wire(self) -> VideoSourceKind {
        match self {
            Self::Camera => VideoSourceKind::Camera,
            Self::Screen => VideoSourceKind::Screen,
        }
    }

    fn uplink(self) -> &'static str {
        match self {
            Self::Camera => "relay-camera",
            Self::Screen => "relay-screen",
        }
    }

    pub(crate) fn from_uplink(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.uplink() == id)
    }
}

pub struct VideoSession {
    pub(crate) intent: watch::Sender<VideoIntent>,
    pub catalog: watch::Receiver<VideoCatalog>,
    pub incoming: mpsc::Receiver<IncomingVideo>,
    pub publisher: VideoPublisher,
    pub sync: AvSync,
}

impl VideoSession {
    pub fn set_intent(&self, camera: bool, screen: bool, subscriptions: Vec<u64>) {
        self.set_intent_with_audio(camera, screen, false, subscriptions);
    }

    pub fn set_intent_with_audio(
        &self,
        camera: bool,
        screen: bool,
        screen_audio: bool,
        subscriptions: Vec<u64>,
    ) {
        self.intent.send_replace(VideoIntent {
            camera,
            screen,
            screen_audio: screen && screen_audio,
            subscriptions: subscriptions
                .into_iter()
                .take(MAX_VIDEO_SUBSCRIPTIONS)
                .collect(),
        });
    }
}

#[derive(Clone)]
pub struct VideoPublisher {
    pub(crate) uplinks: Arc<[VideoUplink; 3]>,
    pub(crate) stopping: Option<watch::Receiver<bool>>,
}

impl VideoPublisher {
    pub(crate) fn new() -> Result<Self> {
        Ok(Self {
            uplinks: Arc::new([
                VideoUplink::new(SourceKind::Camera)?,
                VideoUplink::new(SourceKind::Screen)?,
                VideoUplink::audio()?,
            ]),
            stopping: None,
        })
    }

    pub(crate) fn direct(first_id: u64) -> Result<Self> {
        let camera = SourceKind::Camera.uplink();
        let screen = SourceKind::Screen.uplink();
        Ok(Self {
            uplinks: Arc::new([
                VideoUplink::from_media(video_track(first_id.to_string(), camera.into()))?,
                VideoUplink::from_media(video_track((first_id + 1).to_string(), screen.into()))?,
                VideoUplink::from_media(audio_track(format!(
                    "{SHARE_AUDIO_PREFIX}{}",
                    first_id + 1
                )))?,
            ]),
            stopping: None,
        })
    }

    pub fn take_keyframe_request(&self, kind: SourceKind) -> bool {
        self.uplinks[kind.index()].keyframe.swap(false, Relaxed)
    }

    /// Send a 20 ms Opus frame from explicitly authorized screen loopback.
    pub async fn publish_audio(&self, opus: Bytes, at: Instant, missed: u16) -> Result<()> {
        self.check_open()?;
        let uplink = &self.uplinks[2];
        uplink
            .track
            .write_sample(
                uplink.ssrc,
                OPUS_PAYLOAD,
                &Sample {
                    data: opus,
                    duration: FRAME_DURATION,
                    prev_dropped_packets: missed,
                    ..Sample::new(at)
                },
                &[],
            )
            .await?;
        Ok(())
    }

    /// Publish one H.264 Annex-B access unit.
    pub async fn publish(
        &self,
        kind: SourceKind,
        data: Bytes,
        captured: Instant,
        duration: Duration,
    ) -> Result<()> {
        self.check_open()?;
        let uplink = &self.uplinks[kind.index()];
        uplink
            .track
            .write_sample(
                uplink.ssrc,
                H264_PAYLOAD,
                &Sample {
                    data,
                    duration,
                    ..Sample::new(captured)
                },
                &[],
            )
            .await?;
        Ok(())
    }

    fn check_open(&self) -> Result<()> {
        anyhow::ensure!(
            self.stopping.as_ref().is_none_or(|stop| !*stop.borrow()),
            "video transport is closed"
        );
        Ok(())
    }
}

pub(crate) struct VideoUplink {
    pub track: Arc<TrackLocalStaticSample>,
    keyframe: Arc<AtomicBool>,
    ssrc: u32,
}

impl VideoUplink {
    fn new(kind: SourceKind) -> Result<Self> {
        let media = video_track(kind.uplink().into(), kind.uplink().into());
        Self::from_media(media)
    }

    fn audio() -> Result<Self> {
        Self::from_media(audio_track(SHARE_AUDIO_UPLINK.into()))
    }

    fn from_media(media: rtc::media_stream::MediaStreamTrack) -> Result<Self> {
        let ssrc = media.ssrcs().next().context("share uplink has no SSRC")?;
        Ok(Self {
            track: Arc::new(TrackLocalStaticSample::new(Instant::now(), media)?),
            keyframe: Arc::new(AtomicBool::new(false)),
            ssrc,
        })
    }

    pub fn feedback(&self) -> impl std::future::Future<Output = ()> + use<> {
        let track = self.track.clone();
        let keyframe = self.keyframe.clone();
        async move {
            let mut last = None::<Instant>;
            loop {
                match track.poll().await {
                    Some(TrackLocalEvent::OnRtcpPacket(packets)) => {
                        if packets
                            .iter()
                            .any(|packet| feedback::is_pli(packet.as_ref()))
                            && last.is_none_or(|at| at.elapsed() >= Duration::from_millis(500))
                        {
                            last = Some(Instant::now());
                            keyframe.store(true, Relaxed);
                        }
                    }
                    Some(_) => {}
                    None => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        }
    }
}

pub mod codec;
pub(crate) mod feedback;
mod receive;
mod sync;
pub use receive::VideoFrame;
pub use sync::AvSync;

pub struct IncomingVideo {
    pub id: u64,
    track: Arc<dyn TrackRemote>,
    assembly: receive::FrameAssembly,
    last_pli: Option<Instant>,
    clock: Option<sync::RtpClock>,
}

impl IncomingVideo {
    pub(crate) async fn new(track: Arc<dyn TrackRemote>) -> Option<Self> {
        let id = track.stream_id().await.parse().ok()?;
        Some(Self {
            id,
            track,
            assembly: receive::FrameAssembly::default(),
            last_pli: None,
            clock: None,
        })
    }

    /// Poll complete, ordered H.264 access units until the track ends.
    pub async fn next_frame(&mut self) -> Option<VideoFrame> {
        while let Some(event) = self.track.poll().await {
            match event {
                TrackRemoteEvent::OnRtpPacket(packet) => {
                    let ssrc = packet.header.ssrc;
                    if let Some(mut frame) = self.assembly.push(packet) {
                        frame.clock = self.clock;
                        return Some(frame);
                    }
                    if self.assembly.needs_keyframe()
                        && self
                            .last_pli
                            .is_none_or(|at| at.elapsed() >= Duration::from_millis(500))
                    {
                        self.last_pli = Some(Instant::now());
                        let _ = self
                            .track
                            .write_rtcp(vec![Box::new(PictureLossIndication {
                                sender_ssrc: 0,
                                media_ssrc: ssrc,
                            })])
                            .await;
                    }
                }
                TrackRemoteEvent::OnRtcpPacket(packets) => {
                    if let Some(mapping) = sync::RtpClock::report(&packets) {
                        self.clock = Some(mapping);
                    }
                }
                TrackRemoteEvent::OnEnded => return None,
                _ => {}
            }
        }
        None
    }
}
