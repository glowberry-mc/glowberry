use std::collections::BTreeMap;

use bytes::{BufMut, BytesMut};
use patinamc_data::packets::play::{clientbound, serverbound};

use crate::{
    Clientbound, DecodeError, Reader, Text, WriteExt,
    item::{HashedStack, ItemStack, StackCodec, read_len},
    packets::split_id,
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

/// `open_screen`: opens a container menu on the client.
pub struct OpenScreen<'a> {
    pub container_id: i32,
    /// Network id in the `minecraft:menu` registry.
    pub menu_type: i32,
    pub title: &'a Text,
}

impl Clientbound for OpenScreen<'_> {
    const ID: i32 = clientbound::OPEN_SCREEN;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.container_id);
        out.put_varint(self.menu_type);
        self.title.to_nbt().write_network(out);
    }
}

/// `container_set_data`: updates one numeric property of an open container
/// (such as furnace burn time or enchanting levels).
#[derive(Clone, Copy, Debug)]
pub struct ContainerSetData {
    pub container_id: i32,
    pub id: i16,
    pub value: i16,
}

impl Clientbound for ContainerSetData {
    const ID: i32 = clientbound::CONTAINER_SET_DATA;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.container_id);
        out.put_i16(self.id);
        out.put_i16(self.value);
    }
}

/// `container_close` in both directions: closes an open container menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContainerClose(pub i32);

impl ContainerClose {
    /// Decodes the payload of a serverbound `container_close` packet.
    pub fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self(r.varint()?))
    }

    /// Decodes a full serverbound `container_close` packet body (id and payload).
    pub fn decode_serverbound(body: &[u8]) -> Result<Self, DecodeError> {
        let (id, mut r) = split_id(body)?;
        if id != serverbound::CONTAINER_CLOSE {
            return Err(DecodeError::Invalid("not a container_close packet"));
        }
        Self::read(&mut r)
    }
}

impl Clientbound for ContainerClose {
    const ID: i32 = clientbound::CONTAINER_CLOSE;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0);
    }
}

/// `update_recipes`: property sets and stonecutter recipes sent on join.
/// Sent empty so the client initialises its recipe state cleanly.
pub struct UpdateRecipes;

impl Clientbound for UpdateRecipes {
    const ID: i32 = clientbound::UPDATE_RECIPES;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(0); // item sets
        out.put_varint(0); // stonecutter recipes
    }
}

/// `recipe_book_settings`: open/filtering flags for the four recipe book tabs
/// (crafting, furnace, blast furnace, smoker).
pub struct RecipeBookSettings;

impl Clientbound for RecipeBookSettings {
    const ID: i32 = clientbound::RECIPE_BOOK_SETTINGS;

    fn write(&self, out: &mut BytesMut) {
        for _ in 0..8 {
            out.put_bool(false);
        }
    }
}

/// `recipe_book_add`: initial empty recipe book sync with `replace = true`.
pub struct RecipeBookAdd;

impl Clientbound for RecipeBookAdd {
    const ID: i32 = clientbound::RECIPE_BOOK_ADD;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(0); // entries
        out.put_bool(true); // replace
    }
}
