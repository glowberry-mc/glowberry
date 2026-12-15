use std::collections::BTreeMap;

use bytes::{BufMut, BytesMut};
use glowberry_data::{
    packets::play::{clientbound, serverbound},
    recipe_book::BookDisplay,
};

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

pub struct MountScreenOpen {
    pub container_id: i32,
    pub columns: u8,
    pub entity_id: i32,
}
impl Clientbound for MountScreenOpen {
    const ID: i32 = clientbound::MOUNT_SCREEN_OPEN;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.container_id);
        out.put_varint(self.columns.into());
        out.put_i32(self.entity_id);
    }
}

/// A map update can replace the decorations, a rectangle of pixels, or both.
pub struct MapItemData<'a> {
    pub id: i32,
    pub scale: i8,
    pub locked: bool,
    pub decorations: Option<&'a [MapDecoration]>,
    pub patch: Option<MapPatch<'a>>,
}

pub struct MapPatch<'a> {
    pub pixels: &'a [u8; 128 * 128],
    pub min: [u8; 2],
    pub max: [u8; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct MapDecoration {
    pub kind: i32,
    pub x: i8,
    pub z: i8,
    pub rotation: i8,
    pub label: Option<glowberry_nbt::Tag>,
}

impl Clientbound for MapItemData<'_> {
    const ID: i32 = clientbound::MAP_ITEM_DATA;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.id);
        out.put_i8(self.scale);
        out.put_bool(self.locked);
        out.put_bool(self.decorations.is_some());
        if let Some(markers) = self.decorations {
            out.put_varint(markers.len() as i32);
            for marker in markers {
                out.put_varint(marker.kind);
                out.put_i8(marker.x);
                out.put_i8(marker.z);
                out.put_i8(marker.rotation);
                out.put_bool(marker.label.is_some());
                if let Some(label) = &marker.label {
                    label.write_network(out);
                }
            }
        }
        let Some(patch) = &self.patch else {
            out.put_u8(0);
            return;
        };
        let [x, z] = patch.min;
        let width = patch.max[0] - x + 1;
        let height = patch.max[1] - z + 1;
        out.extend_from_slice(&[width, height, x, z]);
        out.put_varint(i32::from(width) * i32::from(height));
        for row in z..=patch.max[1] {
            let start = usize::from(row) * 128 + usize::from(x);
            out.extend_from_slice(&patch.pixels[start..start + usize::from(width)]);
        }
    }
}

/// One trade in `merchant_offers`. Costs are the base prices: the client
/// applies demand and the special price itself.
pub struct MerchantOffer<'a> {
    pub buy: &'a ItemStack,
    /// Empty when the trade has no second cost.
    pub buy_b: &'a ItemStack,
    pub sell: &'a ItemStack,
    pub out_of_stock: bool,
    pub uses: i32,
    pub max_uses: i32,
    pub xp: i32,
    pub special_price: i32,
    pub price_multiplier: f32,
    pub demand: i32,
}

/// `merchant_offers`: the trades shown in an open merchant menu.
pub struct MerchantOffers<'a> {
    pub container_id: i32,
    pub offers: &'a [MerchantOffer<'a>],
    pub level: i32,
    pub xp: i32,
    pub show_progress: bool,
    pub can_restock: bool,
}

fn write_cost(stack: &ItemStack, out: &mut BytesMut) {
    out.put_varint(i32::from(stack.item().0));
    out.put_varint(stack.count());
    crate::item::ComponentPatch::encode_exact(stack.patch().map(|patch| &**patch), out);
}

impl Clientbound for MerchantOffers<'_> {
    const ID: i32 = clientbound::MERCHANT_OFFERS;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.container_id);
        out.put_varint(self.offers.len() as i32);
        for offer in self.offers {
            write_cost(offer.buy, out);
            offer.sell.encode_optional(out, StackCodec::Trusted);
            out.put_u8(u8::from(!offer.buy_b.is_empty()));
            if !offer.buy_b.is_empty() {
                write_cost(offer.buy_b, out);
            }
            out.put_u8(u8::from(offer.out_of_stock));
            out.put_i32(offer.uses);
            out.put_i32(offer.max_uses);
            out.put_i32(offer.xp);
            out.put_i32(offer.special_price);
            out.put_f32(offer.price_multiplier);
            out.put_i32(offer.demand);
        }
        out.put_varint(self.level);
        out.put_varint(self.xp);
        out.put_u8(u8::from(self.show_progress));
        out.put_u8(u8::from(self.can_restock));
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
        let packet = Self::read(&mut r)?;
        r.finish()?;
        Ok(packet)
    }
}

impl Clientbound for ContainerClose {
    const ID: i32 = clientbound::CONTAINER_CLOSE;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0);
    }
}

/// `update_recipes`: property sets and stonecutter recipes sent on join.
pub struct UpdateRecipes;

impl Clientbound for UpdateRecipes {
    const ID: i32 = clientbound::UPDATE_RECIPES;

    fn write(&self, out: &mut BytesMut) {
        out.extend_from_slice(glowberry_data::recipes::workstation_update());
    }
}

/// The four recipe books in wire order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipeBookKind {
    Crafting,
    Furnace,
    BlastFurnace,
    Smoker,
}

impl RecipeBookKind {
    pub const ALL: [Self; 4] = [
        Self::Crafting,
        Self::Furnace,
        Self::BlastFurnace,
        Self::Smoker,
    ];

    fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        usize::try_from(r.varint()?)
            .ok()
            .and_then(|i| Self::ALL.get(i).copied())
            .ok_or(DecodeError::Invalid("recipe book type"))
    }
}

/// Whether each recipe book is open and filtering to what can be made: two
/// bits per book, open then filtering, in [`RecipeBookKind`] order. Sent as
/// `recipe_book_settings`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecipeBookSettings(pub u8);

impl RecipeBookSettings {
    pub fn open(self, book: RecipeBookKind) -> bool {
        self.0 & (1 << (book as u8 * 2)) != 0
    }

    pub fn filtering(self, book: RecipeBookKind) -> bool {
        self.0 & (2 << (book as u8 * 2)) != 0
    }

    pub fn set(&mut self, book: RecipeBookKind, open: bool, filtering: bool) {
        let shift = book as u8 * 2;
        self.0 = self.0 & !(3 << shift) | (u8::from(open) | u8::from(filtering) << 1) << shift;
    }
}

impl Clientbound for RecipeBookSettings {
    const ID: i32 = clientbound::RECIPE_BOOK_SETTINGS;

    fn write(&self, out: &mut BytesMut) {
        for book in RecipeBookKind::ALL {
            out.put_bool(self.open(book));
            out.put_bool(self.filtering(book));
        }
    }
}

/// `recipe_book_add` flag: show a toast for this entry.
pub const BOOK_NOTIFY: u8 = 1;
/// `recipe_book_add` flag: highlight the entry as new in the book.
pub const BOOK_HIGHLIGHT: u8 = 2;

/// `recipe_book_add`: display ids with their flags. The entries are copied
/// from the encoded book. `replace` clears the client's book first, as the
/// join sync does.
pub struct RecipeBookAdd<'a> {
    pub entries: &'a [(u16, u8)],
    pub replace: bool,
}

impl Clientbound for RecipeBookAdd<'_> {
    const ID: i32 = clientbound::RECIPE_BOOK_ADD;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entries.len() as i32);
        for &(display, flags) in self.entries {
            let display = BookDisplay::get(i32::from(display)).expect("a display id in the book");
            out.put_slice(display.entry());
            out.put_u8(flags);
        }
        out.put_bool(self.replace);
    }
}

/// `recipe_book_remove`: display ids to take out of the client's book.
pub struct RecipeBookRemove<'a>(pub &'a [u16]);

impl Clientbound for RecipeBookRemove<'_> {
    const ID: i32 = clientbound::RECIPE_BOOK_REMOVE;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0.len() as i32);
        for &display in self.0 {
            out.put_varint(i32::from(display));
        }
    }
}

/// `place_ghost_recipe`: shows a recipe's missing ingredients in the grid.
pub struct PlaceGhostRecipe {
    pub container_id: i32,
    pub display: &'static BookDisplay,
}

impl Clientbound for PlaceGhostRecipe {
    const ID: i32 = clientbound::PLACE_GHOST_RECIPE;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.container_id);
        out.put_slice(self.display.display());
    }
}

/// `place_recipe`: the player clicked a recipe in their book.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaceRecipe {
    pub container_id: i32,
    pub display: i32,
    /// Shift was held: fill the grid for as many crafts as possible.
    pub use_max_items: bool,
}

impl PlaceRecipe {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            container_id: r.varint()?,
            display: r.varint()?,
            use_max_items: r.bool()?,
        })
    }
}

/// `recipe_book_change_settings`: the player opened, closed or filtered a book.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecipeBookChangeSettings {
    pub book: RecipeBookKind,
    pub open: bool,
    pub filtering: bool,
}

impl RecipeBookChangeSettings {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            book: RecipeBookKind::read(r)?,
            open: r.bool()?,
            filtering: r.bool()?,
        })
    }
}
