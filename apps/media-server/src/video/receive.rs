use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use bytes::{Bytes, BytesMut};
use rtc::rtp::{codec::h264::H264Packet, packet::Packet, packetizer::Depacketizer};

const MAX_PACKETS: u16 = 640;
const MAX_AGE: Duration = Duration::from_millis(150);

pub struct VideoFrame {
    pub data: Bytes,
    pub rtp_timestamp: u32,
    pub arrived: Instant,
    pub keyframe: bool,
    pub(super) clock: Option<super::sync::RtpClock>,
}

#[derive(Default)]
pub(super) struct FrameAssembly {
    current: Option<Pending>,
    next: Option<u16>,
    last: Option<u32>,
    recovered: bool,
}

struct Pending {
    timestamp: u32,
    start: u16,
    end: Option<u16>,
    arrived: Instant,
    packets: HashMap<u16, Bytes>,
}

impl FrameAssembly {
    pub(super) fn needs_keyframe(&self) -> bool {
        !self.recovered
    }

    pub(super) fn push(&mut self, packet: Packet) -> Option<VideoFrame> {
        let timestamp = packet.header.timestamp;
        if self
            .last
            .is_some_and(|last| timestamp.wrapping_sub(last) as i32 <= 0)
        {
            return None;
        }
        let sequence = packet.header.sequence_number;
        if let Some(current) = &self.current {
            if (timestamp.wrapping_sub(current.timestamp) as i32) < 0 {
                return None;
            }
            if timestamp != current.timestamp || current.arrived.elapsed() > MAX_AGE {
                self.current = None;
                self.recovered = false;
                self.next = None;
            }
        }
        let start = self.next.unwrap_or(sequence);
        let pending = self.current.get_or_insert_with(|| Pending {
            timestamp,
            start,
            end: None,
            arrived: Instant::now(),
            packets: HashMap::new(),
        });
        let index = sequence.wrapping_sub(pending.start);
        if index >= MAX_PACKETS || packet.payload.len() > 1_200 || packet.payload.is_empty() {
            return None;
        }
        pending.packets.entry(index).or_insert(packet.payload);
        if packet.header.marker {
            pending.end = Some(index);
        }
        let end = pending.end?;
        if pending.packets.len() < usize::from(end) + 1
            || !(0..=end).all(|offset| pending.packets.contains_key(&offset))
        {
            return None;
        }
        let pending = self.current.take()?;
        self.next = Some(pending.start.wrapping_add(end + 1));
        self.last = Some(timestamp);
        let mut depacketizer = H264Packet::default();
        let mut data = BytesMut::new();
        for i in 0..=end {
            let payload = pending.packets.get(&i)?;
            if i == 0 && !depacketizer.is_partition_head(payload) {
                self.recovered = false;
                return None;
            }
            let Ok(nal) = depacketizer.depacketize(payload) else {
                self.recovered = false;
                return None;
            };
            data.extend_from_slice(&nal);
        }
        let keyframe = data
            .windows(4)
            .any(|prefix| prefix[0..3] == [0, 0, 1] && prefix[3] & 31 == 5);
        self.recovered |= keyframe;
        self.recovered.then_some(VideoFrame {
            data: data.freeze(),
            rtp_timestamp: timestamp,
            arrived: pending.arrived,
            keyframe,
            clock: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtc::rtp::header::Header;

    fn packet(sequence_number: u16, timestamp: u32, marker: bool, nal: u8) -> Packet {
        Packet {
            header: Header {
                sequence_number,
                timestamp,
                marker,
                ..Default::default()
            },
            payload: Bytes::from(vec![nal, 0x11, 0x80]),
        }
    }

    #[test]
    fn reorders_frame_packets_across_rtp_sequence_wrap() {
        let mut frames = FrameAssembly::default();
        assert!(
            frames
                .push(packet(u16::MAX - 1, 1, true, 0x65))
                .unwrap()
                .keyframe
        );
        assert!(frames.push(packet(0, 2, true, 0x61)).is_none());
        assert!(frames.push(packet(u16::MAX, 2, false, 0x61)).is_some());
    }

    #[test]
    fn suppresses_dependent_frames_after_loss_until_a_keyframe() {
        let mut frames = FrameAssembly::default();
        assert!(frames.push(packet(10, 1, true, 0x65)).is_some());
        assert!(frames.push(packet(12, 2, true, 0x61)).is_none());
        assert!(frames.push(packet(13, 3, true, 0x61)).is_none());
        assert!(frames.needs_keyframe());
        assert!(frames.push(packet(14, 4, true, 0x65)).unwrap().keyframe);
        assert!(!frames.needs_keyframe());
    }
}
