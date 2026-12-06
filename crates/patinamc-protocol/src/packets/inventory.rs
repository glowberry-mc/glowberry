use std::collections::BTreeMap;

use bytes::{BufMut, BytesMut};
use patinamc_data::packets::play::clientbound;

use crate::{
    Clientbound, DecodeError, Reader, WriteExt,
    item::{HashedStack, ItemStack, StackCodec, read_len},
};

#[derive(Debug)]
pub struct SetCreativeModeSlot {
    pub slot: i16,
    pub item: ItemStack,
}

impl SetCreativeModeSlot {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            slot: r.u16()? as i16,
            item: ItemStack::decode_optional(r, StackCodec::Untrusted)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerInput {
    Pickup,
    QuickMove,
    Swap,
    Clone,
    Throw,
    QuickCraft,
    PickupAll,
}

impl ContainerInput {
    fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.varint()? {
            1 => Self::QuickMove,
            2 => Self::Swap,
            3 => Self::Clone,
            4 => Self::Throw,
            5 => Self::QuickCraft,
            6 => Self::PickupAll,
            _ => Self::Pickup,
        })
    }
}

#[derive(Debug)]
pub struct ContainerClick {
    pub container_id: i32,
    pub state_id: i32,
    pub slot: i16,
    pub button: i8,
    pub input: ContainerInput,
    pub changed_slots: BTreeMap<i16, HashedStack>,
    pub carried_item: HashedStack,
}

impl ContainerClick {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let container_id = r.varint()?;
        let state_id = r.varint()?;
        let slot = r.u16()? as i16;
        let button = r.u8()? as i8;
        let input = ContainerInput::read(r)?;
        let count = read_len(r, 128)?;
        let mut changed_slots = BTreeMap::new();
        for _ in 0..count {
            changed_slots.insert(r.u16()? as i16, HashedStack::decode(r)?);
        }
        let carried_item = HashedStack::decode(r)?;
        Ok(Self {
            container_id,
            state_id,
            slot,
            button,
            input,
            changed_slots,
            carried_item,
        })
    }
}

pub struct ContainerSetSlot<'a> {
    pub container_id: i32,
    pub state_id: i32,
    pub slot: i16,
    pub item: &'a ItemStack,
}

impl Clientbound for ContainerSetSlot<'_> {
    const ID: i32 = clientbound::CONTAINER_SET_SLOT;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.container_id);
        out.put_varint(self.state_id);
        out.put_i16(self.slot);
        self.item.encode_optional(out, StackCodec::Trusted);
    }
}

pub struct ContainerSetContent<'a> {
    pub container_id: i32,
    pub state_id: i32,
    pub items: &'a [ItemStack],
    pub carried_item: &'a ItemStack,
}

impl Clientbound for ContainerSetContent<'_> {
    const ID: i32 = clientbound::CONTAINER_SET_CONTENT;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.container_id);
        out.put_varint(self.state_id);
        out.put_varint(self.items.len() as i32);
        for item in self.items {
            item.encode_optional(out, StackCodec::Trusted);
        }
        self.carried_item.encode_optional(out, StackCodec::Trusted);
    }
}

/// `set_held_slot`: selects a hotbar slot on the client, 0 to 8.
pub struct SetHeldSlot(pub i32);

impl Clientbound for SetHeldSlot {
    const ID: i32 = clientbound::SET_HELD_SLOT;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0);
    }
}

/// `set_cursor_item`: the stack the player holds on the cursor in a menu.
pub struct SetCursorItem<'a>(pub &'a ItemStack);

impl Clientbound for SetCursorItem<'_> {
    const ID: i32 = clientbound::SET_CURSOR_ITEM;

    fn write(&self, out: &mut BytesMut) {
        self.0.encode_optional(out, StackCodec::Trusted);
    }
}
