use bytes::{BufMut, BytesMut};
use patinamc_data::packets::play::{clientbound, serverbound};
use uuid::Uuid;

use crate::{
    Clientbound, DecodeError, Text, WriteExt,
    packets::{
        block::{
            PickItemFromBlock, PickItemFromEntity, PlayerAction, PlayerInput, UseItem, UseItemOn,
        },
        config::{ClientInformation, MainHand},
        inventory::{ContainerClick, SetCreativeModeSlot},
        login::{ProfileProperty, write_properties},
        split_id,
    },
};

#[derive(Debug)]
pub enum Serverbound {
    AcceptTeleportation(i32),
    MovePlayer(MovePlayer),
    Chat(String),
    ChatCommand(String),
    CommandSuggestion {
        id: i32,
        command: String,
    },
    KeepAlive(i64),
    ChunkBatchReceived {
        chunks_per_tick: f32,
    },
    PlayerLoaded,
    ClientInformation(ClientInformation),
    SetCreativeModeSlot(SetCreativeModeSlot),
    ContainerClick(ContainerClick),
    /// The client changed its selected hotbar slot.
    SetCarriedItem(i16),
    PlayerAction(PlayerAction),
    UseItemOn(UseItemOn),
    UseItem(UseItem),
    PickItemFromBlock(PickItemFromBlock),
    PickItemFromEntity(PickItemFromEntity),
    PlayerInput(PlayerInput),
    /// `player_abilities`: the client started or stopped flying.
    PlayerAbilities {
        flying: bool,
    },
    Other(i32),
}

/// Any of the four `move_player_*` packets. Missing parts haven't changed.
#[derive(Clone, Copy, Debug)]
pub struct MovePlayer {
    pub position: Option<[f64; 3]>,
    /// Yaw then pitch, in degrees.
    pub rotation: Option<[f32; 2]>,
    pub on_ground: bool,
}

impl Serverbound {
    pub fn decode(body: &[u8]) -> Result<Self, DecodeError> {
        let (id, mut r) = split_id(body)?;
        let mut position = || Ok::<_, DecodeError>([r.f64()?, r.f64()?, r.f64()?]);
        Ok(match id {
            serverbound::ACCEPT_TELEPORTATION => Self::AcceptTeleportation(r.varint()?),
            serverbound::MOVE_PLAYER_POS => {
                let position = Some(position()?);
                Self::MovePlayer(MovePlayer {
                    position,
                    rotation: None,
                    on_ground: r.u8()? & 1 != 0,
                })
            }
            serverbound::MOVE_PLAYER_POS_ROT => {
                let position = Some(position()?);
                let rotation = Some([r.f32()?, r.f32()?]);
                Self::MovePlayer(MovePlayer {
                    position,
                    rotation,
                    on_ground: r.u8()? & 1 != 0,
                })
            }
            serverbound::MOVE_PLAYER_ROT => {
                let rotation = Some([r.f32()?, r.f32()?]);
                Self::MovePlayer(MovePlayer {
                    position: None,
                    rotation,
                    on_ground: r.u8()? & 1 != 0,
                })
            }
            serverbound::MOVE_PLAYER_STATUS_ONLY => Self::MovePlayer(MovePlayer {
                position: None,
                rotation: None,
                on_ground: r.u8()? & 1 != 0,
            }),
            // Signatures and acknowledgements that follow are ignored: PatinaMC
            // doesn't enforce secure chat, so it relays chat unsigned.
            serverbound::CHAT => Self::Chat(r.string(256)?.to_owned()),
            serverbound::CHAT_COMMAND | serverbound::CHAT_COMMAND_SIGNED => {
                Self::ChatCommand(r.string(32767)?.to_owned())
            }
            serverbound::COMMAND_SUGGESTION => Self::CommandSuggestion {
                id: r.varint()?,
                command: r.string(32500)?.to_owned(),
            },
            serverbound::KEEP_ALIVE => Self::KeepAlive(r.i64()?),
            serverbound::CHUNK_BATCH_RECEIVED => Self::ChunkBatchReceived {
                chunks_per_tick: r.f32()?,
            },
            serverbound::PLAYER_LOADED => Self::PlayerLoaded,
            serverbound::CLIENT_INFORMATION => {
                Self::ClientInformation(ClientInformation::read(&mut r)?)
            }
            serverbound::SET_CREATIVE_MODE_SLOT => {
                Self::SetCreativeModeSlot(SetCreativeModeSlot::read(&mut r)?)
            }
            serverbound::CONTAINER_CLICK => Self::ContainerClick(ContainerClick::read(&mut r)?),
            serverbound::SET_CARRIED_ITEM => Self::SetCarriedItem(r.u16()? as i16),
            serverbound::PLAYER_ACTION => Self::PlayerAction(PlayerAction::read(&mut r)?),
            serverbound::USE_ITEM_ON => Self::UseItemOn(UseItemOn::read(&mut r)?),
            serverbound::USE_ITEM => Self::UseItem(UseItem::read(&mut r)?),
            serverbound::PICK_ITEM_FROM_BLOCK => {
                Self::PickItemFromBlock(PickItemFromBlock::read(&mut r)?)
            }
            serverbound::PICK_ITEM_FROM_ENTITY => {
                Self::PickItemFromEntity(PickItemFromEntity::read(&mut r)?)
            }
            serverbound::PLAYER_INPUT => Self::PlayerInput(PlayerInput(r.u8()?)),
            serverbound::PLAYER_ABILITIES => Self::PlayerAbilities {
                flying: r.u8()? & 2 != 0,
            },
            other => Self::Other(other),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameMode {
    Survival = 0,
    Creative = 1,
    Adventure = 2,
    Spectator = 3,
}

/// Packs an angle in degrees into a byte, 256 steps per turn.
pub fn pack_angle(degrees: f32) -> u8 {
    (degrees * 256.0 / 360.0).floor() as i32 as u8
}

/// Puts the player into a world. The first play packet.
pub struct Login<'a> {
    pub entity_id: i32,
    pub hardcore: bool,
    pub dimensions: &'a [&'a str],
    pub max_players: i32,
    pub view_distance: i32,
    pub simulation_distance: i32,
    pub reduced_debug_info: bool,
    pub show_death_screen: bool,
    pub limited_crafting: bool,
    pub spawn: SpawnInfo<'a>,
    pub online_mode: bool,
    pub enforces_secure_chat: bool,
}

/// What `login` and `respawn` share: which world the player is in.
pub struct SpawnInfo<'a> {
    /// Network id in the `minecraft:dimension_type` registry.
    pub dimension_type: i32,
    pub dimension: &'a str,
    /// First 8 bytes of the SHA-256 of the seed. The client uses it for biome blending.
    pub hashed_seed: i64,
    pub game_mode: GameMode,
    pub previous_game_mode: Option<GameMode>,
    pub is_debug: bool,
    pub is_flat: bool,
    pub portal_cooldown: i32,
    pub sea_level: i32,
}

impl Clientbound for Login<'_> {
    const ID: i32 = clientbound::LOGIN;
    fn write(&self, out: &mut BytesMut) {
        out.put_i32(self.entity_id);
        out.put_bool(self.hardcore);
        out.put_varint(self.dimensions.len() as i32);
        for dimension in self.dimensions {
            out.put_string(dimension);
        }
        out.put_varint(self.max_players);
        out.put_varint(self.view_distance);
        out.put_varint(self.simulation_distance);
        out.put_bool(self.reduced_debug_info);
        out.put_bool(self.show_death_screen);
        out.put_bool(self.limited_crafting);
        let spawn = &self.spawn;
        out.put_varint(spawn.dimension_type);
        out.put_string(spawn.dimension);
        out.put_i64(spawn.hashed_seed);
        out.put_varint(spawn.game_mode as i32);
        // Optional VarInt: 0 for none, otherwise id + 1.
        out.put_varint(spawn.previous_game_mode.map_or(0, |mode| mode as i32 + 1));
        out.put_bool(spawn.is_debug);
        out.put_bool(spawn.is_flat);
        out.put_bool(false); // no last death location
        out.put_varint(spawn.portal_cooldown);
        out.put_varint(spawn.sea_level);
        out.put_bool(self.online_mode);
        out.put_bool(self.enforces_secure_chat);
    }
}

/// The `minecraft:brand` plugin message, play phase edition.
pub struct Brand<'a>(pub &'a str);

impl Clientbound for Brand<'_> {
    const ID: i32 = clientbound::CUSTOM_PAYLOAD;
    fn write(&self, out: &mut BytesMut) {
        out.put_string("minecraft:brand");
        out.put_string(self.0);
    }
}

#[derive(Clone, Copy, Debug)]
#[repr(u8)]
pub enum GameEventKind {
    ChangeGameMode = 3,
    /// Tells the client chunks are on their way, so it can leave the loading screen once they arrive.
    LevelChunksLoadStart = 13,
}

pub struct GameEvent {
    pub kind: GameEventKind,
    pub param: f32,
}

impl Clientbound for GameEvent {
    const ID: i32 = clientbound::GAME_EVENT;
    fn write(&self, out: &mut BytesMut) {
        out.put_u8(self.kind as u8);
        out.put_f32(self.param);
    }
}

/// The chunk the client should centre its chunk cache on.
pub struct SetChunkCacheCenter {
    pub x: i32,
    pub z: i32,
}

impl Clientbound for SetChunkCacheCenter {
    const ID: i32 = clientbound::SET_CHUNK_CACHE_CENTER;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.x);
        out.put_varint(self.z);
    }
}

pub struct ChunkBatchStart;

impl Clientbound for ChunkBatchStart {
    const ID: i32 = clientbound::CHUNK_BATCH_START;
    fn write(&self, _: &mut BytesMut) {}
}

pub struct ChunkBatchFinished {
    pub batch_size: i32,
}

impl Clientbound for ChunkBatchFinished {
    const ID: i32 = clientbound::CHUNK_BATCH_FINISHED;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.batch_size);
    }
}

pub struct ForgetLevelChunk {
    pub x: i32,
    pub z: i32,
}

impl Clientbound for ForgetLevelChunk {
    const ID: i32 = clientbound::FORGET_LEVEL_CHUNK;
    fn write(&self, out: &mut BytesMut) {
        out.put_i64((self.x as u32 as i64) | ((self.z as u32 as i64) << 32));
    }
}

/// The light block `light_update` and `level_chunk_with_light` share: four
/// section masks (sky, block, empty sky, empty block) as bitsets, then the
/// sky and block arrays of 2,048 bytes for the sections in the first two.
pub trait LightData {
    fn write_light(&self, out: &mut BytesMut);
}

/// Light for some sections of one chunk, sent where the client can't work
/// it out itself.
pub struct LightUpdate<'a, L: LightData> {
    pub x: i32,
    pub z: i32,
    pub light: &'a L,
}

impl<L: LightData> Clientbound for LightUpdate<'_, L> {
    const ID: i32 = clientbound::LIGHT_UPDATE;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.x);
        out.put_varint(self.z);
        self.light.write_light(out);
    }
}

/// Teleports the player. The client must answer with `accept_teleportation`.
pub struct PlayerPosition {
    pub teleport_id: i32,
    pub position: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub relative_flags: i32,
}

impl Clientbound for PlayerPosition {
    const ID: i32 = clientbound::PLAYER_POSITION;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.teleport_id);
        self.position.iter().for_each(|&v| out.put_f64(v));
        [0.0; 3].iter().for_each(|&v: &f64| out.put_f64(v)); // velocity
        out.put_f32(self.yaw);
        out.put_f32(self.pitch);
        out.put_i32(self.relative_flags);
    }
}

/// Sets the permission level used by the vanilla client's argument suggestions.
pub struct EntityEvent {
    pub entity_id: i32,
    pub event: u8,
}

impl Clientbound for EntityEvent {
    const ID: i32 = clientbound::ENTITY_EVENT;
    fn write(&self, out: &mut BytesMut) {
        out.put_i32(self.entity_id);
        out.put_u8(self.event);
    }
}

/// Looks from the player's feet towards a position or entity anchor.
pub struct PlayerLookAt {
    pub position: [f64; 3],
    /// Entity id and whether to aim at its eyes. The position is the fallback.
    pub entity: Option<(i32, bool)>,
}

impl Clientbound for PlayerLookAt {
    const ID: i32 = clientbound::PLAYER_LOOK_AT;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(0); // feet
        self.position.iter().for_each(|&v| out.put_f64(v));
        out.put_bool(self.entity.is_some());
        if let Some((id, eyes)) = self.entity {
            out.put_varint(id);
            out.put_varint(i32::from(eyes));
        }
    }
}

pub struct PlayerAbilities {
    pub invulnerable: bool,
    pub flying: bool,
    pub can_fly: bool,
    pub instant_build: bool,
    pub fly_speed: f32,
    pub walk_speed: f32,
}

impl PlayerAbilities {
    pub fn for_game_mode(mode: GameMode) -> Self {
        let creative = mode == GameMode::Creative;
        let spectator = mode == GameMode::Spectator;
        Self {
            invulnerable: creative || spectator,
            flying: spectator,
            can_fly: creative || spectator,
            instant_build: creative,
            fly_speed: 0.05,
            walk_speed: 0.1,
        }
    }
}

impl Clientbound for PlayerAbilities {
    const ID: i32 = clientbound::PLAYER_ABILITIES;
    fn write(&self, out: &mut BytesMut) {
        let flags = u8::from(self.invulnerable)
            | u8::from(self.flying) << 1
            | u8::from(self.can_fly) << 2
            | u8::from(self.instant_build) << 3;
        out.put_u8(flags);
        out.put_f32(self.fly_speed);
        out.put_f32(self.walk_speed);
    }
}

/// One row of the tab list.
pub struct PlayerListEntry<'a> {
    pub uuid: Uuid,
    pub name: &'a str,
    /// Carries the skin, so other players can see it.
    pub properties: &'a [ProfileProperty],
    pub game_mode: GameMode,
    pub latency_ms: i32,
}

/// Adds players to the tab list. The client needs this before it can render a player entity.
pub struct PlayerInfoAdd<'a>(pub &'a [PlayerListEntry<'a>]);

impl Clientbound for PlayerInfoAdd<'_> {
    const ID: i32 = clientbound::PLAYER_INFO_UPDATE;
    fn write(&self, out: &mut BytesMut) {
        // Actions as a bit set: add player (0), game mode (2), listed (3), latency (4).
        out.put_u8(0b0001_1101);
        out.put_varint(self.0.len() as i32);
        for entry in self.0 {
            out.put_uuid(entry.uuid);
            out.put_string(entry.name);
            write_properties(out, entry.properties);
            out.put_varint(entry.game_mode as i32);
            out.put_bool(true);
            out.put_varint(entry.latency_ms);
        }
    }
}

pub struct PlayerInfoRemove<'a>(pub &'a [Uuid]);

impl Clientbound for PlayerInfoRemove<'_> {
    const ID: i32 = clientbound::PLAYER_INFO_REMOVE;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0.len() as i32);
        self.0.iter().for_each(|&uuid| out.put_uuid(uuid));
    }
}

pub struct AddEntity {
    pub entity_id: i32,
    pub uuid: Uuid,
    /// Network id in the `minecraft:entity_type` registry.
    pub kind: i32,
    pub position: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub head_yaw: f32,
    pub data: i32,
}

impl Clientbound for AddEntity {
    const ID: i32 = clientbound::ADD_ENTITY;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_uuid(self.uuid);
        out.put_varint(self.kind);
        self.position.iter().for_each(|&v| out.put_f64(v));
        // Velocity in vanilla's low precision format. A zero vector is one zero byte;
        // the full format can wait until something spawns moving.
        out.put_u8(0);
        out.put_u8(pack_angle(self.pitch));
        out.put_u8(pack_angle(self.yaw));
        out.put_u8(pack_angle(self.head_yaw));
        out.put_varint(self.data);
    }
}

pub struct RemoveEntities<'a>(pub &'a [i32]);

impl Clientbound for RemoveEntities<'_> {
    const ID: i32 = clientbound::REMOVE_ENTITIES;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0.len() as i32);
        self.0.iter().for_each(|&id| out.put_varint(id));
    }
}

/// Sets an entity's absolute position and rotation.
pub struct EntityPositionSync {
    pub entity_id: i32,
    pub position: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
}

impl Clientbound for EntityPositionSync {
    const ID: i32 = clientbound::ENTITY_POSITION_SYNC;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_varint(0); // a linear path: just the end position
        self.position.iter().for_each(|&v| out.put_f64(v));
        out.put_f32(self.yaw);
        out.put_f32(self.pitch);
        out.put_bool(self.on_ground);
    }
}

pub struct RotateHead {
    pub entity_id: i32,
    pub head_yaw: f32,
}

impl Clientbound for RotateHead {
    const ID: i32 = clientbound::ROTATE_HEAD;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_u8(pack_angle(self.head_yaw));
    }
}

pub struct SystemChat<'a> {
    pub text: &'a Text,
    /// Shows the message above the hotbar instead of in chat.
    pub overlay: bool,
}

impl Clientbound for SystemChat<'_> {
    const ID: i32 = clientbound::SYSTEM_CHAT;
    fn write(&self, out: &mut BytesMut) {
        self.text.to_nbt().write_network(out);
        out.put_bool(self.overlay);
    }
}

/// A player's chat message, as vanilla relays it from a player without a
/// chat session: unsigned, unfiltered and without decoration.
pub struct PlayerChat<'a> {
    /// Counts every `player_chat` this receiver has had; the client
    /// disconnects if one is skipped.
    pub global_index: i32,
    pub sender: Uuid,
    pub content: &'a str,
    /// Milliseconds since the Unix epoch.
    pub timestamp: i64,
    /// Network id in the `minecraft:chat_type` registry.
    pub chat_type: i32,
    /// Fills the sender slot of the chat type's decoration.
    pub sender_name: &'a Text,
    pub target_name: Option<&'a Text>,
    pub decorated_content: Option<&'a Text>,
}

impl Clientbound for PlayerChat<'_> {
    const ID: i32 = clientbound::PLAYER_CHAT;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.global_index);
        out.put_uuid(self.sender);
        out.put_varint(0); // the sender's chain index: unsigned chat has no chain
        out.put_bool(false); // no signature
        out.put_string(self.content);
        out.put_i64(self.timestamp);
        out.put_i64(0); // salt
        out.put_varint(0); // no last seen messages
        out.put_bool(self.decorated_content.is_some());
        if let Some(content) = self.decorated_content {
            content.to_nbt().write_network(out);
        }
        out.put_varint(0); // filter mask: pass through
        out.put_varint(self.chat_type + 1); // a registry reference, not an inline chat type
        self.sender_name.to_nbt().write_network(out);
        out.put_bool(self.target_name.is_some());
        if let Some(name) = self.target_name {
            name.to_nbt().write_network(out);
        }
    }
}

pub const AVATAR_MAIN_HAND: u8 = 15;
pub const AVATAR_MODEL_CUSTOMISATION: u8 = 16;

/// A value for one entity data slot. Each kind carries vanilla's serializer id.
#[derive(Clone, Copy, Debug)]
pub enum EntityData {
    Byte(u8),
    MainHand(MainHand),
}

/// Changes some of an entity's synced data.
pub struct SetEntityData<'a> {
    pub entity_id: i32,
    pub values: &'a [(u8, EntityData)],
}

impl Clientbound for SetEntityData<'_> {
    const ID: i32 = clientbound::SET_ENTITY_DATA;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        for &(slot, value) in self.values {
            out.put_u8(slot);
            match value {
                EntityData::Byte(byte) => {
                    out.put_varint(0);
                    out.put_u8(byte);
                }
                EntityData::MainHand(hand) => {
                    out.put_varint(42);
                    out.put_varint(hand as i32);
                }
            }
        }
        out.put_u8(0xff);
    }
}

pub struct KeepAlive(pub i64);

impl Clientbound for KeepAlive {
    const ID: i32 = clientbound::KEEP_ALIVE;
    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.0);
    }
}

pub struct Disconnect<'a>(pub &'a Text);

impl Clientbound for Disconnect<'_> {
    const ID: i32 = clientbound::DISCONNECT;
    fn write(&self, out: &mut BytesMut) {
        self.0.to_nbt().write_network(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A packet body without its id.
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

    // The expected bytes below come from vanilla 26.3's own stream codecs.

    #[test]
    fn light_update_matches_vanilla() {
        // Block light for section 0 of a world starting at y 0, after the
        // last torch in it went out: still sent as data, all zero.
        struct DarkSection;
        impl LightData for DarkSection {
            fn write_light(&self, out: &mut BytesMut) {
                out.put_bitset(&[0]);
                out.put_bitset(&[0b10]);
                out.put_bitset(&[0]);
                out.put_bitset(&[0]);
                out.put_varint(0);
                out.put_varint(1);
                out.put_varint(2048);
                out.put_bytes(0, 2048);
            }
        }
        let packet = LightUpdate {
            x: 0,
            z: 0,
            light: &DarkSection,
        };
        let mut expected = hex("0000000102000000018010");
        expected.extend([0; 2048]);
        assert_eq!(body(&packet), expected);
    }

    #[test]
    fn set_entity_data_matches_vanilla() {
        let values = [
            (AVATAR_MAIN_HAND, EntityData::MainHand(MainHand::Left)),
            (AVATAR_MODEL_CUSTOMISATION, EntityData::Byte(0x7f)),
        ];
        let packet = SetEntityData {
            entity_id: 5,
            values: &values,
        };
        assert_eq!(body(&packet), hex("050f2a0010007fff"));
    }

    #[test]
    fn signed_command_uses_the_vanilla_command_prefix() {
        // Captured with the vanilla 26.3 codec, including timestamp, salt,
        // empty argument signatures, and the last-seen acknowledgement.
        let packet = hex("08086d652068656c6c6f0000018bcfe56800000000000000002a000705000009");
        assert!(matches!(
            Serverbound::decode(&packet).unwrap(),
            Serverbound::ChatCommand(command) if command == "me hello"
        ));
    }

    #[test]
    fn unsigned_player_chat_matches_vanilla() {
        let name = Text::plain("Alice");
        let packet = PlayerChat {
            global_index: 3,
            sender: Uuid::from_u128(0xa0b1c2d3_e4f5_0617_2839_4a5b6c7d8e9f),
            content: "hello",
            timestamp: 1_700_000_000_000,
            chat_type: 0,
            sender_name: &name,
            target_name: None,
            decorated_content: None,
        };
        assert_eq!(
            body(&packet),
            hex(concat!(
                "03a0b1c2d3e4f5061728394a5b6c7d8e9f0000",
                "0568656c6c6f0000018bcfe568000000000000000000",
                "00000001080005416c69636500"
            ))
        );
    }
}
