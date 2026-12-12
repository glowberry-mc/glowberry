//! Only the play queues are needed without a socket listener.
#[path = "queue.rs"]
mod queue;

pub(crate) use queue::{
    InboundPermit, Outbound, OutboundReceiver, is_valid_name, offline_uuid, play_channel,
};

pub(super) struct PendingConnection;
