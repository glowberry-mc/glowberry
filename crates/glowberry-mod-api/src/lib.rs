//! Native hooks for compiled Glowberry mods.

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockPos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }
}

/// A state id in the current build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockState(pub u16);

/// A resolved tag in the current build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TagKey(pub u8, pub u16);

pub struct Mod {
    pub id: &'static str,
    pub register: fn(&mut dyn Registrar) -> Result<(), String>,
}

/// An event delivered to a registered block on the game thread.
#[derive(Clone, Copy, Debug)]
pub struct GameEvent {
    pub listener: BlockPos,
    pub state: BlockState,
    pub event: &'static str,
    pub source: [f64; 3],
    pub sneaking: bool,
    pub affected: Option<BlockState>,
}

pub type GameEventHandler = Box<dyn Fn(GameEvent) + Send + Sync>;

pub trait Registrar {
    fn tag(&self, registry: &str, name: &str) -> Option<TagKey>;
    /// Listen within 1 to 16 blocks, measured between block centres.
    fn listen(&mut self, block: &str, radius: u8, handler: GameEventHandler) -> Result<(), String>;
    /// Give a registered game event a sensor frequency from 1 to 15.
    /// Sensors only react if the event is also in `#minecraft:vibrations`.
    fn vibration(&mut self, event: &str, frequency: u8) -> Result<(), String>;
    fn after_block_break(&mut self, handler: Box<dyn BreakHandler>);
}

/// A mod that needs a break hook registers a handler with its resolved facts.
pub trait BreakHandler: Send + Sync {
    fn after_break(&self, action: &mut dyn BlockBreak, pos: BlockPos, state: BlockState);
}

pub trait BlockBreak {
    fn sneaking(&self) -> bool;
    fn held_item_has_tag(&self, tag: TagKey) -> bool;
    fn block(&self, pos: BlockPos) -> BlockState;
    fn block_has_tag(&self, state: BlockState, tag: TagKey) -> bool;
    fn property(&self, state: BlockState, name: &str) -> Option<&'static str>;

    /// Break another block if its state still matches. Applies the player's
    /// normal permissions, drops and tool wear. Stops before breaking the
    /// tool and skips dispatching further callbacks.
    fn break_block(&mut self, pos: BlockPos, expected: BlockState) -> bool;
}
