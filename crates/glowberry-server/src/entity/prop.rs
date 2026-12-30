//! Displays, interactions, markers and standalone leash knots share a pool.
//! Anything they are rarely given is boxed or kept as the NBT it came in.
use std::sync::Arc;

use bytes::Bytes;
use glowberry_data::{Aabb, BlockState, block};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::play::{self, EntityData},
    text::Text,
};
use smallvec::SmallVec;

pub mod transform;

pub use transform::Transform;

pub const NAMES: [&str; 7] = [
    "minecraft:block_display",
    "minecraft:item_display",
    "minecraft:text_display",
    "minecraft:interaction",
    "minecraft:marker",
    "minecraft:leash_knot",
    "minecraft:lightning_bolt",
];

/// What vanilla saves for any entity.
const SHARED: [&str; 21] = [
    "id",
    "UUID",
    "Pos",
    "Motion",
    "Rotation",
    "OnGround",
    "fall_distance",
    "Fire",
    "Air",
    "Invulnerable",
    "PortalCooldown",
    "NoGravity",
    "Silent",
    "Glowing",
    "HasVisualFire",
    "TicksFrozen",
    "Tags",
    "data",
    "CustomName",
    "CustomNameVisible",
    "Passengers",
];

/// What it has besides for any display.
const DRAWN: [&str; 12] = [
    "transformation",
    "start_interpolation",
    "interpolation_duration",
    "teleport_duration",
    "billboard",
    "glow_color_override",
    "view_range",
    "shadow_radius",
    "shadow_strength",
    "width",
    "height",
    "brightness",
];

/// And for each of [`NAMES`] alone.
const OWN: [&[&str]; 7] = [
    &["block_state"],
    &["item", "item_display"],
    &[
        "text",
        "line_width",
        "background",
        "text_opacity",
        "shadow",
        "see_through",
        "default_background",
        "alignment",
    ],
    &["width", "height", "response", "attack", "interaction"],
    &[],
    &["block_pos"],
    &[],
];

fn known(kind: usize, key: &str) -> bool {
    SHARED.contains(&key) || kind < 3 && DRAWN.contains(&key) || OWN[kind].contains(&key)
}

/// Takes what vanilla would not keep out of data a command wrote: fields it
/// doesn't know, and parts of a block that fit nothing. Whatever is still as
/// it was in `kept` came with the save and stays.
pub fn forget(name: &str, nbt: &mut Compound, kept: Option<&Compound>) {
    let Some(kind) = NAMES.iter().position(|kind| *kind == name) else {
        return;
    };
    let stays = |key: &str, value: &Tag| kept.is_some_and(|kept| kept.get(key) == Some(value));
    let unknown: Vec<_> = nbt
        .iter()
        .filter(|&(key, value)| !known(kind, key) && !stays(key, value))
        .map(|(key, _)| key.to_owned())
        .collect();
    for key in unknown {
        nbt.remove(&key);
    }
    let Some(tag) = nbt
        .get("block_state")
        .filter(|tag| !stays("block_state", tag))
    else {
        return;
    };
    match read_block(tag) {
        Ok((state, false)) => {
            nbt.insert("block_state", crate::world::block_entry(state).into_tag());
        }
        Err(false) => drop(nbt.remove("block_state")),
        _ => {}
    }
}

/// The names of `billboard`, in network order.
pub const BILLBOARDS: [&str; 4] = ["fixed", "vertical", "horizontal", "center"];
/// The names of `item_display`, in network order.
pub const CONTEXTS: [&str; 10] = [
    "none",
    "thirdperson_lefthand",
    "thirdperson_righthand",
    "firstperson_lefthand",
    "firstperson_righthand",
    "head",
    "gui",
    "ground",
    "fixed",
    "on_shelf",
];

/// How a display is drawn. Most of them set only a part of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub transform: Transform,
    /// Ticks from now until the client starts moving between transformations.
    /// Never saved.
    pub start: i32,
    pub interpolation: i32,
    pub glow: i32,
    pub view_range: f32,
    pub shadow_radius: f32,
    pub shadow_strength: f32,
    /// The box a client culls it by, not one anything can touch.
    pub width: f32,
    pub height: f32,
    /// Sky and block light.
    pub brightness: Option<[u8; 2]>,
    pub teleport: u8,
    pub billboard: u8,
}

impl Look {
    pub const DEFAULT: Self = Self {
        transform: Transform::IDENTITY,
        start: 0,
        interpolation: 0,
        glow: -1,
        view_range: 1.0,
        shadow_radius: 0.0,
        shadow_strength: 1.0,
        width: 0.0,
        height: 0.0,
        brightness: None,
        teleport: 0,
        billboard: 0,
    };
}

impl Look {
    fn metadata<'a>(&self, put: &mut impl FnMut(u8, EntityData<'a>, bool)) {
        let (plain, at, still) = (Self::DEFAULT, &self.transform, &Self::DEFAULT.transform);
        let brightness = |look: &Self| {
            look.brightness.map_or(-1, |[sky, block]| {
                i32::from(block) << 4 | i32::from(sky) << 20
            })
        };
        let mut int = |slot, n: i32, plain| put(slot, EntityData::VarInt(n), n == plain);
        int(play::DISPLAY_START, self.start, plain.start);
        int(
            play::DISPLAY_INTERPOLATION,
            self.interpolation,
            plain.interpolation,
        );
        int(play::DISPLAY_TELEPORT, self.teleport.into(), 0);
        for (slot, n, plain) in [
            (play::DISPLAY_TRANSLATION, at.translation, still.translation),
            (play::DISPLAY_SCALE, at.scale, still.scale),
        ] {
            put(slot, EntityData::Vector(n), n == plain);
        }
        for (slot, n, plain) in [
            (play::DISPLAY_LEFT_ROTATION, at.left, still.left),
            (play::DISPLAY_RIGHT_ROTATION, at.right, still.right),
        ] {
            put(slot, EntityData::Quaternion(n), n == plain);
        }
        put(
            play::DISPLAY_BILLBOARD,
            EntityData::Byte(self.billboard),
            self.billboard == 0,
        );
        let light = brightness(self);
        put(
            play::DISPLAY_BRIGHTNESS,
            EntityData::VarInt(light),
            light == -1,
        );
        for (slot, n, plain) in [
            (play::DISPLAY_VIEW_RANGE, self.view_range, plain.view_range),
            (
                play::DISPLAY_SHADOW_RADIUS,
                self.shadow_radius,
                plain.shadow_radius,
            ),
            (
                play::DISPLAY_SHADOW_STRENGTH,
                self.shadow_strength,
                plain.shadow_strength,
            ),
            (play::DISPLAY_WIDTH, self.width, plain.width),
            (play::DISPLAY_HEIGHT, self.height, plain.height),
        ] {
            put(slot, EntityData::Float(n), n == plain);
        }
        put(
            play::DISPLAY_GLOW,
            EntityData::VarInt(self.glow),
            self.glow == -1,
        );
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Words {
    /// Any names, scores and NBT in it have been filled in by now.
    pub text: Tag,
    pub line_width: i32,
    pub background: i32,
    pub opacity: i8,
    /// As clients are sent them.
    pub style: u8,
}

impl Words {
    pub const SHADOW: u8 = 1;
    pub const SEE_THROUGH: u8 = 2;
    pub const DEFAULT_BACKGROUND: u8 = 4;
    pub const LEFT: u8 = 8;
    pub const RIGHT: u8 = 16;
}

impl Default for Words {
    fn default() -> Self {
        Self {
            text: Tag::string(""),
            line_width: 200,
            background: 0x4000_0000,
            opacity: -1,
            style: 0,
        }
    }
}

/// Who last clicked an interaction, and the game time they did it at.
pub type Click = Option<(u128, i64)>;

#[derive(Clone, Default)]
pub struct Clicks {
    pub hit: Click,
    pub used: Click,
}

#[derive(Clone)]
pub enum Kind {
    Block(BlockState),
    Item {
        stack: ItemStack,
        context: u8,
    },
    Text(Box<Words>),
    Interaction {
        width: f32,
        height: f32,
        response: bool,
        clicks: Option<Box<Clicks>>,
    },
    Marker,
    /// A command target owned by a mob. Never tracked or saved on its own.
    Part {
        /// The client keeps this id even after the part only exists as a seat.
        network_id: i32,
        kind: glowberry_data::EntityTypeId,
        width: f32,
        height: f32,
    },
    Lightning {
        visual: bool,
    },
    // A summoned knot has its own UUID and tags even without any leads.
    Knot {
        age: u8,
    },
}

/// Bits of [`Prop::flags`].
pub mod flag {
    pub const REMOVED: u8 = 1;
    pub const GROUNDED: u8 = 2;
    pub const SENT_GROUNDED: u8 = 4;
    /// It has been riding, so clients need telling where it got off.
    pub const RODE: u8 = 8;
    /// Its saved velocity has changed.
    pub const PUSHED: u8 = 16;
    /// Which tick in three an interaction's moves go out on, from 1.
    pub const PHASE: u8 = 3 << PHASE_SHIFT;
    pub const PHASE_SHIFT: u8 = 5;
}

#[derive(Clone)]
pub struct Prop {
    pub uuid: u128,
    pub pos: [f64; 3],
    /// Whatever it was given that has no field here, as vanilla would save
    /// it, and anything Glowberry can't read, under its own key.
    pub extra: Option<Arc<Compound>>,
    look: Option<Box<Look>>,
    /// Where clients last heard it was, once that isn't where it is.
    sent: Option<Box<[f64; 3]>>,
    pub kind: Kind,
    pub id: i32,
    pub vehicle: i32,
    pub rotation: [f32; 2],
    /// Metadata slots waiting to go out.
    pub dirty: u32,
    pub sent_angles: [u8; 2],
    pub flags: u8,
}

const _: () = assert!(size_of::<Prop>() <= 128);

impl Prop {
    pub fn new(kind: Kind, uuid: u128, pos: [f64; 3]) -> Self {
        // A new display has clients start interpolating once more on its
        // first tick.
        let dirty = match kind {
            Kind::Interaction { .. }
            | Kind::Part { .. }
            | Kind::Marker
            | Kind::Lightning { .. }
            | Kind::Knot { .. } => 0,
            _ => 1 << play::DISPLAY_START,
        };
        Self {
            uuid,
            pos,
            extra: None,
            look: None,
            sent: None,
            kind,
            id: 0,
            vehicle: 0,
            rotation: [0.0; 2],
            dirty,
            sent_angles: [0; 2],
            flags: 0,
        }
    }

    pub fn name(&self) -> &'static str {
        NAMES[match self.kind {
            Kind::Block(_) => 0,
            Kind::Item { .. } => 1,
            Kind::Text(_) => 2,
            Kind::Interaction { .. } => 3,
            Kind::Part { kind, .. } => return kind.name(),
            Kind::Marker => 4,
            Kind::Knot { .. } => 5,
            Kind::Lightning { .. } => 6,
        }]
    }

    pub fn is(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    pub fn set(&mut self, flag: u8, on: bool) {
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }

    pub fn is_part(&self) -> bool {
        matches!(self.kind, Kind::Part { .. })
    }

    /// These can be named in a link, but never have a spawn packet of their own.
    pub fn command_only(&self) -> bool {
        self.is_marker() || self.is_part()
    }

    pub fn is_marker(&self) -> bool {
        matches!(self.kind, Kind::Marker)
    }

    pub fn is_knot(&self) -> bool {
        matches!(self.kind, Kind::Knot { .. })
    }

    pub fn temporary(&self) -> bool {
        matches!(
            self.kind,
            Kind::Knot { .. } | Kind::Lightning { .. } | Kind::Part { .. }
        )
    }

    pub fn carries(&self) -> bool {
        !matches!(
            self.kind,
            Kind::Marker | Kind::Lightning { .. } | Kind::Knot { .. }
        )
    }

    pub fn anchored(&self, pos: [f64; 3]) -> [f64; 3] {
        match self.kind {
            Kind::Knot { .. } => super::riding::knot_position(super::mob::block_at(pos)),
            _ => pos,
        }
    }

    pub fn is_display(&self) -> bool {
        !matches!(
            self.kind,
            Kind::Interaction { .. }
                | Kind::Part { .. }
                | Kind::Marker
                | Kind::Lightning { .. }
                | Kind::Knot { .. }
        )
    }

    /// The stack an item display shows.
    pub fn stack(&self) -> Option<&ItemStack> {
        match &self.kind {
            Kind::Item { stack, .. } => Some(stack),
            _ => None,
        }
    }

    pub fn words_mut(&mut self) -> Option<&mut Words> {
        match &mut self.kind {
            Kind::Text(words) => Some(words),
            _ => None,
        }
    }

    /// Changes what a text display says.
    pub fn say(&mut self, text: Tag) {
        if let Kind::Text(words) = &mut self.kind
            && words.text != text
        {
            words.text = text;
            self.dirty |= 1 << play::DISPLAY_CONTENT;
        }
        if let Some(extra) = &mut self.extra
            && extra.contains("text")
        {
            Arc::make_mut(extra).remove("text");
        }
    }

    /// Keeps a value Glowberry can't use under its own key for the save.
    pub fn keep(&mut self, key: &str, value: Tag) {
        Arc::make_mut(self.extra.get_or_insert_default()).insert(key, value);
    }

    pub fn lose(&mut self, key: &str) {
        if let Some(extra) = &mut self.extra {
            Arc::make_mut(extra).remove(key);
        }
        self.extra.take_if(|extra| extra.is_empty());
    }

    pub fn kept(&self, key: &str) -> Option<&Tag> {
        self.extra.as_ref()?.get(key)
    }

    /// Who last hit and used an interaction.
    pub fn clicks(&self) -> Clicks {
        match &self.kind {
            Kind::Interaction {
                clicks: Some(clicks),
                ..
            } => (**clicks).clone(),
            _ => Clicks::default(),
        }
    }

    pub fn look(&self) -> &Look {
        self.look.as_deref().unwrap_or(&Look::DEFAULT)
    }

    pub fn set_look(&mut self, look: Look) {
        self.look = (look != Look::DEFAULT).then(|| Box::new(look));
    }

    /// Interactions and knots take up room.
    pub fn bounds(&self) -> Aabb {
        let [x, y, z] = self.pos;
        let (half, height) = match self.kind {
            Kind::Knot { .. } => (0.1875, 0.5),
            Kind::Part { width, height, .. } | Kind::Interaction { width, height, .. } => {
                (f64::from(width.abs()) * 0.5, f64::from(height.max(0.0)))
            }
            _ => (0.0, 0.0),
        };
        Aabb {
            min: [x - half, y, z - half],
            max: [x + half, y + height, z + half],
        }
    }

    /// How far up it seats a rider, and what its eyes are a share of. An
    /// interaction never given a size has a box but no height here.
    pub fn tall(&self) -> f64 {
        match self.kind {
            Kind::Part { height, .. } => f64::from(height),
            Kind::Interaction { width, height, .. } if [width, height] != [1.0; 2] => {
                f64::from(height)
            }
            _ => 0.0,
        }
    }

    /// Where a client that doesn't know it yet should be shown it.
    pub fn sent_pos(&self) -> [f64; 3] {
        self.sent.as_deref().copied().unwrap_or(self.pos)
    }

    /// Its position, for something about to move it.
    pub fn pos_mut(&mut self) -> &mut [f64; 3] {
        let pos = self.pos;
        self.sent.get_or_insert_with(|| Box::new(pos));
        &mut self.pos
    }

    /// Clients know where it is, unless that is nowhere.
    pub fn sync_pos(&mut self) {
        if !self.is_lost() {
            self.sent = None;
        }
    }

    /// A command can leave it at a place that is no number. Clients go on
    /// seeing it where they last did.
    pub fn is_lost(&self) -> bool {
        self.pos.iter().any(|n| n.is_nan())
    }

    pub fn has_moved(&self) -> bool {
        self.sent.is_some()
    }

    /// Hands over all the metadata clients have for it, in order, along with
    /// whether each value is what they'd assume.
    pub fn metadata<T>(&self, read: impl FnOnce(&[(u8, EntityData<'_>, bool)]) -> T) -> T {
        let none = Compound::new();
        let extra = self.extra.as_deref().unwrap_or(&none);
        let on = |key| extra.bool(key) == Some(true);
        let name = extra.get("CustomName").cloned().map(Text::from_nbt);
        let text = match &self.kind {
            Kind::Text(words) => Text::from_nbt(words.text.clone()),
            _ => Text::default(),
        };
        let mut values = SmallVec::<[_; 32]>::new();
        let mut put = |slot, value, plain| values.push((slot, value, plain));
        let glowing = on("Glowing");
        let air = extra.int("Air").unwrap_or(300);
        let frozen = extra.int("TicksFrozen").unwrap_or(0);
        put(
            play::ENTITY_SHARED_FLAGS,
            EntityData::Byte(u8::from(glowing) << 6),
            !glowing,
        );
        put(play::ENTITY_AIR_SUPPLY, EntityData::VarInt(air), air == 300);
        put(
            play::ENTITY_CUSTOM_NAME,
            EntityData::OptionalText(name.as_ref()),
            name.is_none(),
        );
        for (slot, key) in [
            (play::ENTITY_CUSTOM_NAME_VISIBLE, "CustomNameVisible"),
            (play::ENTITY_SILENT, "Silent"),
            (play::ENTITY_NO_GRAVITY, "NoGravity"),
        ] {
            put(slot, EntityData::Bool(on(key)), !on(key));
        }
        put(
            play::ENTITY_TICKS_FROZEN,
            EntityData::VarInt(frozen),
            frozen == 0,
        );
        if self.is_display() {
            self.look().metadata(&mut put);
        }
        match &self.kind {
            Kind::Block(state) => put(
                play::DISPLAY_CONTENT,
                EntityData::BlockState(u32::from(state.0)),
                *state == block::AIR,
            ),
            Kind::Item { stack, context } => {
                put(
                    play::DISPLAY_CONTENT,
                    EntityData::ItemStack(stack),
                    stack.is_empty(),
                );
                put(
                    play::ITEM_DISPLAY_CONTEXT,
                    EntityData::Byte(*context),
                    *context == 0,
                );
            }
            Kind::Text(words) => {
                put(
                    play::DISPLAY_CONTENT,
                    EntityData::Text(&text),
                    words.text.as_str() == Some(""),
                );
                put(
                    play::TEXT_DISPLAY_LINE_WIDTH,
                    EntityData::VarInt(words.line_width),
                    words.line_width == 200,
                );
                put(
                    play::TEXT_DISPLAY_BACKGROUND,
                    EntityData::VarInt(words.background),
                    words.background == 0x4000_0000,
                );
                put(
                    play::TEXT_DISPLAY_OPACITY,
                    EntityData::Byte(words.opacity as u8),
                    words.opacity == -1,
                );
                put(
                    play::TEXT_DISPLAY_STYLE,
                    EntityData::Byte(words.style),
                    words.style == 0,
                );
            }
            Kind::Interaction {
                width,
                height,
                response,
                ..
            } => {
                put(
                    play::INTERACTION_WIDTH,
                    EntityData::Float(*width),
                    *width == 1.0,
                );
                put(
                    play::INTERACTION_HEIGHT,
                    EntityData::Float(*height),
                    *height == 1.0,
                );
                put(
                    play::INTERACTION_RESPONSE,
                    EntityData::Bool(*response),
                    !response,
                );
            }
            Kind::Part { .. } | Kind::Marker | Kind::Lightning { .. } | Kind::Knot { .. } => {}
        }
        read(&values)
    }

    /// Marks everything a client can't assume to go out again, as it does on
    /// an entity's first tick.
    pub fn resend(&mut self) {
        self.dirty |= self.metadata(|values| {
            let given = values.iter().filter(|(_, _, plain)| !plain);
            given.fold(0, |slots, (slot, _, _)| slots | 1 << slot)
        });
    }

    /// Takes on what a command has made of it, and marks what clients need
    /// to hear about. It stays who it is and where it sits.
    pub fn become_edited(&mut self, edited: Self) {
        let before = self.metadata(encoded);
        let velocity = self.velocity();
        self.set(flag::GROUNDED, edited.is(flag::GROUNDED));
        self.extra = edited.extra;
        self.look = edited.look;
        // The support clock and a cosmetic strike's visual flag are runtime state.
        if !self.temporary() {
            self.kind = edited.kind;
        }
        self.rotation = edited.rotation;
        if self.velocity() != velocity {
            self.set(flag::PUSHED, true);
        }
        if edited.pos != self.pos {
            *self.pos_mut() = edited.pos;
        }
        let after = self.metadata(encoded);
        for ((slot, before), (_, after)) in before.iter().zip(&after) {
            self.dirty |= u32::from(before != after) << slot;
        }
        // A client starts interpolating again after every edit, and is sent
        // a stack again whether or not it has changed.
        if self.is_display() {
            self.dirty |= 1 << play::DISPLAY_START;
        }
        if matches!(&self.kind, Kind::Item { stack, .. } if !stack.is_empty()) {
            self.dirty |= 1 << play::DISPLAY_CONTENT;
        }
    }

    /// Takes on as much of an edit as vanilla has read when it trips over a
    /// place that is no number.
    pub(super) fn become_lost(&mut self, edited: Self) {
        let air = self.kept("Air").cloned();
        self.set_velocity(edited.velocity());
        self.rotation = edited.rotation;
        self.set(flag::GROUNDED, edited.is(flag::GROUNDED));
        *self.pos_mut() = edited.pos;
        for key in [
            "Air",
            "Fire",
            "fall_distance",
            "PortalCooldown",
            "Invulnerable",
        ] {
            if let Some(value) = edited.kept(key) {
                self.keep(key, value.clone());
            } else {
                self.lose(key);
            }
        }
        if self.kept("Air") != air.as_ref() {
            self.dirty |= 1 << play::ENTITY_AIR_SUPPLY;
        }
    }

    /// The velocity it saves. Nothing ever moves by it.
    pub fn velocity(&self) -> [f64; 3] {
        let saved = self.extra.as_ref().and_then(|nbt| nbt.list("Motion"));
        std::array::from_fn(|axis| {
            saved
                .and_then(|list| list.get(axis)?.as_double())
                .unwrap_or(0.0)
        })
    }

    pub fn set_velocity(&mut self, velocity: [f64; 3]) {
        if self.velocity() == velocity {
            return;
        }
        self.set(flag::PUSHED, true);
        let extra = Arc::make_mut(self.extra.get_or_insert_with(Default::default));
        if velocity == [0.0; 3] {
            extra.remove("Motion");
        } else {
            extra.insert("Motion", velocity.map(Tag::Double).to_vec());
        }
    }

    /// Reads a saved entity of one of [`NAMES`]. Vanilla puts the default in
    /// place of a value of the wrong type. A field or part of a block that
    /// means nothing here is kept for the save. [`forget`] takes those out
    /// of what a command wrote.
    pub fn read(name: &str, nbt: &Compound, uuid: u128, pos: [f64; 3]) -> Option<Self> {
        let kind = NAMES.iter().position(|kind| *kind == name)?;
        let mut extra = extra_fields(kind, nbt);
        let flag = |key| nbt.bool(key).unwrap_or(false);
        let kind = match kind {
            0 => Kind::Block(match nbt.get("block_state") {
                Some(tag) => {
                    let read = read_block(tag);
                    let whole = matches!(read, Ok((_, true)));
                    if !whole && matches!(tag, Tag::String(_) | Tag::Compound(_)) {
                        extra.insert("block_state", tag.clone());
                    }
                    read.map_or(block::AIR, |(state, _)| state)
                }
                None => block::AIR,
            }),
            1 => Kind::Item {
                stack: match nbt.compound("item") {
                    Some(item) => read_item(item).unwrap_or_else(|unknown| {
                        if unknown {
                            extra.insert("item", item.clone());
                        }
                        ItemStack::EMPTY
                    }),
                    None => ItemStack::EMPTY,
                },
                context: choice(nbt, "item_display", &CONTEXTS),
            },
            2 => {
                let plain = Words::default();
                let mut style = match nbt.str("alignment") {
                    Some("left") => Words::LEFT,
                    Some("right") => Words::RIGHT,
                    _ => 0,
                };
                for (key, bit) in STYLES {
                    style |= if flag(key) { bit } else { 0 };
                }
                Kind::Text(Box::new(Words {
                    text: match nbt.get("text") {
                        Some(text @ (Tag::String(_) | Tag::List(_) | Tag::Compound(_))) => {
                            text.clone()
                        }
                        _ => plain.text,
                    },
                    line_width: nbt.int("line_width").unwrap_or(plain.line_width),
                    background: nbt.int("background").unwrap_or(plain.background),
                    opacity: nbt.byte("text_opacity").unwrap_or(plain.opacity),
                    style,
                }))
            }
            3 => {
                let clicks = Clicks {
                    hit: read_click(nbt, "attack"),
                    used: read_click(nbt, "interaction"),
                };
                Kind::Interaction {
                    width: nbt.float("width").unwrap_or(1.0),
                    height: nbt.float("height").unwrap_or(1.0),
                    response: flag("response"),
                    clicks: (clicks.hit.is_some() || clicks.used.is_some())
                        .then(|| Box::new(clicks)),
                }
            }
            4 => Kind::Marker,
            5 => Kind::Knot { age: 0 },
            _ => Kind::Lightning { visual: false },
        };
        let mut prop = Self::new(kind, uuid, pos);
        prop.pos = prop.anchored(pos);
        if prop.is_display() {
            prop.set_look(read_look(nbt));
        }
        prop.extra = (!extra.is_empty()).then(|| Arc::new(extra));
        Some(prop)
    }

    /// Adds what a save holds beyond the fields every entity has.
    pub fn write(&self, nbt: &mut Compound) {
        if self.is_display() {
            write_look(self.look(), nbt);
        }
        match &self.kind {
            Kind::Block(state) => {
                nbt.insert("block_state", crate::world::block_entry(*state).into_tag());
            }
            Kind::Item { stack, context } => {
                if let Some(item) = stack.to_nbt(|_| {}) {
                    nbt.insert("item", item);
                }
                nbt.insert("item_display", CONTEXTS[usize::from(*context)]);
            }
            Kind::Text(words) => {
                nbt.insert("text", words.text.clone());
                nbt.insert("line_width", words.line_width);
                nbt.insert("background", words.background);
                nbt.insert("text_opacity", words.opacity);
                for (key, bit) in STYLES {
                    nbt.insert(key, words.style & bit != 0);
                }
                let alignment = match words.style & (Words::LEFT | Words::RIGHT) {
                    Words::LEFT => "left",
                    Words::RIGHT => "right",
                    _ => "center",
                };
                nbt.insert("alignment", alignment);
            }
            Kind::Interaction {
                width,
                height,
                response,
                clicks,
            } => {
                nbt.insert("width", *width);
                nbt.insert("height", *height);
                nbt.insert("response", *response);
                if let Some(clicks) = clicks {
                    for (key, click) in [("attack", clicks.hit), ("interaction", clicks.used)] {
                        if let Some((player, time)) = click {
                            let click = Compound::new()
                                .with("player", super::saved::uuid_words(player))
                                .with("timestamp", time);
                            nbt.insert(key, click);
                        }
                    }
                }
            }
            Kind::Part { .. } | Kind::Marker | Kind::Lightning { .. } | Kind::Knot { .. } => {}
        }
        for (key, value) in self.extra.iter().flat_map(|extra| extra.iter()) {
            nbt.insert(key, value.clone());
        }
    }
}

fn encoded(values: &[(u8, EntityData<'_>, bool)]) -> Vec<(u8, Bytes)> {
    let encode = |value| {
        encode(&play::SetEntityData {
            entity_id: 0,
            values: &[value],
        })
    };
    values
        .iter()
        .map(|&(slot, value, _)| (slot, encode((slot, value))))
        .collect()
}

const STYLES: [(&str, u8); 3] = [
    ("shadow", Words::SHADOW),
    ("see_through", Words::SEE_THROUGH),
    ("default_background", Words::DEFAULT_BACKGROUND),
];

/// What any entity can have and these almost never do, where it differs from
/// what every save holds anyway, and fields nobody here knows.
fn extra_fields(kind: usize, nbt: &Compound) -> Compound {
    let mut extra = Compound::new();
    for (key, value) in nbt.iter() {
        let kept = match key {
            "CustomName" => matches!(value, Tag::String(_) | Tag::List(_) | Tag::Compound(_))
                .then(|| value.clone()),
            "Tags" => value
                .as_list()
                .filter(|tags| !tags.is_empty())
                .map(|_| value.clone()),
            "data" => value
                .as_compound()
                .filter(|data| !data.is_empty())
                .map(|_| value.clone()),
            "CustomNameVisible" | "Glowing" | "HasVisualFire" | "Silent" | "NoGravity"
            | "Invulnerable" => value.as_bool().filter(|on| *on).map(Tag::from),
            "Air" => value.as_short().filter(|air| *air != 300).map(Tag::from),
            "Fire" => value.as_short().filter(|fire| *fire != 0).map(Tag::from),
            "TicksFrozen" | "PortalCooldown" => {
                value.as_int().filter(|ticks| *ticks != 0).map(Tag::from)
            }
            "fall_distance" => value.as_double().filter(|n| *n != 0.0).map(Tag::from),
            _ => (!known(kind, key)).then(|| value.clone()),
        };
        if let Some(value) = kept {
            extra.insert(key, value);
        }
    }
    extra
}

/// The position of a named choice, or the first when the name is no good.
fn choice(nbt: &Compound, key: &str, names: &[&str]) -> u8 {
    nbt.str(key)
        .and_then(|name| names.iter().position(|other| *other == name))
        .unwrap_or(0) as u8
}

/// A block and whether that is all the tag says, or whether it names one only
/// another server knows.
fn read_block(tag: &Tag) -> Result<(BlockState, bool), bool> {
    let (name, fields) = match tag {
        Tag::String(name) => (&**name, None),
        Tag::Compound(fields) => (fields.str("id").ok_or(false)?, Some(fields)),
        _ => return Err(false),
    };
    let block = glowberry_data::BlockId::from_name(name).ok_or(true)?;
    let mut state = block.default_state();
    let mut whole = true;
    for (key, value) in fields.into_iter().flat_map(|fields| fields.iter()) {
        match (key, value) {
            ("id", _) => {}
            ("properties", Tag::Compound(properties)) => {
                for (key, value) in properties.iter() {
                    match value.as_str().and_then(|value| state.with_str(key, value)) {
                        Some(changed) => state = changed,
                        None => whole = false,
                    }
                }
            }
            _ => whole = false,
        }
    }
    Ok((state, whole))
}

/// A stack, or whether it is one only another server knows.
fn read_item(item: &Compound) -> Result<ItemStack, bool> {
    let name = item.str("id").ok_or(false)?;
    if matches!(name, "air" | "minecraft:air") {
        return Err(false);
    }
    ItemStack::from_nbt(item).or_else(|_| {
        // A display makes one of any count a stack can't have.
        let mut single = item.clone();
        single.remove("count");
        if let Some(count) = item.int("count").filter(|count| (1..=99).contains(count)) {
            single.insert("count", count);
        }
        ItemStack::from_nbt(&single).map_err(|_| true)
    })
}

fn read_click(nbt: &Compound, key: &str) -> Click {
    let click = nbt.compound(key)?;
    Some((
        super::saved::read_uuid(click, "player")?,
        click.long("timestamp")?,
    ))
}

fn read_look(nbt: &Compound) -> Look {
    let plain = Look::DEFAULT;
    let light = |light: &Compound, key| {
        let level = light.int(key)?;
        (0..=15).contains(&level).then_some(level as u8)
    };
    let number = |key, plain| nbt.float(key).unwrap_or(plain);
    Look {
        transform: nbt
            .get("transformation")
            .and_then(Transform::read)
            .unwrap_or(plain.transform),
        start: nbt.int("start_interpolation").unwrap_or(plain.start),
        interpolation: nbt
            .int("interpolation_duration")
            .unwrap_or(plain.interpolation),
        glow: nbt.int("glow_color_override").unwrap_or(plain.glow),
        view_range: number("view_range", plain.view_range),
        shadow_radius: number("shadow_radius", plain.shadow_radius),
        shadow_strength: number("shadow_strength", plain.shadow_strength),
        width: number("width", plain.width),
        height: number("height", plain.height),
        brightness: nbt
            .compound("brightness")
            .and_then(|at| Some([light(at, "sky")?, light(at, "block")?])),
        teleport: nbt.int("teleport_duration").unwrap_or(0).clamp(0, 59) as u8,
        billboard: choice(nbt, "billboard", &BILLBOARDS),
    }
}

fn write_look(look: &Look, nbt: &mut Compound) {
    nbt.insert("transformation", look.transform.write());
    nbt.insert("interpolation_duration", look.interpolation);
    nbt.insert("teleport_duration", i32::from(look.teleport));
    nbt.insert("billboard", BILLBOARDS[usize::from(look.billboard)]);
    nbt.insert("glow_color_override", look.glow);
    nbt.insert("view_range", look.view_range);
    nbt.insert("shadow_radius", look.shadow_radius);
    nbt.insert("shadow_strength", look.shadow_strength);
    nbt.insert("width", look.width);
    nbt.insert("height", look.height);
    if let Some([sky, block]) = look.brightness {
        let light = Compound::new()
            .with("sky", i32::from(sky))
            .with("block", i32::from(block));
        nbt.insert("brightness", light);
    }
}
