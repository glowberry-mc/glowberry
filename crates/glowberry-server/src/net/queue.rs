//! Play queues share one allocation. The game thread holds the lock only
//! while appending a packet, and the network task releases it before encoding.

use crate::host::Instant;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};

use bytes::Bytes;
use glowberry_protocol::frame::SharedBody;
use md5::{Digest, Md5};
use tokio::sync::Notify;
use uuid::Uuid;

#[cfg(not(target_arch = "wasm32"))]
use super::ConnError;
use super::PendingConnection;
#[cfg(not(target_arch = "wasm32"))]
use crate::game::client::Visit;

/// Vanilla's player name check: up to 16 characters from `!` to `~`.
pub(crate) fn is_valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 16 && name.bytes().all(|b| (b'!'..=b'~').contains(&b))
}

/// Vanilla's offline UUID: a version 3 UUID of `OfflinePlayer:<name>`.
pub fn offline_uuid(name: &str) -> Uuid {
    let hash = Md5::digest(format!("OfflinePlayer:{name}"));
    uuid::Builder::from_md5_bytes(hash.into()).into_uuid()
}

const OUTBOUND_BYTES: usize = 16 * 1024 * 1024;
const OUTBOUND_PACKETS: usize = 2048;
const OUTBOUND_GRACE: Duration = Duration::from_secs(5);
// Limit the chunk data ahead of time-sensitive updates on a slow socket.
const BULK_BYTES: usize = 1024 * 1024;
const OUTBOUND_MAX_BYTES: usize = 2 * OUTBOUND_BYTES;
const OUTBOUND_MAX_PACKETS: usize = 4 * OUTBOUND_PACKETS;
const INBOUND_BUDGET: usize = 4 * 1024 * 1024;
const MIN_PACKET_CHARGE: usize = INBOUND_BUDGET / 256;

pub(super) enum Packet {
    Body(Bytes),
    Chunk(Arc<SharedBody>),
}

const _: () = assert!(size_of::<Packet>() == size_of::<Bytes>());

impl Packet {
    fn len(&self) -> usize {
        match self {
            Self::Body(body) => body.len(),
            Self::Chunk(chunk) => chunk.body().len(),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn encode(self, encoder: &mut super::FrameEncoder, out: &mut bytes::BytesMut) {
        match self {
            Self::Body(body) => encoder.encode(&body, out),
            Self::Chunk(chunk) => chunk.encode(encoder, out),
        }
    }

    #[cfg(any(test, feature = "embedded"))]
    fn into_body(self) -> Bytes {
        match self {
            Self::Body(body) => body,
            Self::Chunk(chunk) => chunk.body().clone(),
        }
    }
}

#[derive(Default)]
struct Pending {
    packets: VecDeque<Packet>,
    bytes: usize,
    sender_closed: bool,
    #[cfg(not(target_arch = "wasm32"))]
    visit: Option<Box<Visit>>,
    #[cfg(not(target_arch = "wasm32"))]
    replies: bool,
    receiver_closed: bool,
    overflowed: bool,
    stalled_since: Option<Instant>,
}

impl Pending {
    fn over_limit(&self) -> bool {
        self.bytes > OUTBOUND_BYTES || self.packets.len() > OUTBOUND_PACKETS
    }

    fn failed(&self) -> bool {
        self.overflowed
            || self
                .stalled_since
                .is_some_and(|since| since.elapsed() >= OUTBOUND_GRACE)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn pop(&mut self) -> Result<Option<Packet>, ConnError> {
        if self.failed() {
            return Err(ConnError::OutboundFull);
        }
        let body = self.packets.pop_front();
        if let Some(body) = &body {
            self.bytes -= body.len();
            if self.stalled_since.is_some() && !self.over_limit() {
                self.stalled_since = None;
            }
        }
        Ok(body)
    }
}

#[derive(Default)]
struct Queue {
    outbound: Mutex<Pending>,
    wake_writer: Notify,
    inbound_cost: AtomicUsize,
    wake_reader: Notify,
}

pub(crate) struct Outbound {
    queue: Arc<Queue>,
    /// A join occupies a pending slot until the game accepts it.
    pub(super) pending: Option<PendingConnection>,
    /// The count of [`glowberry_data::swaps`] when the client was sent its
    /// tags. A reload since then has left them out of date.
    pub(crate) tables: u32,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) required_pack: Option<Uuid>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) returning: Option<Box<Visit>>,
}

pub(crate) struct OutboundReceiver(Arc<Queue>);

pub(crate) fn play_channel() -> (Outbound, OutboundReceiver) {
    let queue = Arc::new(Queue::default());
    (
        Outbound {
            queue: queue.clone(),
            pending: None,
            tables: glowberry_data::swaps(),
            #[cfg(not(target_arch = "wasm32"))]
            required_pack: None,
            #[cfg(not(target_arch = "wasm32"))]
            returning: None,
        },
        OutboundReceiver(queue),
    )
}

#[cfg(not(target_arch = "wasm32"))]
impl Outbound {
    pub(crate) fn enable_replies(&self) {
        self.queue.outbound.lock().unwrap().replies = true;
    }
    pub(crate) fn handoff(&self, visit: Box<Visit>) {
        self.queue.outbound.lock().unwrap().visit = Some(visit);
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl OutboundReceiver {
    pub(super) fn replies(&self) -> bool {
        self.0.outbound.lock().unwrap().replies
    }
    pub(crate) fn visit(&self) -> Option<Box<Visit>> {
        self.0.outbound.lock().unwrap().visit.take()
    }
}

impl Outbound {
    pub(crate) fn send(&self, body: Bytes) {
        self.enqueue([Packet::Body(body)]);
    }

    pub(crate) fn send_chunk(&self, chunk: Arc<SharedBody>) {
        self.enqueue([Packet::Chunk(chunk)]);
    }

    /// Both delimiters and the bodies are admitted under one lock. No writer
    /// can see the opening delimiter of a rejected bundle.
    pub(crate) fn bundle(&self, packets: &[Bytes], links: &[Bytes]) {
        const ID: i32 = glowberry_data::packets::play::clientbound::BUNDLE_DELIMITER;
        const { assert!(ID >= 0 && ID < 128) };
        let delimiter = Bytes::from_static(&[ID as u8]);
        // The client counts bodies between delimiters. A holder can have
        // more leads than fit, so send the tail as ordinary updates.
        const LIMIT: usize = 4096;
        let bodies = packets.iter().chain(links);
        self.enqueue(
            std::iter::once(delimiter.clone())
                .chain(bodies.clone().take(LIMIT).cloned())
                .chain([delimiter])
                .chain(bodies.skip(LIMIT).cloned())
                .map(Packet::Body),
        );
    }

    fn enqueue(&self, packets: impl IntoIterator<Item = Packet>) {
        {
            let mut out = self.queue.outbound.lock().unwrap();
            if out.receiver_closed || out.overflowed {
                return;
            }
            let start = out.packets.len();
            let bytes = out.bytes;
            for body in packets {
                if out.failed()
                    || out.bytes.saturating_add(body.len()) > OUTBOUND_MAX_BYTES
                    || out.packets.len() == OUTBOUND_MAX_PACKETS
                {
                    out.packets.truncate(start);
                    out.bytes = bytes;
                    out.overflowed = true;
                    break;
                }
                out.bytes += body.len();
                out.packets.push_back(body);
            }
            if out.over_limit() && out.stalled_since.is_none() {
                out.stalled_since = Some(Instant::now());
            }
        }
        self.queue.wake_writer.notify_one();
    }

    /// Chunk batches and new entity pairings can wait for the writer.
    pub(crate) fn can_send_bulk(&self) -> bool {
        let out = self.queue.outbound.lock().unwrap();
        !out.receiver_closed
            && !out.overflowed
            && out.bytes < BULK_BYTES
            && out.packets.len() < OUTBOUND_PACKETS / 2
    }

    pub(crate) fn release_login(&mut self) {
        self.pending = None;
    }
}

impl Drop for Outbound {
    fn drop(&mut self) {
        self.queue.outbound.lock().unwrap().sender_closed = true;
        self.queue.wake_writer.notify_one();
    }
}

impl OutboundReceiver {
    #[cfg(not(target_arch = "wasm32"))]
    /// Renew the grace period only when bytes reach the socket.
    pub(super) fn wrote(&self) -> Result<(), ConnError> {
        let mut out = self.0.outbound.lock().unwrap();
        if out.overflowed {
            return Err(ConnError::OutboundFull);
        }
        if let Some(since) = &mut out.stalled_since {
            *since = Instant::now();
        }
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn pop_packet(&self) -> Result<Option<Packet>, ConnError> {
        self.0.outbound.lock().unwrap().pop()
    }

    #[cfg(test)]
    fn pop(&self) -> Result<Option<Bytes>, ConnError> {
        Ok(self.pop_packet()?.map(Packet::into_body))
    }

    #[cfg(test)]
    pub(crate) fn try_recv(&mut self) -> Result<Bytes, ()> {
        self.pop().ok().flatten().ok_or(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn recv(&self) -> Result<Option<Packet>, ConnError> {
        loop {
            // Read closure and queue contents under the same lock so the
            // sender can still enqueue its last packet before it goes away.
            {
                let mut out = self.0.outbound.lock().unwrap();
                if let Some(body) = out.pop()? {
                    return Ok(Some(body));
                }
                if out.sender_closed {
                    return Ok(None);
                }
                // Reuse the batch allocation through the socket write. Once
                // idle, leave room for small bursts without keeping join peaks.
                if out.packets.capacity() > 32 {
                    out.packets.shrink_to(16);
                }
            }
            self.0.wake_writer.notified().await;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn admit_packet(&self, body_len: usize) -> InboundPermit {
        loop {
            if let Some(permit) = self.try_admit(body_len) {
                return permit;
            }
            self.0.wake_reader.notified().await;
        }
    }

    pub(crate) fn try_admit(&self, body_len: usize) -> Option<InboundPermit> {
        // Charge for decoded values as well as the event. A large packet can
        // take the entire budget, but cannot queue behind any other packets.
        let cost = (body_len * 32).clamp(MIN_PACKET_CHARGE, INBOUND_BUDGET);
        self.0
            .inbound_cost
            .try_update(Relaxed, Relaxed, |used| {
                (used + cost <= INBOUND_BUDGET).then_some(used + cost)
            })
            .ok()?;
        Some(InboundPermit {
            queue: self.0.clone(),
            cost,
        })
    }

    #[cfg(any(test, feature = "embedded"))]
    pub(crate) fn drain(&self) -> Result<(Vec<Bytes>, bool), ()> {
        let mut out = self.0.outbound.lock().unwrap();
        if out.failed() {
            return Err(());
        }
        out.bytes = 0;
        out.stalled_since = None;
        let packets = Vec::from(std::mem::take(&mut out.packets));
        let closed = out.sender_closed;
        drop(out);
        Ok((packets.into_iter().map(Packet::into_body).collect(), closed))
    }
}

impl Drop for OutboundReceiver {
    fn drop(&mut self) {
        // Drop the packet allocations outside the lock.
        let packets = {
            let mut out = self.0.outbound.lock().unwrap();
            out.receiver_closed = true;
            std::mem::take(&mut out.packets)
        };
        drop(packets);
    }
}

/// Kept by the game event until handling ends, including on early returns.
pub(crate) struct InboundPermit {
    queue: Arc<Queue>,
    cost: usize,
}

impl Drop for InboundPermit {
    fn drop(&mut self) {
        self.queue.inbound_cost.fetch_sub(self.cost, Relaxed);
        self.queue.wake_reader.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_writer_sees_overflow_instead_of_a_silently_dropped_packet() {
        let (send, receive) = play_channel();
        let body = Bytes::from_static(b"update");
        for _ in 0..OUTBOUND_MAX_PACKETS {
            send.send(body.clone());
        }
        send.send(body);
        assert!(matches!(receive.recv().await, Err(ConnError::OutboundFull)));
    }

    #[tokio::test]
    async fn handling_an_event_wakes_the_reader_waiting_for_budget() {
        let (_, receive) = play_channel();
        let permit = receive.admit_packet(INBOUND_BUDGET).await;
        let waiting = receive.admit_packet(1);
        tokio::pin!(waiting);
        tokio::select! {
            biased;
            _ = &mut waiting => panic!("admitted a packet over budget"),
            () = std::future::ready(()) => {}
        }
        drop(permit);
        let _ = tokio::time::timeout(crate::world::wait::HANG, waiting)
            .await
            .expect("reader did not wake");
    }

    #[tokio::test]
    async fn idle_writer_releases_join_capacity_and_reuses_small_bursts() {
        let (send, receive) = play_channel();
        let capacity = || send.queue.outbound.lock().unwrap().packets.capacity();
        for (count, retained) in [(256, 16), (24, 32)] {
            for _ in 0..count {
                send.send(Bytes::from_static(b"update"));
            }
            while receive.pop().unwrap().is_some() {}
            assert!(capacity() >= count);
            tokio::select! {
                biased;
                _ = receive.recv() => panic!("empty channel should wait"),
                () = std::future::ready(()) => {}
            }
            assert_eq!(capacity(), retained);
        }
    }

    #[test]
    fn excess_links_follow_the_closed_bundle() {
        let (send, receive) = play_channel();
        let spawn = Bytes::from_static(b"spawn");
        let link = Bytes::from_static(b"link");
        send.bundle(std::slice::from_ref(&spawn), &vec![link.clone(); 4096]);
        let delimiter = receive.pop().unwrap().unwrap();
        assert_eq!(receive.pop().unwrap(), Some(spawn));
        for _ in 0..4095 {
            assert_eq!(receive.pop().unwrap().as_ref(), Some(&link));
        }
        assert_eq!(receive.pop().unwrap(), Some(delimiter));
        assert_eq!(receive.pop().unwrap(), Some(link));
        assert_eq!(receive.pop().unwrap(), None);
    }

    #[test]
    fn a_bundle_that_cannot_close_never_opens() {
        let (send, receive) = play_channel();
        let body = Bytes::from_static(b"body");
        for _ in 0..OUTBOUND_MAX_PACKETS - 2 {
            send.send(body.clone());
        }
        send.bundle(&[body], &[]);
        assert_eq!(
            send.queue.outbound.lock().unwrap().packets.len(),
            OUTBOUND_MAX_PACKETS - 2
        );
        assert!(matches!(receive.pop(), Err(ConnError::OutboundFull)));
    }

    #[test]
    fn outbound_bursts_pause_bulk_and_can_drain() {
        let (send, receive) = play_channel();
        let body = Bytes::from_static(b"update");
        for _ in 0..=OUTBOUND_PACKETS {
            send.send(body.clone());
        }
        assert!(!send.can_send_bulk());
        while receive.pop().unwrap().is_some() {}
        assert!(send.can_send_bulk());
        assert!(send.queue.outbound.lock().unwrap().stalled_since.is_none());
    }

    #[test]
    fn socket_progress_renews_the_outbound_grace_period() {
        let (send, receive) = play_channel();
        let body = Bytes::from_static(b"update");
        for _ in 0..OUTBOUND_PACKETS + 2 {
            send.send(body.clone());
        }
        send.queue.outbound.lock().unwrap().stalled_since = Some(Instant::now() - OUTBOUND_GRACE);
        receive.wrote().unwrap();
        assert_eq!(receive.pop().unwrap(), Some(body));
        send.queue.outbound.lock().unwrap().stalled_since = Some(Instant::now() - OUTBOUND_GRACE);
        assert!(matches!(receive.pop(), Err(ConnError::OutboundFull)));
    }
}
