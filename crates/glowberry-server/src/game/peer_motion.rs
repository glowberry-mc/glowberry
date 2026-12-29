//! One movement stream per watched player. A new observer spawns at the
//! stream's base before receiving the same step as existing observers.
use bytes::Bytes;
use glowberry_protocol::{encode, packets::play};

use super::{Player, items};

pub(super) struct Stream {
    base: [f64; 3],
    velocity: [f32; 3],
    previous_yaw: f32,
    samples: u16,
    angles: [u8; 2],
    head: u8,
    /// A mounted player has no independent position to interpolate.
    ground: Option<bool>,
    pub(super) reported_ground: Option<bool>,
    flags: u8,
}

const TELEPORT: u8 = 1;
const URGENT: u8 = 2;
const SHORT_STEP: u8 = 4;
const IMPULSE: u8 = 8;
const JUMP: u8 = 16;

impl Stream {
    pub(super) fn teleport(&mut self) {
        self.flags |= TELEPORT;
    }

    /// Where a new observer spawns the player. A pending teleport corrects
    /// everybody, so there is no need to show the old place first.
    pub(super) fn spawn_position(&self, position: [f64; 3]) -> [f64; 3] {
        if self.flags & TELEPORT != 0 {
            position
        } else {
            self.base
        }
    }

    pub(super) fn metadata_changed(&mut self) {
        self.flags |= URGENT;
    }

    fn velocity(&mut self, velocity: [f32; 3]) {
        if velocity != self.velocity {
            self.velocity = velocity;
            self.flags |= IMPULSE;
        }
    }
}

fn delta(from: [f64; 3], to: [f64; 3]) -> Option<[i16; 3]> {
    // Round the endpoints independently. Negative half units round up too.
    let fixed = |x: f64| (x * 4096. + 0.5).floor() as i64;
    let mut step = [0; 3];
    for i in 0..3 {
        step[i] = i16::try_from(fixed(to[i]) - fixed(from[i])).ok()?;
    }
    Some(step)
}

impl Player {
    /// Pairing and hurt updates use the speed captured before movement drag.
    pub(super) fn tracked_velocity(&self) -> [f64; 3] {
        self.stream
            .as_ref()
            .map_or(self.motion.velocity, |s| s.velocity)
            .map(f64::from)
    }

    pub(super) fn start_stream(&mut self) {
        let angles = [self.yaw, self.pitch].map(play::pack_angle);
        self.stream = Some(Stream {
            base: self.position,
            velocity: self.motion.velocity,
            previous_yaw: self.yaw,
            samples: 0,
            angles,
            head: angles[0],
            ground: (self.controls.vehicle == 0).then_some(self.on_ground),
            reported_ground: None,
            flags: 0,
        });
        self.moved = false;
    }

    /// Capture launches before drag changes their speed.
    pub(super) fn peer_impulse(&mut self, jump: bool) {
        if let Some(stream) = &mut self.stream {
            stream.flags |= URGENT;
            if jump {
                stream.flags |= JUMP;
            }
            stream.velocity(self.motion.velocity().map(|v| v as f32));
        }
    }

    pub(super) fn peer_updates(&mut self) -> [Option<Bytes>; 3] {
        let mut packets = [None, None, None];
        let gliding = self.gliding();
        let Some(stream) = &mut self.stream else {
            return packets;
        };
        let head_yaw = std::mem::replace(&mut stream.previous_yaw, self.yaw);
        let on_ground =
            stream.reported_ground.take().unwrap_or(self.on_ground) && stream.flags & TELEPORT == 0;
        let regular = self.age.is_multiple_of(2);
        if !regular && stream.flags & URGENT == 0 {
            return packets;
        }
        if gliding && stream.flags & IMPULSE == 0 {
            stream.velocity(self.motion.velocity().map(|v| v as f32));
        }
        // An extra update splits the normal two-tick step in half.
        let flags = std::mem::replace(&mut stream.flags, if regular { 0 } else { SHORT_STEP });
        let ticks = if !regular || flags & SHORT_STEP != 0 {
            1
        } else {
            2
        };
        let entity_id = self.entity_id;
        let mounted = self.controls.vehicle != 0;
        let start_immediately = flags & JUMP != 0;
        if flags & IMPULSE != 0 && !mounted {
            packets[0] = Some(encode(&play::SetEntityMotion {
                entity_id,
                velocity: stream.velocity.map(f64::from),
            }));
        }
        let [yaw, pitch] = [self.yaw, self.pitch];
        let angles = [yaw, pitch].map(play::pack_angle);
        let turn = angles != stream.angles;
        let head = play::pack_angle(head_yaw);

        if mounted {
            stream.ground = None;
            stream.base = self.position;
        } else {
            stream.samples = stream.samples.saturating_add(1);
            let absolute = flags & TELEPORT != 0 || stream.ground != Some(on_ground);
            // Keep the periodic sample for slow drift, but omit idle heartbeats.
            if absolute
                || self.moved
                    && stream.base != self.position
                    && (items::moved(stream.base, self.position)
                        || self.age.is_multiple_of(60)
                        || stream.samples > 400)
            {
                let position = self.position;
                let relative =
                    delta(stream.base, position).filter(|_| !absolute && stream.samples <= 400);
                packets[1] = Some(if let Some(position) = relative {
                    let delta = play::PositionDelta::Stepped {
                        first: play::PositionStep { position, ticks },
                        rest: &[],
                        start_immediately,
                    };
                    if turn {
                        encode(&play::MoveEntityPosRot {
                            entity_id,
                            delta,
                            yaw,
                            pitch,
                            on_ground,
                        })
                    } else {
                        encode(&play::MoveEntityPos {
                            entity_id,
                            delta,
                            on_ground,
                        })
                    }
                } else {
                    stream.samples = 0;
                    encode(&play::EntityPositionSync {
                        entity_id,
                        path: play::PositionPath::Stepped {
                            first: play::PositionStep { position, ticks },
                            rest: &[],
                            start_immediately,
                        },
                        yaw,
                        pitch,
                        head_yaw,
                        on_ground,
                    })
                });
                stream.base = position;
                stream.ground = Some(on_ground);
            }
        }
        self.moved = !mounted && stream.base != self.position;
        if turn && packets[1].is_none() {
            packets[1] = Some(encode(&play::MoveEntityRot {
                entity_id,
                yaw,
                pitch,
                on_ground,
            }));
        }
        stream.angles = angles;
        if head != stream.head {
            packets[2] = Some(encode(&play::RotateHead {
                entity_id,
                head_yaw,
            }));
            stream.head = head;
        }
        packets
    }
}
