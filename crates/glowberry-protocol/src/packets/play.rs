use bytes::{BufMut, BytesMut};
use glowberry_data::{
    SoundEventId, debug_subscription as debug,
    packets::play::{clientbound, serverbound},
};
use uuid::Uuid;

use crate::{
    Clientbound, DecodeError, Text, WriteExt,
    item::{ItemStack, StackCodec},
    nbt::{Compound, Tag},
    packets::{
        block::{
            self, BlockPos, Hand, JigsawGenerate, PickItemFromBlock, PickItemFromEntity,
            PlayerAction, PlayerInput, SetCommandBlock, SetJigsawBlock, SetStructureBlock, UseItem,
            UseItemOn,
        },
        common::{PackAnswer, Payload, read_click, read_cookie, read_payload},
        config::{ClientInformation, MainHand},
        inventory::{
            ContainerClick, ContainerClose, PlaceRecipe, RecipeBookChangeSettings,
            SetCreativeModeSlot,
        },
        login::{ProfileProperty, write_properties},
        split_id,
    },
};

pub use crate::packets::{entity::*, survival::*};

pub struct SetCamera(pub i32);

impl Clientbound for SetCamera {
    const ID: i32 = clientbound::SET_CAMERA;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0);
    }
}

#[derive(Debug)]
pub enum Serverbound {
    AcceptTeleportation(i32),
    ClientTickEnd,
    /// The latest subscription list replaces the previous one.
    DebugSubscriptions(DebugSubscriptions),
    MovePlayer(MovePlayer),
    MoveVehicle(VehiclePosition, bool),
    Chat(Box<ChatInput>),
    ChatAck(i32),
    ChatSession(Box<Session>),
    SignedCommand(Box<ChatInput>),
    ChatCommand(String),
    CommandSuggestion {
        id: i32,
        command: String,
    },
    PingRequest(i64),
    KeepAlive(i64),
    ChunkBatchReceived {
        chunks_per_tick: f32,
    },
    PlayerLoaded,
    ClientInformation(ClientInformation),
    SetCreativeModeSlot(SetCreativeModeSlot),
    SetCommandBlock(SetCommandBlock),
    SetStructureBlock(Box<SetStructureBlock>),
    SetJigsawBlock(Box<SetJigsawBlock>),
    TestInstance(Box<block::InstanceEdit>),
    SetTestBlock {
        pos: BlockPos,
        mode: glowberry_data::property::TestBlockAction,
        message: String,
    },
    TagQuery {
        transaction: i32,
        target: QueryTarget,
    },
    JigsawGenerate(JigsawGenerate),
    SetCommandMinecart {
        entity: i32,
        command: String,
        track_output: bool,
    },
    SelectBundle {
        slot: i32,
        index: i32,
    },
    ContainerClick(ContainerClick),
    ContainerSlotStateChanged {
        slot: i32,
        container_id: i32,
        enabled: bool,
    },
    ContainerButtonClick {
        container_id: i32,
        button: i32,
    },
    ContainerClose(i32),
    RenameItem(String),
    SignUpdate {
        pos: BlockPos,
        lines: Box<[String; 4]>,
        front: bool,
    },
    EditBook {
        slot: i32,
        pages: Vec<String>,
        title: Option<String>,
    },
    /// Primary and secondary powers requested in a beacon menu.
    SetBeacon([Option<i32>; 2]),
    /// The player picked a trade in a merchant menu.
    SelectTrade(i32),
    /// The client changed its selected hotbar slot.
    SetCarriedItem(i16),
    PlayerAction(PlayerAction),
    UseItemOn(UseItemOn),
    UseItem(UseItem),
    PickItemFromBlock(PickItemFromBlock),
    PickItemFromEntity(PickItemFromEntity),
    SpectatorAction(Option<i32>),
    TeleportToEntity(Uuid),
    Attack(i32),
    Punch,
    Interact {
        entity_id: i32,
        hand: Hand,
        /// Where the crosshair meets the entity, from its feet.
        location: [f64; 3],
        secondary: bool,
    },
    PlayerInput(PlayerInput),
    PaddleBoat([bool; 2]),
    /// `player_abilities`: the client started or stopped flying.
    PlayerAbilities {
        flying: bool,
    },
    /// `player_command`: sprinting, leaving a bed, opening a mount's
    /// inventory and so on.
    PlayerCommand(PlayerCommand),
    /// `change_game_mode`: selection from the game mode switcher.
    ChangeGameMode(GameMode),
    /// `change_difficulty`: requested difficulty id.
    ChangeDifficulty(u8),
    /// `lock_difficulty`: lock or unlock the world's difficulty.
    LockDifficulty(bool),
    /// `set_game_rule`: authorised client updates to one or more game rules.
    SetGameRule(Vec<(String, String)>),
    /// `client_command`: the death screen's respawn button, or a request
    /// for statistics or game rules.
    ClientCommand(ClientCommand),
    PlaceRecipe(PlaceRecipe),
    RecipeBookChangeSettings(RecipeBookChangeSettings),
    /// `recipe_book_seen_recipe`: the player looked at a highlighted entry,
    /// by display id.
    RecipeBookSeenRecipe(i32),
    SeenAdvancements(Option<String>),
    ResourcePack(PackAnswer),
    CookieResponse(super::common::Cookie),
    ModList,
    CustomPayload {
        channel: String,
        data: Vec<u8>,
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
    /// Whether vanilla takes this for a sign of life from the player. Moving
    /// and using a block are too, but only the game can tell whether a report
    /// moved them or a click was in reach.
    pub fn is_activity(&self) -> bool {
        matches!(
            self,
            Self::Attack(_)
                | Self::Chat(_)
                | Self::ChatCommand(_)
                | Self::ClientCommand(_)
                | Self::ContainerButtonClick { .. }
                | Self::ContainerClick(_)
                | Self::Interact { .. }
                | Self::PlaceRecipe(_)
                | Self::PlayerAction(_)
                | Self::PlayerCommand(_)
                | Self::PlayerInput(_)
                | Self::Punch
                | Self::SetCarriedItem(_)
                | Self::SignUpdate { .. }
                | Self::SignedCommand(_)
                | Self::SpectatorAction(_)
                | Self::UseItem(_)
        )
    }

    pub fn decode(body: &[u8]) -> Result<Self, DecodeError> {
        Self::decode_play(body, false)
    }

    /// Keep bounded custom payloads only when the game has a consumer.
    pub fn decode_play(body: &[u8], payloads: bool) -> Result<Self, DecodeError> {
        let (id, mut r) = split_id(body)?;
        let mut position = || Ok::<_, DecodeError>([r.f64()?, r.f64()?, r.f64()?]);
        let packet = match id {
            serverbound::ACCEPT_TELEPORTATION => {
                let id = r.varint()?;
                // The client echoes its position and rotation. The server has
                // already set both when issuing the teleport.
                r.bytes(32)?;
                Self::AcceptTeleportation(id)
            }
            serverbound::MOVE_VEHICLE => {
                let position = position()?;
                let rotation = [r.f32()?, r.f32()?];
                if position.iter().any(|v| !v.is_finite())
                    || rotation.iter().any(|v| !v.is_finite())
                {
                    return Err(DecodeError::Invalid("invalid vehicle movement"));
                }
                Self::MoveVehicle(VehiclePosition { position, rotation }, r.bool()?)
            }
            serverbound::CLIENT_TICK_END => Self::ClientTickEnd,
            serverbound::DEBUG_SUBSCRIPTION_REQUEST => {
                let count = r.varint()?;
                if !(0..=256).contains(&count) {
                    return Err(DecodeError::Invalid("invalid debug subscription count"));
                }
                let mut subscriptions = DebugSubscriptions::default();
                for _ in 0..count {
                    match r.varint()? {
                        debug::DEDICATED_SERVER_TICK_TIME => subscriptions.tick_chart = true,
                        debug::GAME_EVENT_LISTENERS => subscriptions.listeners = true,
                        debug::RAIDS => subscriptions.raids = true,
                        debug::STRUCTURES => subscriptions.structures = true,
                        debug::BEES => subscriptions.bees = true,
                        debug::BRAINS => subscriptions.brains = true,
                        debug::ENTITY_PATHS => subscriptions.paths = true,
                        debug::ENTITY_BLOCK_INTERSECTIONS => subscriptions.intersections = true,
                        debug::VILLAGE_SECTIONS => subscriptions.villages = true,
                        debug::BREEZES => subscriptions.breezes = true,
                        debug::BEE_HIVES => subscriptions.hives = true,
                        debug::REDSTONE_WIRE_ORIENTATIONS => subscriptions.wires = true,
                        debug::NEIGHBOR_UPDATES => subscriptions.neighbours = true,
                        debug::GAME_EVENTS => subscriptions.events = true,
                        _ => {}
                    }
                }
                Self::DebugSubscriptions(subscriptions)
            }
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
            serverbound::CHAT_ACK => Self::ChatAck(r.varint()?),
            serverbound::CHAT_SESSION_UPDATE => {
                let id = r.uuid()?;
                let expires = r.i64()?;
                let mut blob = |limit| {
                    let len = crate::item::read_len(&mut r, limit)?;
                    r.bytes(len).map(Box::from)
                };
                Self::ChatSession(Box::new(Session {
                    id,
                    expires,
                    key: blob(512)?,
                    proof: blob(4096)?,
                }))
            }
            serverbound::CHAT => Self::Chat(ChatInput::read(&mut r, false)?),
            serverbound::CHAT_COMMAND => Self::ChatCommand(r.string(32_767)?.to_owned()),
            serverbound::CHAT_COMMAND_SIGNED => Self::SignedCommand(ChatInput::read(&mut r, true)?),
            serverbound::COMMAND_SUGGESTION => Self::CommandSuggestion {
                id: r.varint()?,
                command: r.string(32500)?.to_owned(),
            },
            serverbound::PING_REQUEST => Self::PingRequest(r.i64()?),
            serverbound::KEEP_ALIVE => Self::KeepAlive(r.i64()?),
            serverbound::CHUNK_BATCH_RECEIVED => Self::ChunkBatchReceived {
                chunks_per_tick: r.f32()?,
            },
            serverbound::PLAYER_LOADED => Self::PlayerLoaded,
            serverbound::CLIENT_INFORMATION => {
                Self::ClientInformation(ClientInformation::read(&mut r)?)
            }
            serverbound::SET_COMMAND_BLOCK => Self::SetCommandBlock(SetCommandBlock::read(&mut r)?),
            serverbound::SET_STRUCTURE_BLOCK => {
                Self::SetStructureBlock(Box::new(SetStructureBlock::read(&mut r)?))
            }
            serverbound::TEST_INSTANCE_BLOCK_ACTION => {
                Self::TestInstance(Box::new(block::InstanceEdit::read(&mut r)?))
            }
            serverbound::SET_TEST_BLOCK => {
                use glowberry_data::property::TestBlockAction::*;
                let pos = BlockPos::read(&mut r)?;
                let mode = match r.varint()? {
                    0 => Start,
                    1 => Log,
                    2 => Fail,
                    3 => Accept,
                    _ => return Err(DecodeError::Invalid("unknown test block mode")),
                };
                Self::SetTestBlock {
                    pos,
                    mode,
                    message: r.string(32767)?.to_owned(),
                }
            }
            serverbound::BLOCK_ENTITY_TAG_QUERY => Self::TagQuery {
                transaction: r.varint()?,
                target: QueryTarget::Block(BlockPos::read(&mut r)?),
            },
            serverbound::ENTITY_TAG_QUERY => Self::TagQuery {
                transaction: r.varint()?,
                target: QueryTarget::Entity(r.varint()?),
            },
            serverbound::SET_JIGSAW_BLOCK => {
                Self::SetJigsawBlock(Box::new(SetJigsawBlock::read(&mut r)?))
            }
            serverbound::JIGSAW_GENERATE => Self::JigsawGenerate(JigsawGenerate::read(&mut r)?),
            serverbound::SET_COMMAND_MINECART => Self::SetCommandMinecart {
                entity: r.varint()?,
                command: r.string(32767)?.to_owned(),
                track_output: r.bool()?,
            },
            serverbound::SET_CREATIVE_MODE_SLOT => {
                Self::SetCreativeModeSlot(SetCreativeModeSlot::read(&mut r)?)
            }
            serverbound::CONTAINER_SLOT_STATE_CHANGED => Self::ContainerSlotStateChanged {
                slot: r.varint()?,
                container_id: r.varint()?,
                enabled: r.bool()?,
            },
            serverbound::CONTAINER_BUTTON_CLICK => Self::ContainerButtonClick {
                container_id: r.varint()?,
                button: r.varint()?,
            },
            serverbound::RENAME_ITEM => Self::RenameItem(r.string(32767)?.to_owned()),
            serverbound::SET_BEACON => Self::SetBeacon([
                r.bool()?.then(|| r.varint()).transpose()?,
                r.bool()?.then(|| r.varint()).transpose()?,
            ]),
            serverbound::SELECT_TRADE => Self::SelectTrade(r.varint()?),
            serverbound::BUNDLE_ITEM_SELECTED => Self::SelectBundle {
                slot: r.varint()?,
                index: r.varint()?,
            },
            serverbound::CONTAINER_CLICK => Self::ContainerClick(ContainerClick::read(&mut r)?),
            serverbound::CONTAINER_CLOSE => Self::ContainerClose(ContainerClose::read(&mut r)?.0),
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
            serverbound::PUNCH => Self::Punch,
            serverbound::SPECTATOR_ACTION => Self::SpectatorAction(match r.varint()? {
                0 => None,
                encoded => Some(encoded.wrapping_sub(1)),
            }),
            serverbound::TELEPORT_TO_ENTITY => Self::TeleportToEntity(r.uuid()?),
            serverbound::ATTACK => Self::Attack(r.varint()?),
            serverbound::INTERACT => {
                let entity_id = r.varint()?;
                let hand = Hand::read(&mut r)?;
                Self::Interact {
                    entity_id,
                    hand,
                    location: r.packed_vector()?,
                    secondary: r.bool()?,
                }
            }
            serverbound::PADDLE_BOAT => Self::PaddleBoat([r.bool()?, r.bool()?]),
            serverbound::PLAYER_INPUT => Self::PlayerInput(PlayerInput(r.u8()?)),
            serverbound::PLAYER_ABILITIES => Self::PlayerAbilities {
                flying: r.u8()? & 2 != 0,
            },
            serverbound::PLAYER_COMMAND => {
                // The player's own entity id comes first; vanilla ignores it.
                r.varint()?;
                let action = r.varint()?;
                let strength = r.varint()?;
                let action = match action {
                    0 => PlayerCommand::LeaveBed,
                    1 => PlayerCommand::StartSprinting,
                    2 => PlayerCommand::StopSprinting,
                    3 => PlayerCommand::Jump(strength.clamp(0, 100) as u8),
                    5 => PlayerCommand::OpenInventory,
                    4 => PlayerCommand::Other,
                    6 => PlayerCommand::StartGliding,
                    _ => return Err(DecodeError::Invalid("player command action")),
                };
                Self::PlayerCommand(action)
            }
            serverbound::CHANGE_GAME_MODE => Self::ChangeGameMode(
                GameMode::from_id(r.varint()?).ok_or(DecodeError::Invalid("unknown game mode"))?,
            ),
            serverbound::CHANGE_DIFFICULTY => Self::ChangeDifficulty(r.u8()?),
            serverbound::LOCK_DIFFICULTY => Self::LockDifficulty(r.bool()?),
            serverbound::SET_GAME_RULE => {
                let count = crate::item::read_len(&mut r, 256)?;
                let mut entries = Vec::with_capacity(count);
                for _ in 0..count {
                    let key = r.string(256)?.to_owned();
                    let value = r.string(256)?.to_owned();
                    entries.push((key, value));
                }
                Self::SetGameRule(entries)
            }
            serverbound::CLIENT_COMMAND => Self::ClientCommand(match r.varint()? {
                0 => ClientCommand::Respawn,
                1 => ClientCommand::RequestStats,
                2 => ClientCommand::RequestGameRules,
                _ => return Err(DecodeError::Invalid("client command action")),
            }),
            serverbound::SIGN_UPDATE => {
                let pos = BlockPos::from_packed(r.i64()?);
                let mut lines = Box::<[String; 4]>::default();
                for line in &mut *lines {
                    *line = r.string(384)?.to_owned();
                }
                let front = match r.varint()? {
                    0 => false,
                    1 => true,
                    _ => return Err(DecodeError::Invalid("sign side")),
                };
                Self::SignUpdate { pos, lines, front }
            }
            serverbound::EDIT_BOOK => {
                let slot = r.varint()?;
                let count = crate::item::read_len(&mut r, 100)?;
                let pages = (0..count)
                    .map(|_| r.string(1024).map(str::to_owned))
                    .collect::<Result<_, _>>()?;
                let title = r
                    .bool()?
                    .then(|| r.string(32).map(str::to_owned))
                    .transpose()?;
                Self::EditBook { slot, pages, title }
            }
            serverbound::PLACE_RECIPE => Self::PlaceRecipe(PlaceRecipe::read(&mut r)?),
            serverbound::RECIPE_BOOK_CHANGE_SETTINGS => {
                Self::RecipeBookChangeSettings(RecipeBookChangeSettings::read(&mut r)?)
            }
            serverbound::SEEN_ADVANCEMENTS => Self::SeenAdvancements(match r.varint()? {
                0 => Some(r.string(32767)?.to_owned()),
                1 => None,
                _ => return Err(DecodeError::Invalid("invalid advancement action")),
            }),
            serverbound::RECIPE_BOOK_SEEN_RECIPE => Self::RecipeBookSeenRecipe(r.varint()?),
            serverbound::CUSTOM_PAYLOAD => match read_payload(&mut r)? {
                Payload::ModList => Self::ModList,
                Payload::Custom(channel, data) if payloads => Self::CustomPayload {
                    channel: channel.to_owned(),
                    data: data.to_vec(),
                },
                _ => Self::Other(id),
            },
            serverbound::RESOURCE_PACK => Self::ResourcePack(PackAnswer::read(&mut r)?),
            serverbound::COOKIE_RESPONSE => Self::CookieResponse(read_cookie(&mut r)?),
            serverbound::CUSTOM_CLICK_ACTION => {
                read_click(&mut r)?;
                Self::Other(id)
            }
            // The packet table is contiguous. Unsupported vanilla packets are discarded.
            other if other <= serverbound::CUSTOM_CLICK_ACTION => return Ok(Self::Other(other)),
            _ => return Err(DecodeError::Invalid("unknown play packet")),
        };
        r.finish()?;
        if let Self::MovePlayer(movement) = &packet
            && (movement
                .position
                .is_some_and(|pos| pos.iter().any(|v| !v.is_finite()))
                || movement
                    .rotation
                    .is_some_and(|rot| rot.iter().any(|v| !v.is_finite())))
        {
            return Err(DecodeError::Invalid("invalid player movement"));
        }
        Ok(packet)
    }
}

mod chat;
pub use chat::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerCommand {
    OpenInventory,
    LeaveBed,
    StartSprinting,
    StopSprinting,
    Jump(u8),
    StartGliding,
    /// Ending a mount jump.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientCommand {
    Respawn,
    RequestStats,
    RequestGameRules,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameMode {
    Survival = 0,
    Creative = 1,
    Adventure = 2,
    Spectator = 3,
}

impl GameMode {
    pub const ALL: [GameMode; 4] = [
        GameMode::Survival,
        GameMode::Creative,
        GameMode::Adventure,
        GameMode::Spectator,
    ];

    pub fn from_id(id: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|&mode| mode as i32 == id)
    }

    /// The name commands and `server.properties` use.
    pub fn name(self) -> &'static str {
        match self {
            GameMode::Survival => "survival",
            GameMode::Creative => "creative",
            GameMode::Adventure => "adventure",
            GameMode::Spectator => "spectator",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }

    /// Creative and spectator players don't take damage or get hungry.
    pub fn is_invulnerable(self) -> bool {
        matches!(self, GameMode::Creative | GameMode::Spectator)
    }

    /// Adventure and spectator players can't place or break blocks freely.
    pub fn may_build(self) -> bool {
        matches!(self, GameMode::Survival | GameMode::Creative)
    }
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
    pub game_mode: GameMode,
    pub previous_game_mode: Option<GameMode>,
    pub is_flat: bool,
    pub last_death: Option<(&'a str, BlockPos)>,
    pub portal_cooldown: i32,
    pub sea_level: i32,
}

impl SpawnInfo<'_> {
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.dimension_type);
        out.put_string(self.dimension);
        out.put_varint(self.game_mode as i32);
        // Optional VarInt: 0 for none, otherwise id + 1.
        out.put_varint(self.previous_game_mode.map_or(0, |mode| mode as i32 + 1));
        out.put_bool(self.is_flat);
        out.put_bool(self.last_death.is_some());
        if let Some((dimension, pos)) = self.last_death {
            out.put_string(dimension);
            out.put_i64(pos.packed());
        }
        out.put_varint(self.portal_cooldown);
        out.put_varint(self.sea_level);
    }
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
        self.spawn.write(out);
        out.put_bool(self.online_mode);
        out.put_bool(self.enforces_secure_chat);
    }
}

/// `respawn`: resets the player into a world after death or a dimension change.
pub struct Respawn<'a> {
    pub spawn: SpawnInfo<'a>,
    /// Bitmask of `KEEP_*` flags controlling what client state survives the respawn.
    pub data_to_keep: u8,
}

impl Respawn<'_> {
    pub const KEEP_ATTRIBUTE_MODIFIERS: u8 = 1;
    pub const KEEP_ENTITY_DATA: u8 = 2;
    pub const KEEP_ALL_DATA: u8 = Self::KEEP_ATTRIBUTE_MODIFIERS | Self::KEEP_ENTITY_DATA;
}

impl Clientbound for Respawn<'_> {
    const ID: i32 = clientbound::RESPAWN;

    fn write(&self, out: &mut BytesMut) {
        self.spawn.write(out);
        out.put_u8(self.data_to_keep);
    }
}

/// The tags as they are now, for clients already playing.
pub struct UpdateTags;

impl Clientbound for UpdateTags {
    const ID: i32 = clientbound::UPDATE_TAGS;
    fn write(&self, out: &mut BytesMut) {
        super::config::UpdateTags.write(out);
    }
}

/// The `minecraft:brand` plugin message, play phase edition.
pub struct ChangeDifficulty {
    pub difficulty: u8,
    pub locked: bool,
}

impl Clientbound for ChangeDifficulty {
    const ID: i32 = clientbound::CHANGE_DIFFICULTY;
    fn write(&self, out: &mut BytesMut) {
        out.put_u8(self.difficulty);
        out.put_bool(self.locked);
    }
}

pub struct CustomPayload<'a> {
    pub channel: &'a str,
    pub data: &'a [u8],
}

impl Clientbound for CustomPayload<'_> {
    const ID: i32 = clientbound::CUSTOM_PAYLOAD;
    fn write(&self, out: &mut BytesMut) {
        out.put_string(self.channel);
        out.extend_from_slice(self.data);
    }
}

pub struct OpenSignEditor {
    pub pos: BlockPos,
    pub front: bool,
}

impl Clientbound for OpenSignEditor {
    const ID: i32 = clientbound::OPEN_SIGN_EDITOR;
    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.pos.packed());
        out.put_varint(i32::from(self.front));
    }
}

pub struct OpenBook(pub Hand);

impl Clientbound for OpenBook {
    const ID: i32 = clientbound::OPEN_BOOK;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(i32::from(self.0 == Hand::Off));
    }
}

pub struct BlockEntityUpdate<'a> {
    pub pos: BlockPos,
    pub kind: i32,
    pub tag: &'a crate::nbt::Tag,
}

impl Clientbound for BlockEntityUpdate<'_> {
    const ID: i32 = clientbound::BLOCK_ENTITY_DATA;
    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.pos.packed());
        out.put_varint(self.kind);
        self.tag.write_network(out);
    }
}

#[derive(Debug)]
pub enum QueryTarget {
    Block(BlockPos),
    Entity(i32),
}

/// The debug screen distinguishes an absent block entity (an end tag)
/// from a missing entity (no reply).
pub struct TagQuery {
    pub transaction: i32,
    pub data: Option<Tag>,
}

impl Clientbound for TagQuery {
    const ID: i32 = clientbound::TAG_QUERY;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.transaction);
        if let Some(data) = &self.data {
            data.write_network(out);
        } else {
            out.put_u8(0);
        }
    }
}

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
    NoRespawnBlockAvailable = 0,
    StartRaining = 1,
    StopRaining = 2,
    ChangeGameMode = 3,
    WinGame = 4,
    ArrowHitSound = 6,
    RainLevelChange = 7,
    ThunderLevelChange = 8,
    PufferfishSting = 9,
    ElderGuardian = 10,
    /// Whether the death screen is skipped: 1 skips it.
    ImmediateRespawn = 11,
    LimitedCrafting = 12,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Statistic {
    pub family: u8,
    pub id: u16,
    pub value: i32,
}

pub struct AwardStats<'a>(pub &'a [Statistic]);

impl Clientbound for AwardStats<'_> {
    const ID: i32 = clientbound::AWARD_STATS;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0.len() as i32);
        for stat in self.0 {
            out.put_varint(stat.family.into());
            out.put_varint(stat.id.into());
            out.put_varint(stat.value);
        }
    }
}

/// Vanilla's `set_time`: game time plus per-clock network state.
pub struct SetTime<'a> {
    pub game_time: i64,
    /// `(world_clock_id, total_ticks, partial_tick, rate)`.
    pub clocks: &'a [(i32, i64, f32, f32)],
}

impl Clientbound for SetTime<'_> {
    const ID: i32 = clientbound::SET_TIME;
    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.game_time);
        out.put_varint(self.clocks.len() as i32);
        for &(clock_id, total_ticks, partial_tick, rate) in self.clocks {
            out.put_varint(clock_id);
            out.put_varlong(total_ticks);
            out.put_f32(partial_tick);
            out.put_f32(rate);
        }
    }
}

/// How fast the client should run what it animates, and whether that stands
/// still.
pub struct TickingState {
    /// Ticks per second.
    pub rate: f32,
    pub frozen: bool,
}

impl Clientbound for TickingState {
    const ID: i32 = clientbound::TICKING_STATE;
    fn write(&self, out: &mut BytesMut) {
        out.put_f32(self.rate);
        out.put_bool(self.frozen);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DebugSubscriptions {
    pub tick_chart: bool,
    pub hives: bool,
    pub bees: bool,
    pub brains: bool,
    pub paths: bool,
    pub intersections: bool,
    pub villages: bool,
    pub breezes: bool,
    pub structures: bool,
    pub raids: bool,
    pub listeners: bool,
    pub neighbours: bool,
    pub wires: bool,
    pub events: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct HiveValue {
    pub block: u16,
    pub occupants: usize,
    pub honey: u8,
    pub smoked: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct BreezeValue {
    pub target: Option<i32>,
    pub jump: Option<BlockPos>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct BeeValue {
    pub home: Option<BlockPos>,
    pub flower: Option<BlockPos>,
    pub travel: u16,
}

pub struct DebugBee(pub i32, pub BeeValue);

impl Clientbound for DebugBee {
    const ID: i32 = clientbound::DEBUG_ENTITY_VALUE;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0);
        out.put_varint(debug::BEES);
        out.put_bool(true);
        for pos in [self.1.home, self.1.flower] {
            out.put_bool(pos.is_some());
            if let Some(pos) = pos {
                out.put_i64(pos.packed());
            }
        }
        out.put_varint(self.1.travel.into());
        out.put_varint(0); // No blacklisted hives.
    }
}

#[derive(PartialEq)]
pub struct BrainValue {
    pub name: String,
    pub profession: &'static str,
    pub xp: i32,
    pub health: f32,
    pub max_health: f32,
    pub inventory: String,
    pub wants_golem: bool,
    pub activity: String,
    pub memories: Vec<String>,
    pub gossips: Vec<String>,
    pub sites: Vec<BlockPos>,
    pub potential: Option<BlockPos>,
}

pub struct DebugBrain<'a>(pub i32, pub &'a BrainValue);

impl Clientbound for DebugBrain<'_> {
    const ID: i32 = clientbound::DEBUG_ENTITY_VALUE;

    fn write(&self, out: &mut BytesMut) {
        let brain = self.1;
        out.put_varint(self.0);
        out.put_varint(debug::BRAINS);
        out.put_bool(true);
        out.put_string(&brain.name);
        out.put_string(brain.profession);
        out.put_i32(brain.xp);
        out.put_f32(brain.health);
        out.put_f32(brain.max_health);
        out.put_string(&brain.inventory);
        out.put_bool(brain.wants_golem);
        out.put_i32(-1); // Villagers have no anger level.
        out.put_varint(1);
        out.put_string(&brain.activity);
        out.put_varint(0); // No separate behaviour list.
        for lines in [&brain.memories, &brain.gossips] {
            out.put_varint(lines.len() as i32);
            for line in lines {
                out.put_string(line);
            }
        }
        out.put_varint(brain.sites.len() as i32);
        for pos in &brain.sites {
            out.put_i64(pos.packed());
        }
        out.put_varint(i32::from(brain.potential.is_some()));
        if let Some(pos) = brain.potential {
            out.put_i64(pos.packed());
        }
    }
}

#[derive(Clone, Copy)]
pub struct DebugWire(pub BlockPos, pub u8);

impl Clientbound for DebugWire {
    const ID: i32 = clientbound::DEBUG_BLOCK_VALUE;

    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.0.packed());
        out.put_varint(debug::REDSTONE_WIRE_ORIENTATIONS);
        out.put_bool(true);
        out.put_u8(self.1);
    }
}

pub struct DebugVillage(pub BlockPos, pub bool);

impl Clientbound for DebugVillage {
    const ID: i32 = clientbound::DEBUG_BLOCK_VALUE;

    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.0.packed());
        out.put_varint(debug::VILLAGE_SECTIONS);
        out.put_bool(self.1);
    }
}

#[derive(Clone, Copy)]
pub enum Intersection {
    Block,
    Fluid,
    Air,
}

pub struct DebugIntersection(pub BlockPos, pub Intersection);

impl Clientbound for DebugIntersection {
    const ID: i32 = clientbound::DEBUG_BLOCK_VALUE;

    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.0.packed());
        out.put_varint(debug::ENTITY_BLOCK_INTERSECTIONS);
        out.put_bool(true);
        out.put_varint(self.1 as i32);
    }
}

pub struct DebugPath<'a>(pub i32, pub Option<&'a PathValue>);

pub struct PathValue {
    pub target: BlockPos,
    pub cursor: u16,
    pub nodes: Box<[(BlockPos, f32)]>,
    pub flying: bool,
    pub tolerance: f32,
    pub remaining: u8,
}

impl Clientbound for DebugPath<'_> {
    const ID: i32 = clientbound::DEBUG_ENTITY_VALUE;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0);
        out.put_varint(debug::ENTITY_PATHS);
        out.put_bool(self.1.is_some());
        let Some(path) = self.1 else { return };
        out.put_bool(path.nodes.last().is_some_and(|n| n.0 == path.target));
        out.put_i32(path.cursor.into());
        out.put_i64(path.target.packed());
        out.put_varint(path.nodes.len() as i32);
        // The route survives the search. Its frontier, penalties and scores do not.
        let node = |out: &mut BytesMut, pos: BlockPos, distance: f32, expanded: bool, kind: i32| {
            out.put_i32(pos.x);
            out.put_i32(pos.y);
            out.put_i32(pos.z);
            out.put_f32(distance);
            out.put_f32(0.);
            out.put_bool(expanded);
            out.put_varint(kind);
            out.put_f32(0.);
        };
        for &(pos, distance) in &path.nodes {
            node(out, pos, distance, true, if path.flying { 1 } else { 2 });
        }
        out.put_varint(0);
        out.put_varint(0);
        out.put_varint(1);
        node(out, path.target, 0., false, 0);
        out.put_f32(path.tolerance);
        out.put_varint(path.remaining.into());
    }
}

pub struct DebugBreeze(pub i32, pub BreezeValue);

impl Clientbound for DebugBreeze {
    const ID: i32 = clientbound::DEBUG_ENTITY_VALUE;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0);
        out.put_varint(debug::BREEZES);
        out.put_bool(true);
        out.put_bool(self.1.target.is_some());
        if let Some(id) = self.1.target {
            out.put_varint(id);
        }
        out.put_bool(self.1.jump.is_some());
        if let Some(pos) = self.1.jump {
            out.put_i64(pos.packed());
        }
    }
}

pub struct DebugRaids<'a> {
    pub x: i32,
    pub z: i32,
    pub centres: &'a [BlockPos],
}

impl Clientbound for DebugRaids<'_> {
    const ID: i32 = clientbound::DEBUG_CHUNK_VALUE;

    fn write(&self, out: &mut BytesMut) {
        out.put_i32(self.z);
        out.put_i32(self.x);
        out.put_varint(debug::RAIDS);
        out.put_bool(true);
        out.put_varint(self.centres.len() as i32);
        for centre in self.centres {
            out.put_i64(centre.packed());
        }
    }
}

pub struct DebugStructure {
    pub bounds: [BlockPos; 2],
    pub pieces: Vec<[BlockPos; 2]>,
}

pub struct DebugStructures {
    pub x: i32,
    pub z: i32,
    pub starts: Vec<DebugStructure>,
}

impl Clientbound for DebugStructures {
    const ID: i32 = clientbound::DEBUG_CHUNK_VALUE;

    fn write(&self, out: &mut BytesMut) {
        out.put_i32(self.z);
        out.put_i32(self.x);
        out.put_varint(debug::STRUCTURES);
        out.put_bool(true);
        out.put_varint(self.starts.len() as i32);
        for start in &self.starts {
            for pos in start.bounds {
                out.put_i64(pos.packed());
            }
            out.put_varint(start.pieces.len() as i32);
            for (index, piece) in start.pieces.iter().enumerate() {
                for pos in piece {
                    out.put_i64(pos.packed());
                }
                out.put_bool(index == 0);
            }
        }
    }
}

#[derive(Clone, Copy)]
pub struct BlockListener(pub BlockPos, pub u8);

impl Clientbound for BlockListener {
    const ID: i32 = clientbound::DEBUG_BLOCK_VALUE;

    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.0.packed());
        write_listener(out, self.1);
    }
}

#[derive(Clone, Copy)]
pub struct EntityListener(pub i32, pub u8);

impl Clientbound for EntityListener {
    const ID: i32 = clientbound::DEBUG_ENTITY_VALUE;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0);
        write_listener(out, self.1);
    }
}

fn write_listener(out: &mut BytesMut, range: u8) {
    out.put_varint(debug::GAME_EVENT_LISTENERS);
    out.put_bool(true);
    out.put_varint(range.into());
}

pub struct DebugHive(pub BlockPos, pub Option<HiveValue>);

impl Clientbound for DebugHive {
    const ID: i32 = clientbound::DEBUG_BLOCK_VALUE;

    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.0.packed());
        out.put_varint(debug::BEE_HIVES);
        out.put_bool(self.1.is_some());
        if let Some(hive) = self.1 {
            out.put_varint(hive.block.into());
            out.put_varint(hive.occupants as i32);
            out.put_varint(hive.honey.into());
            out.put_bool(hive.smoked);
        }
    }
}

#[derive(Clone, Copy)]
pub enum DebugEvent {
    Neighbour(BlockPos),
    Game(u16, [f64; 3]),
}

impl DebugSubscriptions {
    pub fn accepts(self, event: DebugEvent) -> bool {
        match event {
            DebugEvent::Neighbour(_) => self.neighbours,
            DebugEvent::Game(..) => self.events,
        }
    }
}

impl Clientbound for DebugEvent {
    const ID: i32 = clientbound::DEBUG_EVENT;

    fn write(&self, out: &mut BytesMut) {
        match *self {
            Self::Neighbour(pos) => {
                out.put_varint(debug::NEIGHBOR_UPDATES);
                out.put_i64(pos.packed());
            }
            Self::Game(id, position) => {
                out.put_varint(debug::GAME_EVENTS);
                out.put_varint(id.into());
                for coordinate in position {
                    out.put_f64(coordinate);
                }
            }
        }
    }
}

/// Total, tick work, tasks between ticks and idle time, in nanoseconds.
pub struct TickSample(pub [u64; 4]);

impl Clientbound for TickSample {
    const ID: i32 = clientbound::DEBUG_SAMPLE;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(4);
        for nanos in self.0 {
            out.put_u64(nanos);
        }
        out.put_varint(0);
    }
}

/// How many ticks a frozen client should run.
pub struct TickingStep(pub i32);

impl Clientbound for TickingStep {
    const ID: i32 = clientbound::TICKING_STEP;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0);
    }
}

/// Vanilla's `set_default_spawn_position`: `GlobalPos` + yaw and pitch.
pub struct SetDefaultSpawnPosition<'a> {
    pub dimension: &'a str,
    pub pos: BlockPos,
    pub yaw: f32,
    pub pitch: f32,
}

impl Clientbound for SetDefaultSpawnPosition<'_> {
    const ID: i32 = clientbound::SET_DEFAULT_SPAWN_POSITION;
    fn write(&self, out: &mut BytesMut) {
        out.put_string(self.dimension);
        out.put_i64(self.pos.packed());
        out.put_f32(self.yaw);
        out.put_f32(self.pitch);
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

/// The view distance, after it changes on a running server.
pub struct SetChunkCacheRadius(pub i32);

impl Clientbound for SetChunkCacheRadius {
    const ID: i32 = clientbound::SET_CHUNK_CACHE_RADIUS;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0);
    }
}

/// The simulation distance, after it changes on a running server.
pub struct SetSimulationDistance(pub i32);

impl Clientbound for SetSimulationDistance {
    const ID: i32 = clientbound::SET_SIMULATION_DISTANCE;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0);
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

/// The biomes of whole chunks that clients already have, as `x` and `z` and
/// every section's container from the bottom up.
pub struct ChunksBiomes<'a> {
    pub chunks: &'a [((i32, i32), &'a [u8])],
}

impl Clientbound for ChunksBiomes<'_> {
    const ID: i32 = clientbound::CHUNKS_BIOMES;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.chunks.len() as i32);
        for ((x, z), biomes) in self.chunks {
            out.put_i32(*z);
            out.put_i32(*x);
            out.put_varint(biomes.len() as i32);
            out.put_slice(biomes);
        }
    }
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

impl PlayerPosition {
    /// Yaw and pitch relative to the client's current view.
    pub const KEEP_ROTATION: i32 = 0b11 << 3;
    /// All three velocity components relative to the client's current motion.
    pub const KEEP_VELOCITY: i32 = 0b111 << 5;
    /// The velocity turns with the view.
    pub const TURN_VELOCITY: i32 = 1 << 8;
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

/// Applies the cooldown group shared by both hands.
pub struct Cooldown<'a> {
    pub group: &'a str,
    pub ticks: i32,
}

impl Clientbound for Cooldown<'_> {
    const ID: i32 = clientbound::COOLDOWN;
    fn write(&self, out: &mut BytesMut) {
        out.put_string(self.group);
        out.put_varint(self.ticks);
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

/// Looks from the player's eyes or feet towards a position or entity anchor.
pub struct PlayerLookAt {
    pub from_eyes: bool,
    pub position: [f64; 3],
    /// Entity id and whether to aim at its eyes. The position is the fallback.
    pub entity: Option<(i32, bool)>,
}

impl Clientbound for PlayerLookAt {
    const ID: i32 = clientbound::PLAYER_LOOK_AT;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(i32::from(self.from_eyes));
        self.position.iter().for_each(|&v| out.put_f64(v));
        out.put_bool(self.entity.is_some());
        if let Some((id, eyes)) = self.entity {
            out.put_varint(id);
            out.put_varint(i32::from(eyes));
        }
    }
}

/// Turns the player, each angle either to a value or by one.
pub struct PlayerRotation {
    pub angles: [f32; 2],
    pub relative: [bool; 2],
}

impl Clientbound for PlayerRotation {
    const ID: i32 = clientbound::PLAYER_ROTATION;
    fn write(&self, out: &mut BytesMut) {
        for (angle, relative) in self.angles.into_iter().zip(self.relative) {
            out.put_f32(angle);
            out.put_bool(relative);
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
    pub session: Option<&'a Session>,
}

/// Adds players to the tab list. The client needs this before it can render a player entity.
pub struct PlayerInfoAdd<'a>(pub &'a [PlayerListEntry<'a>]);

impl Clientbound for PlayerInfoAdd<'_> {
    const ID: i32 = clientbound::PLAYER_INFO_UPDATE;
    fn write(&self, out: &mut BytesMut) {
        // Actions as a bit set: add player (0), game mode (2), listed (3), latency (4).
        let sessions = self.0.iter().any(|entry| entry.session.is_some());
        out.put_u8(0b0001_1101 | ((sessions as u8) << 1));
        out.put_varint(self.0.len() as i32);
        for entry in self.0 {
            out.put_uuid(entry.uuid);
            out.put_string(entry.name);
            write_properties(out, entry.properties);
            if sessions {
                write_session(out, entry.session);
            }
            out.put_varint(entry.game_mode as i32);
            out.put_bool(true);
            out.put_varint(entry.latency_ms);
        }
    }
}

/// Changes players' game modes in the tab list, which also decides what
/// the client lets each of them do.
pub struct PlayerInfoGameMode<'a>(pub &'a [(Uuid, GameMode)]);

impl Clientbound for PlayerInfoGameMode<'_> {
    const ID: i32 = clientbound::PLAYER_INFO_UPDATE;
    fn write(&self, out: &mut BytesMut) {
        // Only the game mode action (bit 2).
        out.put_u8(0b0000_0100);
        out.put_varint(self.0.len() as i32);
        for &(uuid, mode) in self.0 {
            out.put_uuid(uuid);
            out.put_varint(mode as i32);
        }
    }
}

/// Updates tab-list latency (ping bars) for players already listed.
pub struct PlayerInfoLatency<'a>(pub &'a [(Uuid, i32)]);

impl Clientbound for PlayerInfoLatency<'_> {
    const ID: i32 = clientbound::PLAYER_INFO_UPDATE;
    fn write(&self, out: &mut BytesMut) {
        // Only the latency action (bit 4).
        out.put_u8(0b0001_0000);
        out.put_varint(self.0.len() as i32);
        for &(uuid, latency_ms) in self.0 {
            out.put_uuid(uuid);
            out.put_varint(latency_ms);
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
    /// Blocks per tick.
    pub velocity: [f64; 3],
}

impl Clientbound for AddEntity {
    const ID: i32 = clientbound::ADD_ENTITY;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_uuid(self.uuid);
        out.put_varint(self.kind);
        self.position.iter().for_each(|&v| out.put_f64(v));
        out.put_packed_velocity(self.velocity);
        out.put_u8(pack_angle(self.pitch));
        out.put_u8(pack_angle(self.yaw));
        out.put_u8(pack_angle(self.head_yaw));
        out.put_varint(self.data);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct VehiclePosition {
    pub position: [f64; 3],
    pub rotation: [f32; 2],
}

impl Clientbound for VehiclePosition {
    const ID: i32 = clientbound::MOVE_VEHICLE;

    fn write(&self, out: &mut BytesMut) {
        for coordinate in self.position {
            out.put_f64(coordinate);
        }
        for angle in self.rotation {
            out.put_f32(angle);
        }
    }
}

pub struct SetEntityLink {
    pub entity: i32,
    pub holder: i32,
}

impl Clientbound for SetEntityLink {
    const ID: i32 = clientbound::SET_ENTITY_LINK;
    fn write(&self, out: &mut BytesMut) {
        out.put_i32(self.entity);
        out.put_i32(self.holder);
    }
}

pub struct SetPassengers<'a> {
    pub vehicle: i32,
    pub passengers: &'a [i32],
}

impl Clientbound for SetPassengers<'_> {
    const ID: i32 = clientbound::SET_PASSENGERS;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.vehicle);
        out.put_varint(self.passengers.len() as i32);
        for &id in self.passengers {
            out.put_varint(id);
        }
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
pub struct EntityPositionSync<'a> {
    pub entity_id: i32,
    pub path: PositionPath<'a>,
    pub yaw: f32,
    pub pitch: f32,
    pub head_yaw: f32,
    pub on_ground: bool,
}

impl Clientbound for EntityPositionSync<'_> {
    const ID: i32 = clientbound::ENTITY_POSITION_SYNC;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        self.path.write(out);
        out.put_f32(self.yaw);
        out.put_f32(self.pitch);
        out.put_f32(self.head_yaw);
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

pub struct DisguisedChat<'a> {
    pub content: &'a Text,
    pub chat_type: i32,
    pub sender_name: &'a Text,
}

impl Clientbound for DisguisedChat<'_> {
    const ID: i32 = clientbound::DISGUISED_CHAT;
    fn write(&self, out: &mut BytesMut) {
        self.content.to_nbt().write_network(out);
        out.put_varint(self.chat_type + 1);
        self.sender_name.to_nbt().write_network(out);
        out.put_bool(false); // No target name for incoming messages.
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

/// The text above and below the player list.
pub struct TabList<'a> {
    pub header: &'a Text,
    pub footer: &'a Text,
}

impl Clientbound for TabList<'_> {
    const ID: i32 = clientbound::TAB_LIST;
    fn write(&self, out: &mut BytesMut) {
        self.header.to_nbt().write_network(out);
        self.footer.to_nbt().write_network(out);
    }
}

pub struct SetTitleText<'a>(pub &'a Text);

impl Clientbound for SetTitleText<'_> {
    const ID: i32 = clientbound::SET_TITLE_TEXT;
    fn write(&self, out: &mut BytesMut) {
        self.0.to_nbt().write_network(out);
    }
}

pub struct SetSubtitleText<'a>(pub &'a Text);

impl Clientbound for SetSubtitleText<'_> {
    const ID: i32 = clientbound::SET_SUBTITLE_TEXT;
    fn write(&self, out: &mut BytesMut) {
        self.0.to_nbt().write_network(out);
    }
}

pub struct SetActionBarText<'a>(pub &'a Text);

impl Clientbound for SetActionBarText<'_> {
    const ID: i32 = clientbound::SET_ACTION_BAR_TEXT;
    fn write(&self, out: &mut BytesMut) {
        self.0.to_nbt().write_network(out);
    }
}

pub struct SetTitlesAnimation {
    pub fade_in: i32,
    pub stay: i32,
    pub fade_out: i32,
}

impl Clientbound for SetTitlesAnimation {
    const ID: i32 = clientbound::SET_TITLES_ANIMATION;
    fn write(&self, out: &mut BytesMut) {
        out.put_i32(self.fade_in);
        out.put_i32(self.stay);
        out.put_i32(self.fade_out);
    }
}

pub struct ClearTitles {
    pub reset: bool,
}

impl Clientbound for ClearTitles {
    const ID: i32 = clientbound::CLEAR_TITLES;
    fn write(&self, out: &mut BytesMut) {
        out.put_bool(self.reset);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum SoundSource {
    Master = 0,
    Music = 1,
    Records = 2,
    Weather = 3,
    Blocks = 4,
    Hostile = 5,
    Neutral = 6,
    Players = 7,
    Ambient = 8,
    Voice = 9,
    Ui = 10,
}

impl SoundSource {
    pub const COMMAND_NAMES: [(&'static str, Self); 11] = [
        ("master", Self::Master),
        ("music", Self::Music),
        ("record", Self::Records),
        ("weather", Self::Weather),
        ("block", Self::Blocks),
        ("hostile", Self::Hostile),
        ("neutral", Self::Neutral),
        ("player", Self::Players),
        ("ambient", Self::Ambient),
        ("voice", Self::Voice),
        ("ui", Self::Ui),
    ];

    pub fn parse(name: &str) -> Option<Self> {
        Self::COMMAND_NAMES
            .iter()
            .find_map(|&(key, source)| (key == name).then_some(source))
    }

    pub fn command_name(self) -> &'static str {
        Self::COMMAND_NAMES
            .iter()
            .find_map(|&(key, source)| (source == self).then_some(key))
            .expect("every SoundSource has a command name")
    }
}

pub struct Sound<'a> {
    pub id: &'a str,
    pub fixed_range: Option<f32>,
    /// A `SoundSource`.
    pub source: i32,
    pub position: [f64; 3],
    pub volume: f32,
    pub pitch: f32,
    pub seed: i64,
}

impl Clientbound for Sound<'_> {
    const ID: i32 = clientbound::SOUND;
    fn write(&self, out: &mut BytesMut) {
        // Inline sound definition.
        out.put_varint(0);
        out.put_string(self.id);
        out.put_bool(self.fixed_range.is_some());
        if let Some(range) = self.fixed_range {
            out.put_f32(range);
        }
        out.put_varint(self.source);
        out.put_i32((self.position[0] * 8.0) as i32);
        out.put_i32((self.position[1] * 8.0) as i32);
        out.put_i32((self.position[2] * 8.0) as i32);
        out.put_f32(self.volume);
        out.put_f32(self.pitch);
        out.put_i64(self.seed);
    }
}

pub struct StopSound<'a> {
    pub source: Option<SoundSource>,
    pub sound: Option<&'a str>,
}

impl Clientbound for StopSound<'_> {
    const ID: i32 = clientbound::STOP_SOUND;
    fn write(&self, out: &mut BytesMut) {
        let flags = u8::from(self.source.is_some()) | (u8::from(self.sound.is_some()) << 1);
        out.put_u8(flags);
        if let Some(source) = self.source {
            out.put_varint(source as i32);
        }
        if let Some(sound) = self.sound {
            out.put_string(sound);
        }
    }
}

/// Per-type data between the particle id and its distribution.
pub enum ParticleEffect {
    Simple,
    Item(ItemStack),
    Colour(u32),
    Dust {
        from: u32,
        to: Option<u32>,
        scale: f32,
    },
    Spell {
        colour: u32,
        power: f32,
    },
    Geyser {
        water: i32,
        impulse: Option<f32>,
    },
    Scalar(f32),
    Delay(i32),
    Trail {
        target: [f64; 3],
        colour: u32,
        duration: i32,
    },
    Block(i32),
    Vibration {
        target: VibrationTarget,
        ticks: i32,
    },
}

/// Where a vibration is heading: a block, or a height on a moving entity.
#[derive(Clone, Copy)]
pub enum VibrationTarget {
    Block(BlockPos),
    Entity { id: i32, height: f32 },
}

pub struct EffectParticles {
    pub override_limiter: bool,
    pub particle_id: i32,
    pub effect: ParticleEffect,
    pub position: [f64; 3],
    pub delta: [f32; 3],
    pub count: i32,
}

impl Clientbound for EffectParticles {
    const ID: i32 = clientbound::LEVEL_PARTICLES;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.particle_id);
        self.effect.write(out);
        out.put_bool(self.override_limiter);
        out.put_bool(false);
        particle_distribution(out, self.position, self.delta, [0.; 3], self.count, 0);
    }
}

impl ParticleEffect {
    fn write(&self, out: &mut BytesMut) {
        match *self {
            Self::Simple => {}
            Self::Item(ref stack) => stack.public().write_template(out),
            Self::Colour(value) => out.put_u32(value),
            Self::Dust { from, to, scale } => {
                out.put_u32(from);
                if let Some(to) = to {
                    out.put_u32(to);
                }
                out.put_f32(scale);
            }
            Self::Spell { colour, power } => {
                out.put_u32(colour);
                out.put_f32(power);
            }
            Self::Geyser { water, impulse } => {
                out.put_i32(water);
                if let Some(impulse) = impulse {
                    out.put_f32(impulse);
                }
            }
            Self::Scalar(value) => out.put_f32(value),
            Self::Delay(ticks) => out.put_varint(ticks),
            ParticleEffect::Trail {
                target,
                colour,
                duration,
            } => {
                for v in target {
                    out.put_f64(v);
                }
                out.put_u32(colour);
                out.put_varint(duration);
            }
            ParticleEffect::Block(state) => out.put_varint(state),
            ParticleEffect::Vibration { target, ticks } => {
                match target {
                    VibrationTarget::Block(pos) => {
                        out.put_varint(0);
                        out.put_i64(pos.packed());
                    }
                    VibrationTarget::Entity { id, height } => {
                        out.put_varint(1);
                        out.put_varint(id);
                        out.put_f32(height);
                    }
                }
                out.put_varint(ticks);
            }
        }
    }
}

/// A command may supply both type-specific data and a distribution.
pub struct CustomParticles<'a> {
    pub particles: LevelParticles,
    pub effect: &'a ParticleEffect,
}

impl Clientbound for CustomParticles<'_> {
    const ID: i32 = clientbound::LEVEL_PARTICLES;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.particles.particle_id);
        self.effect.write(out);
        self.particles.write_distribution(out);
    }
}

/// Vanilla's `level_particles` packet for simple (unparameterised) particles.
pub struct LevelParticles {
    pub particle_id: i32,
    pub override_limiter: bool,
    pub always_show: bool,
    /// Sample uniformly within the box starting at `position`.
    pub uniform: bool,
    pub position: [f64; 3],
    pub delta: [f32; 3],
    pub speed: f32,
    pub count: i32,
}

impl Clientbound for LevelParticles {
    const ID: i32 = clientbound::LEVEL_PARTICLES;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.particle_id);
        self.write_distribution(out);
    }
}

impl LevelParticles {
    fn write_distribution(&self, out: &mut BytesMut) {
        out.put_bool(self.override_limiter);
        out.put_bool(self.always_show);
        particle_distribution(
            out,
            self.position,
            self.delta,
            [self.speed; 3],
            self.count,
            i32::from(self.uniform),
        );
    }
}

/// A burst of chips from a block.
pub struct BlockParticles {
    pub state: u32,
    pub position: [f64; 3],
    pub delta: [f32; 3],
    pub speed: f32,
    pub count: i32,
}

impl Clientbound for BlockParticles {
    const ID: i32 = clientbound::LEVEL_PARTICLES;
    fn write(&self, out: &mut BytesMut) {
        let id = glowberry_data::StaticRegistry::get("minecraft:particle_type")
            .and_then(|registry| registry.id_of("minecraft:block"))
            .expect("vanilla particle");
        out.put_varint(id as i32);
        out.put_varint(self.state as i32);
        out.put_bool(false);
        out.put_bool(false);
        let speed = [self.speed; 3];
        particle_distribution(out, self.position, self.delta, speed, self.count, 0);
    }
}

/// A uniform burst with a separate initial speed on each axis.
pub struct DirectedParticles {
    /// Colour and power for spell particles.
    pub spell: Option<(u32, f32)>,
    pub particle_id: i32,
    pub position: [f64; 3],
    pub delta: [f32; 3],
    pub velocity: [f32; 3],
    pub count: i32,
}

impl Clientbound for DirectedParticles {
    const ID: i32 = clientbound::LEVEL_PARTICLES;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.particle_id);
        if let Some((colour, power)) = self.spell {
            out.put_u32(colour);
            out.put_f32(power);
        }
        out.put_bool(false);
        out.put_bool(false);
        particle_distribution(out, self.position, self.delta, self.velocity, self.count, 2);
    }
}

fn particle_distribution(
    out: &mut BytesMut,
    position: [f64; 3],
    delta: [f32; 3],
    speed: [f32; 3],
    count: i32,
    kind: i32,
) {
    for coordinate in position {
        out.put_f64(coordinate);
    }
    for component in delta.into_iter().chain(speed) {
        out.put_f32(component);
    }
    out.put_varint(count);
    out.put_varint(kind);
}

/// Explosion particles and sound. Player impulses travel separately.
pub struct Explode<'a> {
    pub position: [f64; 3],
    pub power: f32,
    pub block_count: i32,
    pub particle_id: Option<i32>,
    pub sound: Option<SoundEventId>,
    pub block_particles: &'a [(i32, f32)],
}

impl Clientbound for Explode<'_> {
    const ID: i32 = clientbound::EXPLODE;
    fn write(&self, out: &mut BytesMut) {
        for coordinate in self.position {
            out.put_f64(coordinate);
        }
        out.put_f32(self.power);
        out.put_i32(self.block_count);
        out.put_bool(self.particle_id.is_some());
        if let Some(particle) = self.particle_id {
            out.put_varint(particle);
        }
        out.put_bool(self.sound.is_some());
        if let Some(sound) = self.sound {
            out.put_varint(i32::from(sound.0) + 1);
        }
        out.put_varint(self.block_particles.len() as i32);
        for &(particle, scaling) in self.block_particles {
            out.put_varint(particle);
            out.put_f32(scaling);
            out.put_f32(1.0); // Particle speed.
            out.put_varint(1); // Weight.
        }
    }
}

pub struct PlayerChat<'a> {
    pub signed: Option<&'a Signed>,
    pub mask: &'a [u64],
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
        out.put_varint(self.signed.map_or(0, |s| s.index));
        out.put_bool(self.signed.is_some());
        if let Some(s) = self.signed {
            out.extend_from_slice(&*s.signature);
        }
        out.put_string(self.content);
        out.put_i64(self.timestamp);
        out.put_i64(self.signed.map_or(0, |s| s.salt));
        let seen = self.signed.map_or(&[][..], |s| s.seen.as_slice());
        out.put_varint(seen.len() as i32);
        for signature in seen {
            // A zero reference carries the full signature, independent of the recipient cache.
            out.put_varint(0);
            out.extend_from_slice(&**signature);
        }
        out.put_bool(self.decorated_content.is_some());
        if let Some(content) = self.decorated_content {
            content.to_nbt().write_network(out);
        }
        if self.mask.is_empty() {
            out.put_varint(0);
        } else {
            out.put_varint(2);
            out.put_varint(self.mask.len() as i32);
            for word in self.mask {
                out.put_u64(*word);
            }
        }
        out.put_varint(self.chat_type + 1); // a registry reference, not an inline chat type
        self.sender_name.to_nbt().write_network(out);
        out.put_bool(self.target_name.is_some());
        if let Some(name) = self.target_name {
            name.to_nbt().write_network(out);
        }
    }
}

/// Entity data slots shared by all entities.
pub const ENTITY_SHARED_FLAGS: u8 = 0;
pub const ENTITY_AIR_SUPPLY: u8 = 1;
pub const ENTITY_CUSTOM_NAME: u8 = 2;
pub const ENTITY_CUSTOM_NAME_VISIBLE: u8 = 3;
pub const ENTITY_SILENT: u8 = 4;
pub const ENTITY_NO_GRAVITY: u8 = 5;
pub const ENTITY_POSE: u8 = 6;
pub const ENTITY_TICKS_FROZEN: u8 = 7;

/// Entity data slot for dropped item stacks on `minecraft:item`.
pub const ITEM_ENTITY_ITEM: u8 = 8;
pub const EYE_OF_ENDER_ITEM: u8 = 8;
pub const OMINOUS_SPAWNER_ITEM: u8 = 8;
pub const FRAME_DIRECTION: u8 = 8;
pub const PAINTING_VARIANT: u8 = 9;
pub const CUSHION_COLOUR: u8 = 8;
pub const FRAME_ITEM: u8 = 9;
pub const FRAME_ROTATION: u8 = 10;
pub const CRYSTAL_BEAM: u8 = 8;
pub const CRYSTAL_BASE: u8 = 9;
pub const CLOUD_RADIUS: u8 = 8;
pub const CLOUD_WAITING: u8 = 9;
pub const CLOUD_PARTICLE: u8 = 10;
pub const THROWN_ITEM: u8 = 8;
pub const FIREWORK_ATTACHED_TO: u8 = 9;
pub const FIREWORK_SHOT_AT_ANGLE: u8 = 10;
/// Zero for a free hook, otherwise the hooked entity's network id plus one.
pub const BOBBER_TARGET: u8 = 8;
pub const BOBBER_BITING: u8 = 9;

/// Original block position of a falling block.
pub const FALLING_BLOCK_ORIGIN: u8 = 8;
pub const TNT_FUSE: u8 = 8;

/// Entity data slot for the value of an experience orb.
pub const EXPERIENCE_ORB_VALUE: u8 = 8;

/// Entity data slots on living entities.
pub const ARROW_FLAGS: u8 = 8;
pub const ARROW_PIERCE_LEVEL: u8 = 9;
pub const ARROW_IN_GROUND: u8 = 10;
pub const ARROW_EFFECT_COLOUR: u8 = 11;
pub const TRIDENT_LOYALTY: u8 = 11;
pub const TRIDENT_FOIL: u8 = 12;

pub const LIVING_HAND_STATES: u8 = 8;
pub const LIVING_HEALTH: u8 = 9;
pub const MOB_FLAGS: u8 = 15;
pub const STAND_FLAGS: u8 = 15;
/// The first of a stand's six parts: head, body, left arm, right arm, left
/// leg and right leg.
pub const STAND_POSE: u8 = 16;
pub const FIGURE_MAIN_HAND: u8 = 15;
/// The skin layers that show, one bit each.
pub const FIGURE_LAYERS: u8 = 16;
pub const MANNEQUIN_PROFILE: u8 = 17;
pub const MANNEQUIN_IMMOVABLE: u8 = 18;
pub const MANNEQUIN_DESCRIPTION: u8 = 19;
/// Setting this has clients start interpolating over again.
pub const DISPLAY_START: u8 = 8;
pub const DISPLAY_INTERPOLATION: u8 = 9;
pub const DISPLAY_TELEPORT: u8 = 10;
pub const DISPLAY_TRANSLATION: u8 = 11;
pub const DISPLAY_SCALE: u8 = 12;
pub const DISPLAY_LEFT_ROTATION: u8 = 13;
pub const DISPLAY_RIGHT_ROTATION: u8 = 14;
pub const DISPLAY_BILLBOARD: u8 = 15;
/// Block light from bit 4 and sky light from bit 20, or -1.
pub const DISPLAY_BRIGHTNESS: u8 = 16;
pub const DISPLAY_VIEW_RANGE: u8 = 17;
pub const DISPLAY_SHADOW_RADIUS: u8 = 18;
pub const DISPLAY_SHADOW_STRENGTH: u8 = 19;
pub const DISPLAY_WIDTH: u8 = 20;
pub const DISPLAY_HEIGHT: u8 = 21;
pub const DISPLAY_GLOW: u8 = 22;
/// The block, item or text it shows.
pub const DISPLAY_CONTENT: u8 = 23;
pub const ITEM_DISPLAY_CONTEXT: u8 = 24;
pub const TEXT_DISPLAY_LINE_WIDTH: u8 = 24;
pub const TEXT_DISPLAY_BACKGROUND: u8 = 25;
pub const TEXT_DISPLAY_OPACITY: u8 = 26;
pub const TEXT_DISPLAY_STYLE: u8 = 27;
pub const INTERACTION_WIDTH: u8 = 8;
pub const INTERACTION_HEIGHT: u8 = 9;
pub const INTERACTION_RESPONSE: u8 = 10;
pub const CREEPER_SWELL: u8 = 16;
pub const CREEPER_POWERED: u8 = 17;
pub const CREEPER_IGNITED: u8 = 18;
pub const MOB_BABY: u8 = 16;
pub const ZOMBIE_DROWNING_CONVERSION: u8 = 18;
pub const ZOMBIE_FREEZING_CONVERSION: u8 = 19;
pub const MOB_AGE_LOCKED: u8 = 17;
pub const SHEEP_WOOL: u8 = 18;
pub const LIVING_EFFECT_PARTICLES: u8 = 10;
pub const LIVING_EFFECT_AMBIENCE: u8 = 11;
pub const LIVING_ARROW_COUNT: u8 = 12;
pub const LIVING_STINGER_COUNT: u8 = 13;
pub const LIVING_SLEEPING_POS: u8 = 14;

/// Player metadata slots after the shared living-entity fields.
pub const AVATAR_MAIN_HAND: u8 = 15;
pub const AVATAR_MODEL_CUSTOMISATION: u8 = 16;
pub const PLAYER_ABSORPTION: u8 = 17;
pub const PLAYER_SCORE: u8 = 18;
pub const PLAYER_SHOULDER_PARROT_LEFT: u8 = 19;
pub const PLAYER_SHOULDER_PARROT_RIGHT: u8 = 20;

/// A value for one entity data slot. Each variant carries vanilla's serialiser id.
#[derive(Clone, Copy, Debug)]
pub enum EntityData<'a> {
    Byte(u8),
    VarInt(i32),
    VarLong(i64),
    Float(f32),
    String(&'a str),
    Text(&'a Text),
    OptionalText(Option<&'a Text>),
    /// Text as saved.
    SavedText(Option<&'a Tag>),
    ItemStack(&'a ItemStack),
    Bool(bool),
    /// Three angles in degrees.
    Rotations([f32; 3]),
    BlockPos(BlockPos),
    OptionalBlockPos(Option<BlockPos>),
    Direction(glowberry_data::property::Direction),
    /// A block state id, as an enderman carries one.
    OptionalBlockState(Option<u32>),
    BlockState(u32),
    Vector([f32; 3]),
    Quaternion([f32; 4]),
    OptionalUnsignedInt(Option<u32>),
    EffectParticle(u32),
    /// Dragon's breath, blown at this strength.
    BreathParticle(f32),
    EffectParticles(&'a [(i32, Option<u32>)]),
    Pose(EntityPose),
    MainHand(MainHand),
    /// A player profile as saved. One that can't be read goes out empty.
    Profile(&'a Compound),
    SnifferState(u8),
    ArmadilloState(u8),
    CopperGolemState(u8),
    CopperWeather(u8),
    Owner(Option<Uuid>),
    PaintingVariant(u16),
    /// One of the sixteen dyes.
    Dye(u8),
    CatVariant(u8),
    CatSound(u8),
    WolfVariant(u8),
    WolfSound(u8),
    FrogVariant(u8),
    CowVariant(u8),
    CowSound(u8),
    PigVariant(u8),
    PigSound(u8),
    ChickenVariant(u8),
    ChickenSound(u8),
    ZombieNautilusVariant(u8),
    /// A villager's type, profession and level.
    VillagerData {
        kind: u8,
        profession: u8,
        level: i32,
    },
}

/// Changes some of an entity's synced data.
pub struct SetEntityData<'a> {
    pub entity_id: i32,
    pub values: &'a [(u8, EntityData<'a>)],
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
                EntityData::VarInt(v) => {
                    out.put_varint(1);
                    out.put_varint(v);
                }
                EntityData::VarLong(v) => {
                    out.put_varint(2);
                    out.put_varlong(v);
                }
                EntityData::Float(v) => {
                    out.put_varint(3);
                    out.put_f32(v);
                }
                EntityData::String(s) => {
                    out.put_varint(4);
                    out.put_string(s);
                }
                EntityData::Text(text) => {
                    out.put_varint(5);
                    text.to_nbt().write_network(out);
                }
                EntityData::OptionalText(text) => {
                    out.put_varint(6);
                    out.put_bool(text.is_some());
                    if let Some(text) = text {
                        text.to_nbt().write_network(out);
                    }
                }
                EntityData::SavedText(text) => {
                    out.put_varint(6);
                    out.put_bool(text.is_some());
                    if let Some(text) = text {
                        Text::from_nbt(text.clone()).to_nbt().write_network(out);
                    }
                }
                EntityData::ItemStack(stack) => {
                    out.put_varint(7);
                    // Everyone who tracks the entity gets this.
                    stack.public().encode_optional(out, StackCodec::Trusted);
                }
                EntityData::Bool(b) => {
                    out.put_varint(8);
                    out.put_bool(b);
                }
                EntityData::Rotations(angles) => {
                    out.put_varint(9);
                    for angle in angles {
                        out.put_f32(angle);
                    }
                }
                EntityData::BlockPos(pos) => {
                    out.put_varint(10);
                    out.put_i64(pos.packed());
                }
                EntityData::OptionalBlockPos(pos) => {
                    out.put_varint(11);
                    out.put_bool(pos.is_some());
                    if let Some(pos) = pos {
                        out.put_i64(pos.packed());
                    }
                }
                EntityData::Direction(face) => {
                    out.put_varint(12);
                    out.put_varint(i32::from(super::block::direction_id(face)));
                }
                EntityData::BlockState(state) => {
                    out.put_varint(14);
                    out.put_varint(state as i32);
                }
                EntityData::Vector(values) => {
                    out.put_varint(39);
                    values.iter().for_each(|&n| out.put_f32(n));
                }
                EntityData::Quaternion(values) => {
                    out.put_varint(40);
                    values.iter().for_each(|&n| out.put_f32(n));
                }
                EntityData::OptionalBlockState(state) => {
                    out.put_varint(15);
                    // Air's id stands for no block.
                    out.put_varint(state.unwrap_or(0) as i32);
                }
                EntityData::OptionalUnsignedInt(v) => {
                    out.put_varint(19);
                    out.put_varint(v.map_or(0, |n| n as i32 + 1));
                }
                EntityData::EffectParticle(colour) => {
                    out.put_varint(16);
                    out.put_varint(glowberry_data::EFFECT_PARTICLE);
                    out.put_u32(colour);
                }
                EntityData::BreathParticle(power) => {
                    out.put_varint(16);
                    out.put_varint(glowberry_data::DRAGON_BREATH_PARTICLE);
                    out.put_f32(power);
                }
                EntityData::EffectParticles(particles) => {
                    out.put_varint(17);
                    out.put_varint(particles.len() as i32);
                    for &(id, colour) in particles {
                        out.put_varint(id);
                        if let Some(colour) = colour {
                            out.put_u32(colour);
                        }
                    }
                }
                EntityData::Pose(pose) => {
                    out.put_varint(20);
                    out.put_varint(pose as i32);
                }
                EntityData::MainHand(hand) => {
                    out.put_varint(42);
                    out.put_varint(hand as i32);
                }
                EntityData::Profile(saved) => {
                    out.put_varint(41);
                    let written = crate::item::profile(saved).is_some_and(|value| {
                        let mut bytes = BytesMut::new();
                        let fits = value.write(&mut bytes).is_ok();
                        if fits {
                            out.put_slice(&bytes);
                        }
                        fits
                    });
                    if !written {
                        // No name, id or properties, and nothing in their place.
                        out.put_slice(&[0; 8]);
                    }
                }
                EntityData::SnifferState(id) => write_variant(out, 35, id),
                EntityData::ArmadilloState(id) => write_variant(out, 36, id),
                EntityData::CopperGolemState(id) => write_variant(out, 37, id),
                EntityData::CopperWeather(id) => write_variant(out, 38, id),
                EntityData::Owner(owner) => {
                    out.put_varint(13);
                    out.put_bool(owner.is_some());
                    if let Some(uuid) = owner {
                        out.put_uuid(uuid);
                    }
                }
                EntityData::PaintingVariant(id) => {
                    out.put_varint(34);
                    out.put_varint(i32::from(id) + 1);
                }
                EntityData::Dye(id) => {
                    out.put_varint(43);
                    out.put_varint(i32::from(id));
                }
                EntityData::CatVariant(id) => write_variant(out, 21, id),
                EntityData::CatSound(id) => write_variant(out, 22, id),
                EntityData::WolfVariant(id) => write_variant(out, 25, id),
                EntityData::WolfSound(id) => write_variant(out, 26, id),
                EntityData::CowVariant(id) => write_variant(out, 23, id),
                EntityData::CowSound(id) => write_variant(out, 24, id),
                EntityData::FrogVariant(id) => write_variant(out, 27, id),
                EntityData::PigVariant(id) => write_variant(out, 28, id),
                EntityData::PigSound(id) => write_variant(out, 29, id),
                EntityData::ChickenVariant(id) => write_variant(out, 30, id),
                EntityData::ChickenSound(id) => write_variant(out, 31, id),
                EntityData::ZombieNautilusVariant(id) => write_variant(out, 32, id),
                EntityData::VillagerData {
                    kind,
                    profession,
                    level,
                } => {
                    out.put_varint(18);
                    out.put_varint(i32::from(kind));
                    out.put_varint(i32::from(profession));
                    out.put_varint(level);
                }
            }
        }
        out.put_u8(0xff);
    }
}

fn write_variant(out: &mut BytesMut, serialiser: i32, id: u8) {
    out.put_varint(serialiser);
    out.put_varint(i32::from(id));
}

pub struct PongResponse(pub i64);

impl Clientbound for PongResponse {
    const ID: i32 = clientbound::PONG_RESPONSE;

    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.0);
    }
}

pub struct ServerData<'a> {
    pub motd: &'a Text,
    pub icon: Option<&'a [u8]>,
}

impl Clientbound for ServerData<'_> {
    const ID: i32 = clientbound::SERVER_DATA;

    fn write(&self, out: &mut BytesMut) {
        self.motd.to_nbt().write_network(out);
        out.put_bool(self.icon.is_some());
        if let Some(icon) = self.icon {
            out.put_varint(icon.len() as i32);
            out.put_slice(icon);
        }
    }
}

pub struct ProjectilePower {
    pub entity_id: i32,
    pub power: f64,
}

impl Clientbound for ProjectilePower {
    const ID: i32 = clientbound::PROJECTILE_POWER;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_f64(self.power);
    }
}

pub struct LowDiskSpaceWarning;

impl Clientbound for LowDiskSpaceWarning {
    const ID: i32 = clientbound::LOW_DISK_SPACE_WARNING;

    fn write(&self, _: &mut BytesMut) {}
}

pub struct PlayerCombatEnter;

impl Clientbound for PlayerCombatEnter {
    const ID: i32 = clientbound::PLAYER_COMBAT_ENTER;

    fn write(&self, _: &mut BytesMut) {}
}

pub struct PlayerCombatEnd(pub u32);

impl Clientbound for PlayerCombatEnd {
    const ID: i32 = clientbound::PLAYER_COMBAT_END;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0 as i32);
    }
}

pub struct KeepAlive(pub i64);

impl Clientbound for KeepAlive {
    const ID: i32 = clientbound::KEEP_ALIVE;
    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.0);
    }
}

/// Opens a registered dialog, by its place in the synced registry.
pub struct ShowDialog(pub u32);

impl Clientbound for ShowDialog {
    const ID: i32 = clientbound::SHOW_DIALOG;
    fn write(&self, out: &mut BytesMut) {
        // Zero announces a dialog written out in the packet.
        out.put_varint(self.0 as i32 + 1);
    }
}

pub struct ClearDialog;

impl Clientbound for ClearDialog {
    const ID: i32 = clientbound::CLEAR_DIALOG;
    fn write(&self, _: &mut BytesMut) {}
}

pub struct Disconnect<'a>(pub &'a Text);

impl Clientbound for Disconnect<'_> {
    const ID: i32 = clientbound::DISCONNECT;
    fn write(&self, out: &mut BytesMut) {
        self.0.to_nbt().write_network(out);
    }
}

/// `game_rule_values`: current rule id/value pairs sent to authorised clients.
pub struct GameRuleValues<'a, V: AsRef<str> = &'a str>(pub &'a [(&'a str, V)]);

impl<V: AsRef<str>> Clientbound for GameRuleValues<'_, V> {
    const ID: i32 = clientbound::GAME_RULE_VALUES;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0.len() as i32);
        for (key, value) in self.0 {
            out.put_string(key);
            out.put_string(value.as_ref());
        }
    }
}

/// All durations on the wire are game ticks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InitializeBorder {
    pub center: [f64; 2],
    pub size: f64,
    pub target: f64,
    pub ticks: i64,
    pub limit: i32,
    pub warning_blocks: i32,
    pub warning_time: i32,
}

impl Clientbound for InitializeBorder {
    const ID: i32 = clientbound::INITIALIZE_BORDER;
    fn write(&self, out: &mut BytesMut) {
        SetBorderCenter(self.center).write(out);
        SetBorderLerpSize(self.size, self.target, self.ticks).write(out);
        out.put_varint(self.limit);
        out.put_varint(self.warning_blocks);
        out.put_varint(self.warning_time);
    }
}

pub struct SetBorderCenter(pub [f64; 2]);
impl Clientbound for SetBorderCenter {
    const ID: i32 = clientbound::SET_BORDER_CENTER;
    fn write(&self, out: &mut BytesMut) {
        out.put_f64(self.0[0]);
        out.put_f64(self.0[1]);
    }
}
pub struct SetBorderSize(pub f64);
impl Clientbound for SetBorderSize {
    const ID: i32 = clientbound::SET_BORDER_SIZE;
    fn write(&self, out: &mut BytesMut) {
        out.put_f64(self.0);
    }
}
pub struct SetBorderLerpSize(pub f64, pub f64, pub i64);
impl Clientbound for SetBorderLerpSize {
    const ID: i32 = clientbound::SET_BORDER_LERP_SIZE;
    fn write(&self, out: &mut BytesMut) {
        out.put_f64(self.0);
        out.put_f64(self.1);
        out.put_varlong(self.2);
    }
}
pub struct SetBorderWarningDistance(pub i32);
impl Clientbound for SetBorderWarningDistance {
    const ID: i32 = clientbound::SET_BORDER_WARNING_DISTANCE;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0);
    }
}
pub struct SetBorderWarningDelay(pub i32);
impl Clientbound for SetBorderWarningDelay {
    const ID: i32 = clientbound::SET_BORDER_WARNING_DELAY;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0);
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

    #[test]
    fn player_info_latency_is_latency_action_only() {
        let uuid = Uuid::from_u128(1);
        // Action bit 4, one entry, the uuid, then latency as a varint.
        let mut expected = vec![0b0001_0000, 1];
        expected.extend_from_slice(&uuid.as_u128().to_be_bytes());
        expected.push(42);
        assert_eq!(body(&PlayerInfoLatency(&[(uuid, 42)])), expected);
    }

    #[test]
    fn custom_channels_are_opt_in_and_bounded() {
        let mut packet = BytesMut::new();
        packet.put_varint(serverbound::CUSTOM_PAYLOAD);
        CustomPayload {
            channel: "example:echo",
            data: &[0, 255],
        }
        .write(&mut packet);
        assert!(matches!(
            Serverbound::decode(&packet),
            Ok(Serverbound::Other(_))
        ));
        assert!(matches!(Serverbound::decode_play(&packet, true),
            Ok(Serverbound::CustomPayload {channel, data}) if channel == "example:echo" && data == [0, 255]));
        packet.extend_from_slice(&[0; 32766]);
        assert!(Serverbound::decode_play(&packet, true).is_err());
    }

    #[test]
    fn explosion_packets_match_vanilla_26_4() {
        let particles = glowberry_data::StaticRegistry::get("minecraft:particle_type").unwrap();
        let particle = |name| particles.id_of(name).unwrap() as i32;
        let packet = Explode {
            position: [8.5, 80.0, 8.5],
            power: 3.0,
            block_count: 321,
            particle_id: Some(particle("minecraft:explosion_emitter")),
            sound: SoundEventId::from_name("minecraft:entity.generic.explode"),
            block_particles: &[
                (particle("minecraft:poof"), 0.5),
                (particle("minecraft:smoke"), 1.0),
            ],
        };
        assert_eq!(
            body(&packet),
            hex(
                "4021000000000000405400000000000040210000000000004040000000000141011d01f60302453f0000003f80000001483f8000003f80000001"
            )
        );
        let mut quiet = packet;
        quiet.particle_id = None;
        quiet.sound = None;
        quiet.block_count = 0;
        quiet.block_particles = &[];
        assert_eq!(
            body(&quiet),
            hex("4021000000000000405400000000000040210000000000004040000000000000000000")
        );
        assert_eq!(
            body(&AddEntityMotion {
                entity_id: 42,
                impulse: [-0.25, 0.5, 0.0]
            }),
            hex("2af97f7fff7ffd"),
        );
    }

    #[test]
    fn stepped_moves_match_vanilla_26_4() {
        assert_eq!(
            body(&EntityPositionSync {
                entity_id: 42,
                path: PositionPath::Stepped {
                    first: PositionStep {
                        position: [1.0, 2.0, 3.0],
                        ticks: 5
                    },
                    rest: &[],
                    start_immediately: true,
                },
                yaw: 10.0,
                pitch: 20.0,
                head_yaw: 30.0,
                on_ground: true,
            }),
            hex(
                "2a01013ff00000000000004000000000000000400800000000000005014120000041a0000041f0000001"
            ),
        );
        assert_eq!(
            body(&MoveEntityPos {
                entity_id: 42,
                delta: PositionDelta::Stepped {
                    first: PositionStep {
                        position: [128, -64, 256],
                        ticks: 5
                    },
                    rest: &[],
                    start_immediately: true,
                },
                on_ground: true,
            }),
            hex("2a0301050080ffc00100"),
        );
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
    fn teleport_acknowledgement_includes_the_echoed_position_and_rotation() {
        let mut packet = Vec::new();
        packet.put_varint(serverbound::ACCEPT_TELEPORTATION);
        packet.put_varint(7);
        packet.extend_from_slice(&[0; 32]);
        assert!(matches!(
            Serverbound::decode(&packet),
            Ok(Serverbound::AcceptTeleportation(7))
        ));
        assert!(Serverbound::decode(&packet[..packet.len() - 1]).is_err());
    }

    #[test]
    fn signed_command_uses_the_vanilla_command_prefix() {
        // Captured with the vanilla 26.3 codec, including timestamp, salt,
        // empty argument signatures, and the last-seen acknowledgement.
        let packet = hex("08086d652068656c6c6f0000018bcfe56800000000000000002a000705000009");
        assert!(matches!(
            Serverbound::decode(&packet).unwrap(),
            Serverbound::SignedCommand(command) if command.text == "me hello" && command.offset == 7 && command.bits == 5 && command.checksum == 9
        ));
    }

    #[test]
    fn unsigned_player_chat_matches_vanilla() {
        let name = Text::plain("Alice");
        let packet = PlayerChat {
            signed: None,
            mask: &[],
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

    #[test]
    fn mob_attack_interaction_and_damage_match_vanilla_26_3() {
        assert!(matches!(
            Serverbound::decode(&[1, 0xac, 2]).unwrap(),
            Serverbound::Attack(300)
        ));
        assert!(matches!(
            Serverbound::decode(&[26, 0xac, 2, 1, 0, 1]).unwrap(),
            Serverbound::Interact {
                entity_id: 300,
                hand: Hand::Off,
                location: [0.0, 0.0, 0.0],
                secondary: true
            }
        ));
        assert_eq!(
            body(&DamageEvent {
                entity_id: 300,
                source_type: 20,
                source_cause_id: Some(127),
                source_direct_id: Some(127),
                source_position: None,
            }),
            [0xac, 2, 20, 0x80, 1, 0x80, 1, 0]
        );
        assert_eq!(
            body(&RotateHead {
                entity_id: 300,
                head_yaw: 90.0
            }),
            [0xac, 2, 64]
        );
        assert_eq!(
            body(&EntityEvent {
                entity_id: 300,
                event: 3
            }),
            [0, 0, 1, 44, 3]
        );
    }

    #[test]
    fn packed_velocity_matches_vanilla() {
        let cases = [
            ([0.0, 0.0, 0.0], "00"),
            ([0.1, 0.2, -0.1], "293373333332"),
            ([0.5, -0.25, 0.75], "f9ffdffcbffe"),
            ([1.5, -2.0, 0.0], "f27f7ffe0003"),
            ([10.0, -5.0, 3.25], "f6ffa996800302"),
            ([1.0e-4, 0.0, 0.0], "09007ffefffe"),
            ([100.0, 0.0, -100.0], "f4ff0000ffff19"),
            ([1.0, 0.0, 0.0], "f1ff7ffeffff"),
            ([-1.0, 0.5, -0.5], "010040017ffc"),
        ];
        for (vec, expected) in cases {
            let mut out = BytesMut::new();
            out.put_packed_velocity(vec);
            assert_eq!(out.as_ref(), hex(expected).as_slice(), "vec={vec:?}");
        }
    }

    #[test]
    fn entity_movement_and_actions_match_vanilla() {
        assert_eq!(
            body(&MoveEntityPos {
                entity_id: 42,
                delta: PositionDelta::Linear([128, -64, 256]),
                on_ground: true,
            }),
            hex("2a010080ffc00100")
        );
        assert_eq!(
            body(&MoveEntityPos {
                entity_id: 42,
                delta: PositionDelta::Linear([0, 16, 0]),
                on_ground: false,
            }),
            hex("2a00000000100000")
        );
        assert_eq!(
            body(&MoveEntityPosRot {
                entity_id: 42,
                delta: PositionDelta::Linear([128, -64, 256]),
                yaw: 90.0,
                pitch: -45.0,
                on_ground: true,
            }),
            hex("2a010080ffc0010040e0")
        );
        assert_eq!(
            body(&MoveEntityRot {
                entity_id: 42,
                yaw: 90.0,
                pitch: -45.0,
                on_ground: false,
            }),
            hex("2a0040e0")
        );
        assert_eq!(
            body(&TeleportEntity {
                entity_id: 7,
                position: [10.5, 64.0, -3.25],
                velocity: [0.0, -0.5, 0.25],
                yaw: 90.0,
                pitch: -15.0,
                relative_flags: 0x09, // Relative x and yaw.
                on_ground: true,
            }),
            hex(concat!(
                "0740250000000000004050000000000000c00a000000000000",
                "0000000000000000bfe00000000000003fd0000000000000",
                "42b40000c17000000000000901"
            ))
        );
        assert_eq!(
            body(&SetEntityMotion {
                entity_id: 9,
                velocity: [0.1, 0.2, -0.1],
            }),
            hex("09293373333332")
        );
        assert_eq!(
            body(&TakeItemEntity {
                item_entity_id: 100,
                collector_entity_id: 1,
                amount: 16,
            }),
            hex("640110")
        );
        assert_eq!(
            body(&Animate {
                entity_id: 12,
                action: EntityAnimation::CriticalHit,
            }),
            hex("0c01")
        );
    }

    #[test]
    fn set_entity_data_item_and_player_serialisers_match_vanilla() {
        let name = Text::plain("Bob");
        let stack = ItemStack::new(glowberry_data::ItemId::from_name("stone").unwrap(), 5, None);
        let values = [
            (ENTITY_SHARED_FLAGS, EntityData::Byte(0x02)),
            (ENTITY_AIR_SUPPLY, EntityData::VarInt(300)),
            (ENTITY_CUSTOM_NAME, EntityData::OptionalText(Some(&name))),
            (ENTITY_CUSTOM_NAME_VISIBLE, EntityData::Bool(true)),
            (ENTITY_POSE, EntityData::Pose(EntityPose::Crouching)),
            (ITEM_ENTITY_ITEM, EntityData::ItemStack(&stack)),
            (LIVING_HEALTH, EntityData::Float(18.5)),
            (
                LIVING_SLEEPING_POS,
                EntityData::OptionalBlockPos(Some(BlockPos::new(1, -60, -2))),
            ),
        ];
        assert_eq!(
            body(&SetEntityData {
                entity_id: 11,
                values: &values,
            }),
            hex(concat!(
                "0b0000020101ac02020601080003426f62030801061405",
                "0807050100000903419400000e0b010000007fffffefc4ff"
            ))
        );
    }

    #[test]
    fn survival_packets_match_vanilla() {
        assert_eq!(
            body(&SetHealth {
                health: 15.5,
                food: 18,
                saturation: 4.25,
            }),
            hex("417800001240880000")
        );
        assert_eq!(
            body(&SetExperience {
                progress: 0.5,
                level: 7,
                total_experience: 120,
            }),
            hex("3f0000000778")
        );
        assert_eq!(
            body(&DamageEvent {
                entity_id: 10,
                source_type: 10,
                source_cause_id: Some(0),
                source_direct_id: Some(0),
                source_position: None,
            }),
            hex("0a0a010100")
        );
        assert_eq!(
            body(&DamageEvent {
                entity_id: 10,
                source_type: 0,
                source_cause_id: Some(2),
                source_direct_id: Some(15),
                source_position: Some([1.5, 65.0, -4.25]),
            }),
            hex("0a000310013ff80000000000004050400000000000c011000000000000")
        );
        assert_eq!(
            body(&HurtAnimation {
                entity_id: 3,
                yaw: 45.0,
            }),
            hex("0342340000")
        );
        let msg = Text::plain("fell");
        assert_eq!(
            body(&PlayerCombatKill {
                player_id: 1,
                message: &msg,
            }),
            hex("0108000466656c6c")
        );
        assert_eq!(
            body(&Respawn {
                spawn: SpawnInfo {
                    dimension_type: 0,
                    dimension: "minecraft:overworld",
                    game_mode: GameMode::Survival,
                    previous_game_mode: Some(GameMode::Creative),
                    is_flat: true,
                    last_death: None,
                    portal_cooldown: 0,
                    sea_level: 63,
                },
                data_to_keep: Respawn::KEEP_ALL_DATA,
            }),
            hex("00136d696e6563726166743a6f766572776f726c6400020100003f03")
        );
    }

    #[test]
    fn container_packets_match_vanilla() {
        use crate::packets::inventory::{ContainerClose, ContainerSetData, OpenScreen};

        let title = Text::plain("Chest");
        assert_eq!(
            body(&OpenScreen {
                container_id: 2,
                menu_type: 2, // minecraft:generic_9x3
                title: &title,
            }),
            hex("02020800054368657374")
        );
        assert_eq!(
            body(&ContainerSetData {
                container_id: 2,
                id: 1,
                value: 200,
            }),
            hex("02000100c8")
        );
        assert_eq!(body(&ContainerClose(3)), hex("03"));

        let mut close_sb = BytesMut::new();
        close_sb.put_varint(serverbound::CONTAINER_CLOSE);
        close_sb.extend_from_slice(&hex("03"));
        assert!(matches!(
            Serverbound::decode(&close_sb),
            Ok(Serverbound::ContainerClose(3))
        ));
    }

    #[test]
    fn game_rule_packets_match_vanilla() {
        let entries = [
            ("minecraft:advance_time", "true"),
            ("minecraft:random_tick_speed", "3"),
        ];
        let encoded = body(&GameRuleValues(&entries));
        let mut expected = BytesMut::new();
        expected.put_varint(2);
        expected.put_string("minecraft:advance_time");
        expected.put_string("true");
        expected.put_string("minecraft:random_tick_speed");
        expected.put_string("3");
        assert_eq!(encoded, expected.as_ref());

        let mut incoming = BytesMut::new();
        incoming.put_varint(serverbound::SET_GAME_RULE);
        incoming.extend_from_slice(&encoded);
        assert!(matches!(
            Serverbound::decode(&incoming).unwrap(),
            Serverbound::SetGameRule(list)
                if list == vec![
                    ("minecraft:advance_time".to_owned(), "true".to_owned()),
                    ("minecraft:random_tick_speed".to_owned(), "3".to_owned()),
                ]
        ));
    }
}
