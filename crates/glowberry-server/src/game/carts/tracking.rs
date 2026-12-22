use super::*;

pub(super) const UPDATE_INTERVAL: u32 = 3;

fn metadata(cart: &Cart) -> Bytes {
    let name = cart
        .data()
        .and_then(|n| n.get("CustomName"))
        .cloned()
        .map(glowberry_protocol::Text::from_nbt);
    let mut values = SmallVec::<[_; 6]>::new();
    if let Some(name) = &name {
        values.push((
            play::ENTITY_CUSTOM_NAME,
            EntityData::OptionalText(Some(name)),
        ));
        let visible = cart
            .data()
            .and_then(|n| n.bool("CustomNameVisible"))
            .unwrap_or(false);
        values.push((play::ENTITY_CUSTOM_NAME_VISIBLE, EntityData::Bool(visible)));
    }
    values.push((8, EntityData::VarInt(i32::from(cart.hurt_ticks))));
    values.push((
        9,
        EntityData::VarInt(if cart.hurt_reversed { -1 } else { 1 }),
    ));
    values.push((10, EntityData::Float(cart.hurt)));
    match cart.kind {
        Kind::Furnace => values.push((13, EntityData::Bool(cart.fuel > 0))),
        Kind::Command => values.push((
            13,
            EntityData::String(cart.data().and_then(|n| n.str("Command")).unwrap_or("")),
        )),
        _ => {}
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
    if cart.fuel > 0
        || cart.kind == Kind::Command
        || cart.hurt_ticks > 0
        || cart.data().is_some_and(|n| n.contains("CustomName"))
    {
        out.push(metadata(cart));
    }
    if cart.fuse >= 0 {
        out.push(encode(&play::EntityEvent {
            entity_id: cart.id,
            event: 10,
        }));
    }
    out
}

impl Game {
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
        let impulse = std::mem::take(&mut cart.sync.impulse);
        if !impulse && !cart.sync.dirty && cart.age % UPDATE_INTERVAL != 1 {
            return;
        }
        let mut out = SmallVec::<[Bytes; 4]>::new();
        let refresh = cart.age % 60 == 1;
        let changed = std::mem::take(&mut cart.sync.dirty);
        if changed && improved {
            out.push(metadata(cart));
        }
        let sync = &mut cart.sync;
        if improved {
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
            let turned = cart.rotation.map(play::pack_angle) != sync.rotation.map(play::pack_angle);
            let update = if refresh || cart.pos != sync.base || turned {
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
