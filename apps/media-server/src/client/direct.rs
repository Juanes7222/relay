use std::{net::IpAddr, sync::Arc, time::Instant};

use anyhow::{Context, Result, ensure};
use futures_util::SinkExt;
use relay_protocol::v1::{
    Envelope, VideoCatalog, VideoIntent, VideoPublication, VoiceOffer, VoiceRoster,
    envelope::Payload,
};
use tokio::{sync::mpsc, time};
use tokio_tungstenite::tungstenite::{Message, http::HeaderValue};
use uuid::Uuid;
use webrtc::{
    media_stream::track_local::static_sample::TrackLocalStaticSample,
    peer_connection::RTCSessionDescription,
};

use crate::{
    signaling::encode,
    transport::{MediaNetwork, NEGOTIATION_TIMEOUT, audio_track, create_peer, local_sdp},
    video::{SHARE_AUDIO_PREFIX, SourceKind, VideoPublisher},
};

use super::{
    Resume, Socket, SocketMode, VoicePacket, VoiceSession, add_uplinks, answer, bearer_header,
    open_socket, read_signal,
};

#[derive(Debug, thiserror::Error)]
#[error("direct call signaling ended: {0}")]
pub struct DirectCallError(pub String);

pub(super) struct Call {
    local: String,
    pub(super) remote: String,
    first_local_id: u64,
    first_remote_id: u64,
    pub(super) local_intent: VideoIntent,
    pub(super) remote_intent: VideoIntent,
    remote_share_audio: String,
}

impl Call {
    fn new(local: Uuid, remote: Uuid, offerer: bool) -> Self {
        let (first_local_id, first_remote_id) = if offerer { (1, 3) } else { (3, 1) };
        Self {
            local: local.to_string(),
            remote: remote.to_string(),
            first_local_id,
            first_remote_id,
            local_intent: VideoIntent::default(),
            remote_intent: VideoIntent::default(),
            remote_share_audio: format!("{SHARE_AUDIO_PREFIX}{}", first_remote_id + 1),
        }
    }

    pub(super) fn roster(&self) -> VoiceRoster {
        let mut user_ids = vec![self.local.clone(), self.remote.clone()];
        user_ids.sort_unstable();
        VoiceRoster {
            user_ids,
            supports_audio_state: true,
            ..Default::default()
        }
    }

    pub(super) fn audio_participant(&self, stream: &str) -> Option<Arc<str>> {
        match stream {
            "microphone" => Some(format!("{}/microphone", self.remote).into()),
            stream if stream == self.remote_share_audio => Some(stream.into()),
            _ => None,
        }
    }

    pub(super) fn is_remote_video(&self, id: u64) -> bool {
        id == self.first_remote_id || id == self.first_remote_id + 1
    }

    pub(super) fn catalog(&self) -> VideoCatalog {
        let mut publications = Vec::with_capacity(4);
        for (local, user, first_id, publisher, viewer) in [
            (
                true,
                &self.local,
                self.first_local_id,
                &self.local_intent,
                &self.remote_intent,
            ),
            (
                false,
                &self.remote,
                self.first_remote_id,
                &self.remote_intent,
                &self.local_intent,
            ),
        ] {
            for (id, kind, active, has_audio) in [
                (first_id, SourceKind::Camera, publisher.camera, false),
                (
                    first_id + 1,
                    SourceKind::Screen,
                    publisher.screen,
                    publisher.screen_audio,
                ),
            ] {
                if active {
                    publications.push(VideoPublication {
                        id,
                        user_id: user.clone(),
                        kind: kind.wire() as i32,
                        local,
                        viewers: u32::from(local && viewer.subscriptions.contains(&id)),
                        has_audio,
                    });
                }
            }
        }
        VideoCatalog { publications }
    }
}

impl VoiceSession {
    /// Join a control-authorized two-person call using only local ICE candidates.
    pub async fn connect_direct(
        url: &str,
        token: &str,
        bind_ip: IpAddr,
    ) -> Result<(Self, mpsc::Receiver<VoicePacket>)> {
        let (mut socket, _) = open_socket(url, token, SocketMode::Direct).await?;
        let Some(Payload::DirectCallPeer(pair)) = read(&mut socket).await?.payload else {
            anyhow::bail!("expected a direct call partner");
        };
        let local = Uuid::parse_str(&pair.local_user_id)?;
        let remote = Uuid::parse_str(&pair.peer_user_id)?;
        ensure!(
            local != remote,
            "direct call partner must be a distinct user"
        );
        let direct = Call::new(local, remote, pair.offerer);
        let resume = pair
            .resume_id
            .map(|id| -> Result<Resume> {
                Uuid::parse_str(&id)?;
                let mut key = HeaderValue::from_str(&id)?;
                key.set_sensitive(true);
                Ok(Resume {
                    url: url.to_owned(),
                    key,
                    authorization: Some(bearer_header(token)?),
                })
            })
            .transpose()?;
        let publisher = VideoPublisher::direct(direct.first_local_id)?;
        let microphone = audio_track("microphone".into());
        let ssrc = microphone
            .ssrcs()
            .next()
            .context("voice track has no SSRC")?;
        let track = Arc::new(TrackLocalStaticSample::new(Instant::now(), microphone)?);
        let network = MediaNetwork {
            bind_ip,
            ..Default::default()
        };
        let (peer, mut events) = create_peer(&network, true, 1).await?;
        let setup = async {
            if pair.offerer {
                add_uplinks(peer.as_ref(), &track, Some(&publisher)).await?;
                let offer = peer.create_offer(None).await?;
                let sdp = local_sdp(peer.as_ref(), &mut events, offer).await?;
                time::timeout(
                    NEGOTIATION_TIMEOUT,
                    socket.send(Message::Binary(encode(
                        "direct".into(),
                        Payload::VoiceOffer(VoiceOffer { sdp }),
                    ))),
                )
                .await??;
                let reply = time::timeout(NEGOTIATION_TIMEOUT, read(&mut socket)).await??;
                ensure!(
                    reply.message_id == "direct",
                    "unexpected direct call answer identifier"
                );
                let Some(Payload::VoiceAnswer(answer)) = reply.payload else {
                    anyhow::bail!("expected a direct call answer");
                };
                peer.set_remote_description(RTCSessionDescription::answer(answer.sdp)?)
                    .await?;
            } else {
                let offer = time::timeout(NEGOTIATION_TIMEOUT, read(&mut socket)).await??;
                answer(
                    &mut socket,
                    peer.as_ref(),
                    &mut events,
                    offer,
                    Some((&track, Some(&publisher))),
                )
                .await?;
            }
            Ok::<(), anyhow::Error>(())
        }
        .await;
        if let Err(error) = setup {
            let _ = peer.close().await;
            return Err(error);
        }
        Ok(Self::start_session(
            socket,
            peer,
            events,
            (track, ssrc),
            Some(publisher),
            resume,
            Some(direct),
        ))
    }
}

async fn read(socket: &mut Socket) -> Result<Envelope> {
    let envelope = read_signal(socket).await?;
    if let Some(Payload::RealtimeError(error)) = envelope.payload {
        return Err(DirectCallError(error.code).into());
    }
    Ok(envelope)
}
