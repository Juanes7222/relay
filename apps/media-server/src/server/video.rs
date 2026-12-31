use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicBool, AtomicU64},
};

use relay_protocol::v1::{VideoCatalog, VideoIntent, VideoPublication, VideoSourceKind};

use super::*;
use crate::{
    transport::{H264_PAYLOAD, video_track},
    video::{MAX_VIDEO_SUBSCRIPTIONS, SHARE_AUDIO_PREFIX, SourceKind},
};

const VIDEO_QUEUE: usize = 128;
const MAX_VIDEO_PACKETS_PER_SECOND: u32 = 2_000;
const MAX_VIDEO_BYTES_PER_SECOND: usize = 1_500_000;
const KEYFRAME_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Clone, Default)]
pub(super) struct MemberVideo {
    pub sources: [Option<Arc<VideoSource>>; 2],
    pub viewing: HashSet<u64>,
}

pub(super) struct VideoSource {
    id: u64,
    active: AtomicBool,
    keyframe: AtomicBool,
    bitrate: AtomicU64,
    packets: broadcast::Sender<ForwardedPacket>,
    audio_active: AtomicBool,
    audio: broadcast::Sender<ForwardedPacket>,
}

pub(super) struct Downlink {
    subscription: Subscription,
    viewing: Arc<AtomicBool>,
}

impl MemberVideo {
    pub(super) fn stop(&self) {
        for source in self.sources.iter().flatten() {
            source.active.store(false, Relaxed);
            source.audio_active.store(false, Relaxed);
        }
    }
}

pub(super) fn limited_intent(
    member: &Participant,
    intent: VideoIntent,
    window: &mut Instant,
    count: &mut u8,
) -> Result<()> {
    if window.elapsed() >= Duration::from_secs(1) {
        *window = Instant::now();
        *count = 0;
    }
    ensure!(*count < 24, "video intent quota exceeded");
    *count += 1;
    apply_intent(member, intent);
    Ok(())
}

pub(super) fn apply_intent(member: &Participant, intent: VideoIntent) {
    let mut rooms = member.sfu.rooms();
    let Some(room) = rooms.get_mut(&member.room) else {
        return;
    };
    let viewing = intent
        .subscriptions
        .into_iter()
        .take(MAX_VIDEO_SUBSCRIPTIONS)
        .filter(|id| {
            room.members.iter().any(|(&owner, source)| {
                owner != member.id && source.video.sources.iter().flatten().any(|s| s.id == *id)
            })
        })
        .collect();
    let Some(source) = room.members.get_mut(&member.id) else {
        return;
    };
    let mut changed = source.video.viewing != viewing;
    source.video.viewing = viewing;
    for ((enabled, audio), slot) in [(intent.camera, false), (intent.screen, intent.screen_audio)]
        .into_iter()
        .zip(&mut source.video.sources)
    {
        match (enabled, slot.as_ref()) {
            (true, None) => {
                *slot = Some(Arc::new(VideoSource {
                    id: member.sfu.next_id.fetch_add(1, Relaxed),
                    active: AtomicBool::new(true),
                    keyframe: AtomicBool::new(true),
                    bitrate: AtomicU64::new(0),
                    packets: broadcast::channel(VIDEO_QUEUE).0,
                    audio_active: AtomicBool::new(audio),
                    audio: broadcast::channel(MEDIA_QUEUE).0,
                }));
                changed = true;
            }
            (false, Some(publication)) => {
                publication.active.store(false, Relaxed);
                publication.audio_active.store(false, Relaxed);
                *slot = None;
                changed = true;
            }
            (true, Some(publication)) => {
                changed |= publication.audio_active.swap(audio, Relaxed) != audio;
            }
            _ => {}
        }
    }
    if changed {
        room.changes.send_replace(());
    }
}

pub(super) fn catalog(member: &Participant) -> VideoCatalog {
    let rooms = member.sfu.rooms();
    let Some(room) = rooms.get(&member.room) else {
        return VideoCatalog::default();
    };
    let mut publications = Vec::new();
    for (&owner, source) in &room.members {
        for (kind, publication) in [VideoSourceKind::Camera, VideoSourceKind::Screen]
            .into_iter()
            .zip(&source.video.sources)
        {
            let Some(publication) = publication else {
                continue;
            };
            let local = owner == member.id;
            publications.push(VideoPublication {
                id: publication.id,
                user_id: source
                    .user
                    .map_or_else(|| format!("participant-{owner}"), |user| user.to_string()),
                kind: kind.into(),
                local,
                viewers: if local {
                    room.members
                        .values()
                        .filter(|source| source.video.viewing.contains(&publication.id))
                        .count() as u32
                } else {
                    0
                },
                has_audio: publication.audio_active.load(Relaxed),
            });
        }
    }
    publications.sort_unstable_by_key(|p| p.id);
    VideoCatalog { publications }
}

pub(super) async fn sync(
    member: &Participant,
    peer: &dyn PeerConnection,
    subscriptions: &mut HashMap<u64, Downlink>,
    audio_subscriptions: &mut HashMap<u64, Downlink>,
    budget: Arc<AtomicU64>,
    selected: &watch::Sender<Vec<Arc<VideoSource>>>,
) -> Result<bool> {
    let (available, viewing) = {
        let rooms = member.sfu.rooms();
        let room = rooms.get(&member.room).context("video room ended")?;
        let viewing = &room
            .members
            .get(&member.id)
            .context("video participant ended")?
            .video
            .viewing;
        let available = room
            .members
            .values()
            .flat_map(|source| source.video.sources.iter().flatten())
            .map(|source| (source.id, source.clone()))
            .collect::<HashMap<_, _>>();
        (available, viewing.clone())
    };
    let removed: Vec<_> = subscriptions
        .keys()
        .filter(|id| !available.contains_key(id))
        .copied()
        .collect();
    let mut changed = !removed.is_empty();
    for id in removed {
        if let Some(Downlink { subscription, .. }) = subscriptions.remove(&id) {
            subscription.forwarding.abort();
            peer.remove_track(&subscription.sender).await?;
        }
    }
    let removed_audio: Vec<_> = audio_subscriptions
        .keys()
        .copied()
        .filter(|id| !available.contains_key(id))
        .collect();
    for id in removed_audio {
        if let Some(Downlink { subscription, .. }) = audio_subscriptions.remove(&id) {
            subscription.forwarding.abort();
            peer.remove_track(&subscription.sender).await?;
            changed = true;
        }
    }
    for (&id, downlink) in subscriptions.iter() {
        let selected = viewing.contains(&id);
        if !downlink.viewing.swap(selected, Relaxed)
            && selected
            && let Some(source) = available.get(&id)
        {
            source.keyframe.store(true, Relaxed);
        }
    }
    for (&id, downlink) in audio_subscriptions.iter() {
        downlink.viewing.store(viewing.contains(&id), Relaxed);
    }
    selected.send_replace(
        viewing
            .iter()
            .filter_map(|id| available.get(id).cloned())
            .collect(),
    );
    for (id, source) in available.into_iter().filter(|(id, _)| viewing.contains(id)) {
        if source.audio_active.load(Relaxed) && !audio_subscriptions.contains_key(&id) {
            ensure!(
                peer.get_transceivers().await.len() < MAX_TRANSCEIVERS_PER_SESSION,
                "media connection must rejoin after subscription churn"
            );
            let media = audio_track(format!("{SHARE_AUDIO_PREFIX}{id}"));
            let ssrc = media
                .ssrcs()
                .next()
                .context("shared audio downlink has no SSRC")?;
            let track = Arc::new(TrackLocalStaticRTP::new(media));
            let downlink = peer
                .add_transceiver_from_track(
                    track.clone(),
                    Some(RTCRtpTransceiverInit {
                        direction: RTCRtpTransceiverDirection::Sendonly,
                        ..Default::default()
                    }),
                )
                .await?;
            let sender = downlink
                .sender()
                .await?
                .context("missing shared audio sender")?;
            let packets = source.audio.subscribe();
            let viewing = Arc::new(AtomicBool::new(true));
            let gate = viewing.clone();
            let audio_source = source.clone();
            let forwarding = tokio::spawn(super::forward(
                track,
                ssrc,
                packets,
                member.sfu.clone(),
                move || gate.load(Relaxed) && audio_source.audio_active.load(Relaxed),
            ));
            audio_subscriptions.insert(
                id,
                Downlink {
                    subscription: Subscription { sender, forwarding },
                    viewing,
                },
            );
            changed = true;
        }
        if subscriptions.contains_key(&id) {
            continue;
        }
        ensure!(
            peer.get_transceivers().await.len() < MAX_TRANSCEIVERS_PER_SESSION,
            "media connection must rejoin after subscription churn"
        );
        let media = video_track(id.to_string(), format!("video-{id}"));
        let ssrc = media.ssrcs().next().context("video downlink has no SSRC")?;
        let track = Arc::new(TrackLocalStaticRTP::new(media));
        let downlink = peer
            .add_transceiver_from_track(
                track.clone(),
                Some(RTCRtpTransceiverInit {
                    direction: RTCRtpTransceiverDirection::Sendonly,
                    ..Default::default()
                }),
            )
            .await?;
        let sender = downlink
            .sender()
            .await?
            .context("missing video downlink sender")?;
        let packets = source.packets.subscribe();
        source.keyframe.store(true, Relaxed);
        let viewing = Arc::new(AtomicBool::new(true));
        let forwarding = tokio::spawn(forward(
            track,
            ssrc,
            packets,
            source,
            member.sfu.clone(),
            (budget.clone(), selected.subscribe()),
            viewing.clone(),
        ));
        subscriptions.insert(
            id,
            Downlink {
                subscription: Subscription { sender, forwarding },
                viewing,
            },
        );
        changed = true;
    }
    Ok(changed)
}

#[derive(Clone, Copy)]
pub(super) enum Uplink {
    Voice,
    Video(SourceKind),
    Audio,
}

pub(super) async fn publish(
    track: Arc<dyn TrackRemote>,
    sfu: Arc<Sfu>,
    room: String,
    member: u64,
    uplink: Uplink,
) {
    let shared_audio = matches!(uplink, Uplink::Audio);
    let kind = match uplink {
        Uplink::Video(kind) => kind,
        _ => SourceKind::Screen,
    };
    let mut window = Instant::now();
    let (mut count, mut bytes) = (0, 0);
    let mut measurement = Instant::now();
    let mut measured_bytes = 0u64;
    let mut last_keyframe = None::<Instant>;
    while let Some(event) = track.poll().await {
        match event {
            TrackRemoteEvent::OnRtpPacket(packet) => {
                let arriving = Instant::now();
                if arriving.duration_since(window) >= Duration::from_secs(1) {
                    window = arriving;
                    (count, bytes) = (0, 0);
                }
                let limit = if shared_audio {
                    MAX_UPLINK_PACKETS_PER_SECOND
                } else {
                    MAX_VIDEO_PACKETS_PER_SECOND
                };
                let mtu = if shared_audio { 1275 } else { 1200 };
                if count >= limit
                    || bytes >= MAX_VIDEO_BYTES_PER_SECOND
                    || packet.payload.is_empty()
                    || packet.payload.len() > mtu
                {
                    sfu.rejected.fetch_add(1, Relaxed);
                    continue;
                }
                count += 1;
                bytes += packet.payload.len();
                let publication = sfu
                    .rooms()
                    .get(&room)
                    .and_then(|room| room.members.get(&member))
                    .and_then(|owner| owner.video.sources[kind.index()].clone());
                let Some(source) = publication else { continue };
                let output = if shared_audio {
                    if !source.audio_active.load(Relaxed) {
                        continue;
                    }
                    &source.audio
                } else {
                    measured_bytes += packet.payload.len() as u64;
                    let elapsed = measurement.elapsed();
                    if elapsed >= Duration::from_millis(600) {
                        let bitrate = (measured_bytes as f64 * 8. / elapsed.as_secs_f64()) as u64;
                        let previous = source.bitrate.load(Relaxed);
                        source.bitrate.store(
                            if previous == 0 {
                                bitrate
                            } else {
                                (previous + bitrate) / 2
                            },
                            Relaxed,
                        );
                        measured_bytes = 0;
                        measurement = arriving;
                    }
                    if last_keyframe.is_none_or(|at| at.elapsed() >= KEYFRAME_INTERVAL)
                        && source.keyframe.swap(false, Relaxed)
                    {
                        last_keyframe = Some(arriving);
                        let _ = track.write_rtcp(vec![Box::new(rtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication {
                            sender_ssrc: 0,
                            media_ssrc: packet.header.ssrc,
                        })]).await;
                    }
                    &source.packets
                };
                sfu.received.fetch_add(1, Relaxed);
                let packet = Packet {
                    header: Header {
                        version: 2,
                        marker: packet.header.marker,
                        sequence_number: packet.header.sequence_number,
                        timestamp: packet.header.timestamp,
                        ..Default::default()
                    },
                    payload: packet.payload,
                };
                let _ = output.send(ForwardedPacket { arriving, packet });
            }
            TrackRemoteEvent::OnEnded => return,
            _ => {}
        }
    }
}

// A fast screen can borrow the unused portion of a camera's share when the
// measured total fits. Fall back to fair shares if the downlink is congested.
fn fits_downlink(estimate: u64, rate: u64, rates: impl ExactSizeIterator<Item = u64>) -> bool {
    let available = estimate.saturating_sub(crate::video::VOICE_RESERVE_BPS);
    let required = |bps: u64| bps.saturating_mul(9).div_ceil(8).max(160_000);
    estimate == 0
        || required(rate) <= available / rates.len().max(1) as u64
        || (required(rate) <= available
            && rates.map(required).fold(0u64, u64::saturating_add) <= available)
}

async fn forward(
    track: Arc<TrackLocalStaticRTP>,
    ssrc: u32,
    mut packets: broadcast::Receiver<ForwardedPacket>,
    source: Arc<VideoSource>,
    sfu: Arc<Sfu>,
    (budget, selected): (Arc<AtomicU64>, watch::Receiver<Vec<Arc<VideoSource>>>),
    viewing: Arc<AtomicBool>,
) {
    let mut previous = None;
    let mut allowed = true;
    loop {
        let packet = tokio::select! {
            packet = packets.recv() => packet,
            feedback = track.poll() => {
                match feedback {
                    Some(webrtc::media_stream::track_local::TrackLocalEvent::OnRtcpPacket(packets)) => {
                        if packets.iter().any(|packet| crate::video::feedback::is_pli(packet.as_ref())) {
                            source.keyframe.store(true, Relaxed);
                        }
                    }
                    Some(_) => {}
                    None => tokio::time::sleep(Duration::from_millis(20)).await,
                }
                continue;
            }
        };
        match packet {
            Ok(mut packet) => {
                if !source.active.load(Relaxed) {
                    return;
                }
                if !viewing.load(Relaxed) {
                    continue;
                }
                let remaining = MAX_PACKET_AGE.saturating_sub(packet.arriving.elapsed());
                if previous != Some(packet.packet.header.timestamp) {
                    previous = Some(packet.packet.header.timestamp);
                    let estimate = budget.load(Relaxed);
                    let rate = source.bitrate.load(Relaxed);
                    let can_send = fits_downlink(
                        estimate,
                        rate,
                        selected.borrow().iter().map(|s| s.bitrate.load(Relaxed)),
                    );
                    if can_send && !allowed {
                        source.keyframe.store(true, Relaxed);
                    }
                    allowed = can_send;
                }
                packet.packet.header.ssrc = ssrc;
                packet.packet.header.payload_type = H264_PAYLOAD;
                if allowed
                    && !remaining.is_zero()
                    && matches!(
                        tokio::time::timeout(remaining, track.write_rtp(packet.packet)).await,
                        Ok(Ok(()))
                    )
                {
                    sfu.forwarded.fetch_add(1, Relaxed);
                } else {
                    sfu.dropped.fetch_add(1, Relaxed);
                }
            }
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                sfu.dropped.fetch_add(skipped, Relaxed);
            }
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_uses_spare_camera_capacity_only_when_both_fit() {
        let rates = [10_000_000, 4_500_000];
        assert!(fits_downlink(18_000_000, rates[0], rates.into_iter()));
        assert!(!fits_downlink(16_500_000, rates[0], rates.into_iter()));
        assert!(fits_downlink(12_000_000, rates[1], rates.into_iter()));
        assert!(!fits_downlink(250_000, 0, [0].into_iter()));
    }
}
