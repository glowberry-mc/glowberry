//! Block interaction: breaking, placing and using items, and the block changes
//! the server sends back.

use bytes::{BufMut, BytesMut};
use glowberry_data::{
    BlockId, BlockState, SoundEventId, packets::play::clientbound, property::Direction,
};

use crate::{Clientbound, DecodeError, Reader, WriteExt};

/// A block position, packed into a long on the wire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockPos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    pub const fn offset(self, [x, y, z]: [i32; 3]) -> Self {
        Self::new(self.x + x, self.y + y, self.z + z)
    }

    /// Vanilla's layout: 26 bits of x, 26 of z, then 12 of y.
    pub fn from_packed(packed: i64) -> Self {
        Self {
            x: (packed >> 38) as i32,
            y: (packed << 52 >> 52) as i32,
            z: (packed << 26 >> 38) as i32,
        }
    }

    pub fn packed(self) -> i64 {
        (i64::from(self.x) & 0x3FF_FFFF) << 38
            | (i64::from(self.z) & 0x3FF_FFFF) << 12
            | i64::from(self.y) & 0xFFF
    }

    pub(crate) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self::from_packed(r.i64()?))
    }
}

/// Directions in vanilla's 3D data order, the order ids use on the wire.
pub const DIRECTIONS_3D: [Direction; 6] = [
    Direction::Down,
    Direction::Up,
    Direction::North,
    Direction::South,
    Direction::West,
    Direction::East,
];

pub fn direction_id(direction: Direction) -> u8 {
    DIRECTIONS_3D.iter().position(|&d| d == direction).unwrap() as u8
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hand {
    Main,
    Off,
}

impl Hand {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        // Vanilla maps unknown ids to the main hand.
        Ok(if r.varint()? == 1 {
            Self::Off
        } else {
            Self::Main
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerActionKind {
    StartDestroyBlock,
    ChangeDestroyDirection,
    AbortDestroyBlock,
    StopDestroyBlock,
    DropAllItems,
    DropItem,
    ReleaseUseItem,
    CancelUseItem,
    SwapItemWithOffhand,
    Stab,
}

/// `player_action`: digging, dropping and swapping hands.
#[derive(Clone, Copy, Debug)]
pub struct PlayerAction {
    pub action: PlayerActionKind,
    pub pos: BlockPos,
    pub direction: Direction,
    pub sequence: i32,
}

impl PlayerAction {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        use PlayerActionKind::*;
        const ACTIONS: [PlayerActionKind; 10] = [
            StartDestroyBlock,
            ChangeDestroyDirection,
            AbortDestroyBlock,
            StopDestroyBlock,
            DropAllItems,
            DropItem,
            ReleaseUseItem,
            CancelUseItem,
            SwapItemWithOffhand,
            Stab,
        ];
        let action = *usize::try_from(r.varint()?)
            .ok()
            .and_then(|id| ACTIONS.get(id))
            .ok_or(DecodeError::Invalid("unknown player action"))?;
        Ok(Self {
            action,
            pos: BlockPos::read(r)?,
            direction: DIRECTIONS_3D[usize::from(r.u8()?) % 6],
            sequence: r.varint()?,
        })
    }
}

/// Where a click landed on a block.
#[derive(Clone, Copy, Debug)]
pub struct BlockHit {
    pub pos: BlockPos,
    pub face: Direction,
    /// Relative to the block's minimum corner.
    pub cursor: [f32; 3],
    pub inside: bool,
    pub world_border: bool,
}

impl BlockHit {
    fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let pos = BlockPos::read(r)?;
        let face = DIRECTIONS_3D[r.varint()?.rem_euclid(6) as usize];
        let cursor = [r.f32()?, r.f32()?, r.f32()?];
        if cursor.iter().any(|axis| !axis.is_finite()) {
            return Err(DecodeError::Invalid("invalid block hit position"));
        }
        Ok(Self {
            pos,
            face,
            cursor,
            inside: r.bool()?,
            world_border: r.bool()?,
        })
    }

    /// The click in world coordinates, as vanilla rebuilds it.
    pub fn location(&self) -> [f64; 3] {
        let BlockPos { x, y, z } = self.pos;
        [
            f64::from(x) + f64::from(self.cursor[0]),
            f64::from(y) + f64::from(self.cursor[1]),
            f64::from(z) + f64::from(self.cursor[2]),
        ]
    }
}

/// `use_item_on`: a right click on a block.
#[derive(Clone, Copy, Debug)]
pub struct UseItemOn {
    pub hand: Hand,
    pub hit: BlockHit,
    pub sequence: i32,
}

impl UseItemOn {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            hand: Hand::read(r)?,
            hit: BlockHit::read(r)?,
            sequence: r.varint()?,
        })
    }
}

/// `use_item`: a right click on nothing in particular.
#[derive(Clone, Copy, Debug)]
pub struct UseItem {
    pub hand: Hand,
    pub sequence: i32,
    pub yaw: f32,
    pub pitch: f32,
}

impl UseItem {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let hand = Hand::read(r)?;
        let sequence = r.varint()?;
        let (yaw, pitch) = (r.f32()?, r.f32()?);
        if !yaw.is_finite() || !pitch.is_finite() {
            return Err(DecodeError::Invalid("invalid item use rotation"));
        }
        Ok(Self {
            hand,
            sequence,
            yaw,
            pitch,
        })
    }
}

/// `pick_item_from_block`: middle click on a block.
#[derive(Clone, Copy, Debug)]
pub struct PickItemFromBlock {
    pub pos: BlockPos,
    pub include_data: bool,
}

impl PickItemFromBlock {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            pos: BlockPos::read(r)?,
            include_data: r.bool()?,
        })
    }
}

/// What sets off the command block a player has edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandMode {
    Chain,
    Repeat,
    Impulse,
}

/// `set_command_block`: an operator is done in the command block editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetCommandBlock {
    pub pos: BlockPos,
    pub command: String,
    pub mode: CommandMode,
    pub track_output: bool,
    pub conditional: bool,
    pub always_active: bool,
}

impl SetCommandBlock {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let pos = BlockPos::read(r)?;
        let command = r.string(32767)?.to_owned();
        let mode = match r.varint()? {
            0 => CommandMode::Chain,
            1 => CommandMode::Repeat,
            2 => CommandMode::Impulse,
            _ => return Err(DecodeError::Invalid("invalid command block mode")),
        };
        let flags = r.u8()?;
        Ok(Self {
            pos,
            command,
            mode,
            track_output: flags & 1 != 0,
            conditional: flags & 2 != 0,
            always_active: flags & 4 != 0,
        })
    }
}

/// What a structure block does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StructureMode {
    Save,
    #[default]
    Load,
    Corner,
    Data,
}

impl StructureMode {
    pub const ALL: [Self; 4] = [Self::Save, Self::Load, Self::Corner, Self::Data];
}

/// What a player asked of a structure block beside changing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructureAction {
    Update,
    Save,
    Load,
    /// Work the size out from the corner blocks around.
    Detect,
}

/// `set_structure_block`: an operator is done in the structure block editor.
#[derive(Clone, Debug, PartialEq)]
pub struct SetStructureBlock {
    pub pos: BlockPos,
    pub action: StructureAction,
    pub mode: StructureMode,
    pub name: String,
    pub offset: [i8; 3],
    pub size: [i8; 3],
    /// None, left to right, or front to back.
    pub mirror: u8,
    /// Quarter turns.
    pub rotation: u8,
    pub metadata: String,
    pub integrity: f32,
    pub seed: i64,
    pub ignore_entities: bool,
    pub show_air: bool,
    pub show_bounds: bool,
    pub strict: bool,
}

impl SetStructureBlock {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let pos = BlockPos::read(r)?;
        let action = match r.varint()? {
            0 => StructureAction::Update,
            1 => StructureAction::Save,
            2 => StructureAction::Load,
            3 => StructureAction::Detect,
            _ => return Err(DecodeError::Invalid("invalid structure block action")),
        };
        let mode = usize::try_from(r.varint()?)
            .ok()
            .and_then(|mode| StructureMode::ALL.get(mode).copied())
            .ok_or(DecodeError::Invalid("invalid structure block mode"))?;
        let name = r.string(32767)?.to_owned();
        let mut triple = || Ok::<_, DecodeError>([r.u8()? as i8, r.u8()? as i8, r.u8()? as i8]);
        let (offset, size) = (triple()?, triple()?);
        let mirror = match r.varint()? {
            mirror @ 0..=2 => mirror as u8,
            _ => return Err(DecodeError::Invalid("invalid structure block mirror")),
        };
        // Any other turn is none, though any other mirror is refused.
        let rotation = match r.varint()? {
            rotation @ 0..=3 => rotation as u8,
            _ => 0,
        };
        let metadata = r.string(128)?.to_owned();
        let integrity = r.f32()?;
        let seed = r.varlong()?;
        let flags = r.u8()?;
        Ok(Self {
            pos,
            action,
            mode,
            name,
            offset,
            size,
            mirror,
            rotation,
            metadata,
            integrity,
            seed,
            ignore_entities: flags & 1 != 0,
            show_air: flags & 2 != 0,
            show_bounds: flags & 4 != 0,
            strict: flags & 8 != 0,
        })
    }
}

/// `set_jigsaw_block`: an operator is done in the jigsaw block editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetJigsawBlock {
    pub pos: BlockPos,
    pub name: String,
    pub target: String,
    pub pool: String,
    pub final_state: String,
    pub joint: String,
    pub selection_priority: i32,
    pub placement_priority: i32,
}

impl SetJigsawBlock {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            pos: BlockPos::read(r)?,
            name: r.identifier()?.to_owned(),
            target: r.identifier()?.to_owned(),
            pool: r.identifier()?.to_owned(),
            final_state: r.string(32767)?.to_owned(),
            joint: r.string(32767)?.to_owned(),
            selection_priority: r.varint()?,
            placement_priority: r.varint()?,
        })
    }
}

/// `jigsaw_generate`: an operator tries a jigsaw block out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JigsawGenerate {
    pub pos: BlockPos,
    pub levels: i32,
    pub keep_jigsaws: bool,
}

impl JigsawGenerate {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            pos: BlockPos::read(r)?,
            levels: r.varint()?,
            keep_jigsaws: r.bool()?,
        })
    }
}

/// `pick_item_from_entity`: middle click on an entity.
#[derive(Clone, Copy, Debug)]
pub struct PickItemFromEntity {
    pub entity_id: i32,
    pub include_data: bool,
}

impl PickItemFromEntity {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            entity_id: r.varint()?,
            include_data: r.bool()?,
        })
    }
}

/// `player_input`: the movement keys held, one bit each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlayerInput(pub u8);

impl PlayerInput {
    pub fn shift(self) -> bool {
        self.0 & 32 != 0
    }

    /// Forward and not back.
    pub fn onwards(self) -> bool {
        self.0 & 3 == 1
    }
}

/// `block_update`: one block changed.
pub struct BlockUpdate {
    pub pos: BlockPos,
    pub state: BlockState,
}

impl Clientbound for BlockUpdate {
    const ID: i32 = clientbound::BLOCK_UPDATE;
    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.pos.packed());
        out.put_varint(i32::from(self.state.id()));
    }
}

/// The temporary rendering of a falling block that has just landed.
pub struct AddTransientBlock(pub BlockUpdate);

impl Clientbound for AddTransientBlock {
    const ID: i32 = clientbound::ADD_TRANSIENT_BLOCK;

    fn write(&self, out: &mut BytesMut) {
        self.0.write(out);
    }
}

/// `section_blocks_update`: several blocks in one section changed in one tick.
pub struct SectionBlocksUpdate<'a> {
    /// Section coordinates: block coordinates shifted right by 4.
    pub section: [i32; 3],
    /// Section-relative positions packed as `x << 8 | z << 4 | y`, with their new states.
    pub changes: &'a [(u16, BlockState)],
}

impl Clientbound for SectionBlocksUpdate<'_> {
    const ID: i32 = clientbound::SECTION_BLOCKS_UPDATE;
    fn write(&self, out: &mut BytesMut) {
        let [x, y, z] = self.section.map(i64::from);
        out.put_i64((x & 0x3F_FFFF) << 42 | (z & 0x3F_FFFF) << 20 | y & 0xF_FFFF);
        out.put_varint(self.changes.len() as i32);
        for &(pos, state) in self.changes {
            out.put_varlong(i64::from(state.id()) << 12 | i64::from(pos));
        }
    }
}

/// `block_destruction`: updates the crack overlay on a block being mined.
/// `progress` is 0..=9 to display cracks, or any other value (such as 255 / -1) to clear.
#[derive(Clone, Copy, Debug)]
pub struct BlockDestruction {
    pub breaker_id: i32,
    pub pos: BlockPos,
    pub progress: u8,
}

impl Clientbound for BlockDestruction {
    const ID: i32 = clientbound::BLOCK_DESTRUCTION;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.breaker_id);
        out.put_i64(self.pos.packed());
        out.put_u8(self.progress);
    }
}

/// `block_changed_ack`: the client may drop its predictions up to `sequence`.
pub struct BlockChangedAck(pub i32);

impl Clientbound for BlockChangedAck {
    const ID: i32 = clientbound::BLOCK_CHANGED_ACK;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0);
    }
}

/// `level_event`: a sound and particle effect the client plays itself.
#[derive(Clone, Copy, Debug)]
pub struct LevelEvent {
    pub event: i32,
    pub pos: BlockPos,
    pub data: i32,
    /// Heard everywhere rather than from the position.
    pub global: bool,
}

impl LevelEvent {
    /// Block break particles and sound, with the broken state's id as data.
    pub const DESTROY_BLOCK: i32 = 2001;
    /// Hit particles while a block is being dug, with the face's 3D data
    /// order index as data. Every fourth tick sends the next event instead,
    /// which also plays the hit sound.
    pub const DIG_PARTICLES: i32 = 2019;
    pub const DIG_SOUND: i32 = 2020;
    /// The sound of arriving through a nether portal, heard by the
    /// traveller alone.
    pub const PORTAL_TRAVEL: i32 = 1032;
    pub const END_PORTAL_OPEN: i32 = 1038;
    pub const END_PORTAL_FRAME_FILL: i32 = 1503;
    pub const ENDER_EYE_SHATTER: i32 = 2003;
    /// The green sparkle over a sniffer egg on moss.
    pub const EGG_WARMED: i32 = 3009;
}

/// A registry sound attached to a moving entity.
pub struct EntitySound {
    pub sound: SoundEventId,
    pub source: i32,
    pub entity_id: i32,
    pub volume: f32,
    pub pitch: f32,
    pub seed: i64,
}

impl Clientbound for EntitySound {
    const ID: i32 = clientbound::SOUND_ENTITY;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(i32::from(self.sound.0) + 1);
        out.put_varint(self.source);
        out.put_varint(self.entity_id);
        out.put_f32(self.volume);
        out.put_f32(self.pitch);
        out.put_i64(self.seed);
    }
}

/// `sound`: a sound from the `minecraft:sound_event` registry at a point.
#[derive(Clone, Copy, Debug)]
pub struct Sound {
    pub sound: SoundEventId,
    /// The volume slider it plays under; 4 is blocks.
    pub source: i32,
    pub position: [f64; 3],
    pub volume: f32,
    pub pitch: f32,
    pub seed: i64,
}

impl Sound {
    pub const RECORDS: i32 = 2;
    pub const BLOCKS: i32 = 4;
    pub const PLAYERS: i32 = 7;
}

impl Clientbound for Sound {
    const ID: i32 = clientbound::SOUND;
    fn write(&self, out: &mut BytesMut) {
        // A registry reference, offset by one: 0 would mean an inline sound.
        out.put_varint(i32::from(self.sound.0) + 1);
        out.put_varint(self.source);
        for v in self.position {
            out.put_i32((v * 8.0) as i32);
        }
        out.put_f32(self.volume);
        out.put_f32(self.pitch);
        out.put_i64(self.seed);
    }
}

impl Clientbound for LevelEvent {
    const ID: i32 = clientbound::LEVEL_EVENT;
    fn write(&self, out: &mut BytesMut) {
        out.put_i32(self.event);
        out.put_i64(self.pos.packed());
        out.put_i32(self.data);
        out.put_bool(self.global);
    }
}

/// `block_event`: a block-specific action such as a chest lid open count.
#[derive(Clone, Copy, Debug)]
pub struct BlockEvent {
    pub pos: BlockPos,
    pub action: u8,
    pub param: u8,
    pub block: BlockId,
}

impl Clientbound for BlockEvent {
    const ID: i32 = clientbound::BLOCK_EVENT;

    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.pos.packed());
        out.put_u8(self.action);
        out.put_u8(self.param);
        out.put_varint(i32::from(self.block.0));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceAction {
    Open,
    Query,
    Set,
    Reset,
    Save,
    Export,
    Run,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TestStatus {
    #[default]
    Cleared,
    Running,
    Finished,
}

#[derive(Debug)]
pub struct InstanceEdit {
    pub pos: BlockPos,
    pub action: InstanceAction,
    pub test: Option<Box<str>>,
    pub size: [i32; 3],
    pub rotation: u8,
    pub ignore_entities: bool,
    pub status: TestStatus,
    pub error: Option<crate::nbt::Tag>,
}

impl InstanceEdit {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        use InstanceAction::*;
        let pos = BlockPos::read(r)?;
        let action = match r.varint()? {
            0 => Open,
            1 => Query,
            2 => Set,
            3 => Reset,
            4 => Save,
            5 => Export,
            6 => Run,
            _ => return Err(DecodeError::Invalid("unknown test instance action")),
        };
        let test = r
            .bool()?
            .then(|| r.identifier().map(Box::from))
            .transpose()?;
        let size = [r.varint()?, r.varint()?, r.varint()?];
        let rotation = match r.varint()? {
            n @ 0..=3 => n as u8,
            _ => return Err(DecodeError::Invalid("invalid test rotation")),
        };
        let ignore_entities = r.bool()?;
        let status = match r.varint()? {
            0 => TestStatus::Cleared,
            1 => TestStatus::Running,
            2 => TestStatus::Finished,
            _ => return Err(DecodeError::Invalid("unknown test status")),
        };
        let error = if r.bool()? {
            let mut bytes = r.bytes(r.remaining())?;
            let text =
                crate::nbt::read_network_slice(&mut bytes, crate::nbt::Limits::new(8192, 16))
                    .map_err(|_| DecodeError::Invalid("invalid test error"))?;
            if !bytes.is_empty() {
                return Err(DecodeError::Invalid("trailing test error data"));
            }
            Some(text)
        } else {
            None
        };
        Ok(Self {
            pos,
            action,
            test,
            size,
            rotation,
            ignore_entities,
            status,
            error,
        })
    }
}

pub struct InstanceInfo {
    pub description: crate::Text,
    pub size: Option<[i32; 3]>,
}

pub struct TestHighlight {
    pub absolute: BlockPos,
    pub relative: BlockPos,
}

impl Clientbound for TestHighlight {
    const ID: i32 = clientbound::GAME_TEST_HIGHLIGHT_POS;

    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.absolute.packed());
        out.put_i64(self.relative.packed());
    }
}

impl Clientbound for InstanceInfo {
    const ID: i32 = clientbound::TEST_INSTANCE_BLOCK_STATUS;

    fn write(&self, out: &mut BytesMut) {
        self.description.to_nbt().write_network(out);
        out.put_bool(self.size.is_some());
        if let Some(size) = self.size {
            for side in size {
                out.put_varint(side);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use glowberry_data::{ItemId, block, packets::play::serverbound};

    use super::*;
    use crate::item::ItemStack;
    use crate::packets::{
        inventory::{SetCursorItem, SetHeldSlot},
        play::Serverbound,
    };

    fn body<P: Clientbound>(packet: &P) -> Vec<u8> {
        let mut out = BytesMut::new();
        packet.write(&mut out);
        out.to_vec()
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn decode(id: i32, bytes: &str) -> Serverbound {
        let mut body = BytesMut::new();
        body.put_varint(id);
        body.extend_from_slice(&hex(bytes));
        Serverbound::decode(&body).unwrap()
    }

    const POS: BlockPos = BlockPos::new(1, -60, -2);

    // The expected bytes below come from vanilla 26.3's own stream codecs.

    #[test]
    fn block_changes_match_vanilla() {
        let stairs = block::OAK_STAIRS;
        assert_eq!(
            body(&BlockUpdate {
                pos: POS,
                state: stairs
            }),
            hex("0000007fffffefc4e22a")
        );
        assert_eq!(body(&BlockChangedAck(300)), hex("ac02"));
        let event = LevelEvent {
            event: LevelEvent::DESTROY_BLOCK,
            pos: POS,
            data: i32::from(block::STONE.id()),
            global: false,
        };
        assert_eq!(body(&event), hex("000007d10000007fffffefc40000000100"));
        let changes = [(0x1e4, block::STONE), (0x2e5, stairs)];
        let update = SectionBlocksUpdate {
            section: [0, -4, -1],
            changes: &changes,
        };
        assert_eq!(body(&update), hex("000003fffffffffc02e423e5c5d80a"));
        let destruction = BlockDestruction {
            breaker_id: 5,
            pos: POS,
            progress: 7,
        };
        assert_eq!(body(&destruction), hex("050000007fffffefc407"));
    }

    #[test]
    fn held_slot_and_cursor_match_vanilla() {
        assert_eq!(body(&SetHeldSlot(4)), hex("04"));
        let stone = ItemStack::new(ItemId::from_name("stone").unwrap(), 5, None);
        assert_eq!(body(&SetCursorItem(&stone)), hex("05010000"));
        assert_eq!(body(&SetCursorItem(&ItemStack::EMPTY)), hex("00"));
    }

    #[test]
    fn serverbound_interactions_decode_like_vanilla() {
        let Serverbound::UseItemOn(UseItemOn {
            hand,
            hit,
            sequence,
        }) = decode(
            serverbound::USE_ITEM_ON,
            "000000007fffffefc4013e8000003f8000003e800000000008",
        )
        else {
            panic!("not use_item_on");
        };
        assert_eq!((hand, sequence), (Hand::Main, 8));
        assert_eq!(
            (hit.pos, hit.face, hit.cursor),
            (POS, Direction::Up, [0.25, 1.0, 0.25])
        );
        assert_eq!(hit.location(), [1.25, -59.0, -1.75]);

        let Serverbound::PlayerAction(action) =
            decode(serverbound::PLAYER_ACTION, "000000007fffffefc40107")
        else {
            panic!("not player_action");
        };
        assert_eq!(action.action, PlayerActionKind::StartDestroyBlock);
        assert_eq!(
            (action.pos, action.direction, action.sequence),
            (POS, Direction::Up, 7)
        );

        let Serverbound::PickItemFromBlock(pick) =
            decode(serverbound::PICK_ITEM_FROM_BLOCK, "0000007fffffefc401")
        else {
            panic!("not pick_item_from_block");
        };
        assert_eq!((pick.pos, pick.include_data), (POS, true));

        let Serverbound::UseItem(used) = decode(serverbound::USE_ITEM, "010942b50000c1440000")
        else {
            panic!("not use_item");
        };
        assert_eq!(
            (used.hand, used.sequence, used.yaw, used.pitch),
            (Hand::Off, 9, 90.5, -12.25)
        );

        // Forward, sneak and sprint.
        let Serverbound::PlayerInput(input) = decode(serverbound::PLAYER_INPUT, "61") else {
            panic!("not player_input");
        };
        assert!(input.shift());

        assert!(matches!(
            decode(serverbound::SET_CARRIED_ITEM, "0004"),
            Serverbound::SetCarriedItem(4)
        ));
        assert!(matches!(
            decode(serverbound::PLAYER_ABILITIES, "02"),
            Serverbound::PlayerAbilities { flying: true }
        ));
        let Serverbound::SetCreativeModeSlot(creative) =
            decode(serverbound::SET_CREATIVE_MODE_SLOT, "00244094040000")
        else {
            panic!("not set_creative_mode_slot");
        };
        assert_eq!(creative.slot, 36);
        assert_eq!(
            creative.item.item(),
            ItemId::from_name("oak_stairs").unwrap()
        );
        assert_eq!(creative.item.count(), 64);
    }
}
