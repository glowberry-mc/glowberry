//! Play queues share one allocation. The game thread holds the lock only
//! while appending a packet, and the network task releases it before encoding.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

use bytes::Bytes;
use tokio::sync::{Notify, OwnedSemaphorePermit};

use super::ConnError;

const OUTBOUND_BYTES: usize = 16 * 1024 * 1024;
const OUTBOUND_PACKETS: usize = 2048;
const INBOUND_BUDGET: usize = 4 * 1024 * 1024;
const MIN_PACKET_CHARGE: usize = INBOUND_BUDGET / 256;

#[derive(Default)]
struct Pending {
    packets: VecDeque<Bytes>,
    bytes: usize,
    sender_closed: bool,
    receiver_closed: bool,
    overflowed: bool,
}

impl Pending {
    fn pop(&mut self) -> Result<Option<Bytes>, ConnError> {
        if self.overflowed {
            return Err(ConnError::OutboundFull);
        }
        let body = self.packets.pop_front();
        if let Some(body) = &body {
            self.bytes -= body.len();
        }
        Ok(body)
    }
}

#[derive(Default)]
struct Queue {
    outbound: Mutex<Pending>,
    wake_writer: Notify,
    inbound_cost: AtomicUsize,
}

pub(crate) struct Outbound {
    queue: Arc<Queue>,
    /// A join occupies a pending slot until the game accepts it.
    pub(super) pending: Option<OwnedSemaphorePermit>,
}

pub(crate) struct OutboundReceiver(Arc<Queue>);

pub(crate) fn play_channel() -> (Outbound, OutboundReceiver) {
    let queue = Arc::new(Queue::default());
    (
        Outbound {
            queue: queue.clone(),
            pending: None,
        },
        OutboundReceiver(queue),
    )
}

impl Outbound {
    pub(crate) fn send(&self, body: Bytes) {
        {
            let mut out = self.queue.outbound.lock().unwrap();
            if out.receiver_closed || out.overflowed {
                return;
            }
            if out.bytes.saturating_add(body.len()) > OUTBOUND_BYTES
                || out.packets.len() == OUTBOUND_PACKETS
            {
                out.overflowed = true;
            } else {
                out.bytes += body.len();
                out.packets.push_back(body);
            }
        }
        self.queue.wake_writer.notify_one();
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
    pub(super) fn pop(&self) -> Result<Option<Bytes>, ConnError> {
        self.0.outbound.lock().unwrap().pop()
    }

    #[cfg(test)]
    pub(crate) fn try_recv(&mut self) -> Result<Bytes, ()> {
        self.pop().ok().flatten().ok_or(())
    }

    pub(super) async fn recv(&self) -> Result<Option<Bytes>, ConnError> {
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
            }
            self.0.wake_writer.notified().await;
        }
    }

    pub(super) fn admit_packet(&self, body_len: usize) -> Result<InboundPermit, ConnError> {
        // Charge for decoded values as well as the event. A large packet can
        // take the entire budget, but cannot queue behind any other packets.
        let cost = (body_len * 32).clamp(MIN_PACKET_CHARGE, INBOUND_BUDGET);
        self.0
            .inbound_cost
            .try_update(Relaxed, Relaxed, |used| {
                (used + cost <= INBOUND_BUDGET).then_some(used + cost)
            })
            .map_err(|_| ConnError::InboundFull)?;
        Ok(InboundPermit {
            queue: self.0.clone(),
            cost,
        })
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_writer_sees_overflow_instead_of_a_silently_dropped_packet() {
        let (send, receive) = play_channel();
        let body = Bytes::from_static(b"update");
        for _ in 0..OUTBOUND_PACKETS {
            send.send(body.clone());
        }
        send.send(body);
        assert!(matches!(receive.recv().await, Err(ConnError::OutboundFull)));
    }

    #[test]
    fn handling_an_event_releases_its_inbound_budget() {
        let (_, receive) = play_channel();
        let permit = receive.admit_packet(INBOUND_BUDGET).unwrap();
        assert!(matches!(
            receive.admit_packet(1),
            Err(ConnError::InboundFull)
        ));
        drop(permit);
        assert!(receive.admit_packet(1).is_ok());
    }
}
