use super::*;

pub(super) const UPDATE_INTERVAL: u32 = 3;

fn metadata(cart: &Cart) -> Bytes {
    let mut values = SmallVec::<[_; 4]>::new();
    values.push((8, EntityData::VarInt(i32::from(cart.hurt_ticks))));
    values.push((
        9,
        EntityData::VarInt(if cart.hurt_reversed { -1 } else { 1 }),
    ));
    values.push((10, EntityData::Float(cart.hurt)));
    if cart.kind == Kind::Furnace {
        values.push((13, EntityData::Bool(cart.fuel > 0)));
    }
    encode(&play::SetEntityData {
        entity_id: cart.id,
        values: &values,
    })
}

pub(in crate::game) fn pairing(cart: &Cart) -> SmallVec<[Bytes; 3]> {
    let mut out = SmallVec::new();
    out.push(encode(&play::AddEntity {
        entity_id: cart.id,
        uuid: Uuid::from_u128(cart.uuid),
        kind: i32::from(EntityTypeId::from_name(cart.kind.name()).unwrap().0),
        position: cart.sync.base,
        velocity: cart.sync.velocity,
        yaw: cart.sync.rotation[0],
        pitch: cart.sync.rotation[1],
        head_yaw: 0.,
        data: 0,
    }));
    if cart.fuel > 0 || cart.hurt_ticks > 0 || cart.data().is_some_and(|n| n.contains("CustomName"))
    {
        out.push(metadata(cart));
    }
    if cart.fuse >= 0 {
        out.push(encode(&play::EntityEvent {
            entity_id: cart.id,
            event: super::PRIMED,
        }));
    }
    out
}

/// A command cart's command and what it last said, which the editor reads.
/// Vanilla sends them to everyone. Here only those who may edit them get
/// them, so nobody else can read a command.
pub(in crate::game) fn orders(cart: &Cart) -> Option<Bytes> {
    if cart.kind != Kind::Command {
        return None;
    }
    let orders = cart.data().map(Orders::read).unwrap_or_default();
    let output = orders.output.map_or_else(Text::default, Text::from_nbt);
    Some(encode(&play::SetEntityData {
        entity_id: cart.id,
        values: &[
            (13, EntityData::String(&orders.command)),
            (14, EntityData::Text(&output)),
        ],
    }))
}

impl Game {
    /// Sends a command cart's orders to the operators who see it.
    pub(super) fn show_orders(&self, slot: Slot) {
        let cart = self.entities.cart(slot);
        let mut viewers = self
            .players
            .iter()
            .filter(|p| p.tracking.contains(&cart.id))
            .filter(|p| self.commands.permission(&self.shared, p.uuid) >= 2)
            .peekable();
        if viewers.peek().is_some()
            && let Some(body) = orders(cart)
        {
            for viewer in viewers {
                viewer.send_bytes(body.clone());
            }
        }
    }

    pub(in crate::game) fn sync_cart(&mut self, slot: Slot, has_viewers: bool) {
        let improved = self.world.cart_speed_limit().is_some();
        let cart = self.entities.cart_mut(slot);
        let id = cart.id;
        if !has_viewers || cart.removed {
            cart.sync.base = cart.pos;
            cart.sync.velocity = cart.velocity;
            cart.sync.rotation = cart.rotation;
            cart.steps.clear();
            cart.sync.dirty = false;
            cart.sync.impulse = false;
            return;
        }
        // The client follows the seat. Never replay a passenger's path after dismount.
        let riding = cart.vehicle != 0;
        if riding {
            cart.steps.clear();
            cart.sync.base = cart.pos;
            cart.sync.velocity = cart.velocity;
        }
        let impulse = std::mem::take(&mut cart.sync.impulse);
        if cart.snare != crate::entity::physics::Snare::Powder
            && !impulse
            && !cart.sync.dirty
            && cart.age % UPDATE_INTERVAL != 1
        {
            return;
        }
        let mut out = SmallVec::<[Bytes; 4]>::new();
        let refresh = cart.age % 60 == 1;
        let changed = std::mem::take(&mut cart.sync.dirty);
        if changed && improved {
            out.push(metadata(cart));
        }
        let sync = &mut cart.sync;
        if improved && !riding {
            if cart.steps.is_empty() && (refresh || impulse) {
                cart.steps.push(play::CartStep {
                    position: cart.pos,
                    velocity: cart.velocity,
                    rotation: cart.rotation,
                    weight: 1.,
                });
            }
            if !cart.steps.is_empty() {
                out.push(encode(&play::MoveMinecart {
                    entity_id: id,
                    steps: &cart.steps,
                }));
                cart.steps.clear();
            }
            sync.base = cart.pos;
            sync.velocity = cart.velocity;
            sync.rotation = cart.rotation;
        } else {
            use super::super::riding::PositionUpdate;
            let update = if !riding && cart.on_ground != sync.on_ground {
                PositionUpdate::Absolute
            } else if !riding && (refresh || super::super::items::moved(sync.base, cart.pos)) {
                PositionUpdate::Relative
            } else {
                PositionUpdate::Skip
            };
            out = sync.movement(
                id,
                cart.pos,
                cart.velocity,
                cart.rotation,
                cart.on_ground,
                update,
            );
        }
        if changed && !improved {
            out.push(metadata(cart));
        }
        if changed && cart.hurt_ticks == 10 {
            out.push(encode(&play::SetEntityMotion {
                entity_id: id,
                velocity: cart.velocity,
            }));
        }
        for packet in out {
            self.broadcast_entity(id, packet);
        }
    }
}
