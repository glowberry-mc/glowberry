use super::{
    Behaviour, Host, Interact, ItemAction, ItemPlacement, Support, SupportShape, shape,
    vanilla::{Family, bears_up, family, forced_solid, item_placements, streams, support},
};
use glowberry_data::{BlockId, BlockState, ItemId, StaticRegistry, property::Direction, tags};
/// Vanilla data the families read, looked up once.
pub struct Vanilla {
    /// Blocks fences, panes and walls ignore even when sturdy.
    pub connection_exceptions: [BlockId; 5],
    pub fire: [BlockId; 2],
    pub game_master: [BlockId; 7],
}

fn id(name: &str) -> BlockId {
    BlockId::from_name(name).unwrap_or_else(|| panic!("vanilla has {name}"))
}

impl Vanilla {
    fn load() -> Self {
        Self {
            connection_exceptions: [
                "barrier",
                "carved_pumpkin",
                "jack_o_lantern",
                "melon",
                "pumpkin",
            ]
            .map(id),
            fire: ["fire", "soul_fire"].map(id),
            game_master: [
                "command_block",
                "repeating_command_block",
                "chain_command_block",
                "structure_block",
                "jigsaw",
                "test_block",
                "test_instance_block",
            ]
            .map(id),
        }
    }
}

/// How a block next to flowing water or lava steers it. By default its shape
/// decides.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Streams {
    #[default]
    ByShape,
    /// A stream falling beside it isn't drawn down its side, however sturdy.
    Sheds,
    /// Pours through, though the block counts as solid.
    Passes,
}

/// Per-block facts beyond the generated data.
struct BlockRules<W: Host> {
    behaviour: &'static Behaviour<W>,
    support: SupportShape,
    /// Whether the block counts as solid, where its shape doesn't decide it.
    solid: Option<bool>,
    bubble_drag: Option<bool>,
    streams: Streams,
    /// Feet in it don't feel what is underneath.
    bears_up: bool,
    /// Replaces the family's reaction to a right click.
    interact: Option<Interact<W>>,
}

/// Behaviour for every block and item, indexed by id. Built once at startup.
pub struct Table<W: Host> {
    blocks: Vec<BlockRules<W>>,
    items: Vec<ItemPlacement>,
    vanilla: Vanilla,
    pub(crate) experimental: bool,
}
impl<W: Host> Table<W> {
    /// Resolve a family once, allowing the host to extend its shared callbacks.
    pub fn vanilla(resolve: impl Fn(Family) -> &'static Behaviour<W>) -> Self {
        let blocks = StaticRegistry::get("minecraft:block").unwrap();
        let items = StaticRegistry::get("minecraft:item").unwrap();
        let mut rules = Self {
            blocks: (0..blocks.entries.len())
                .map(|_| BlockRules {
                    behaviour: &Behaviour::DEFAULT,
                    support: SupportShape::Collision,
                    solid: None,
                    bubble_drag: None,
                    streams: Streams::default(),
                    bears_up: false,
                    interact: None,
                })
                .collect(),
            items: vec![ItemPlacement::None; items.entries.len()],
            vanilla: Vanilla::load(),
            experimental: false,
        };
        for (index, name) in blocks.entries.iter().enumerate() {
            let block = BlockId(index as u16);
            let name = name.strip_prefix("minecraft:").unwrap();
            if let Some(behaviour) = family(name, block) {
                let callbacks = resolve(behaviour);
                assert_eq!(callbacks.family, behaviour, "{name}");
                rules.register(block, callbacks);
            }
            if let Some(support) = support(name) {
                rules.set_support(block, support);
            }
            if let Some(solid) = forced_solid(name) {
                rules.set_solid(block, solid);
            }
            rules.set_streams(block, streams(name));
            rules.set_bears_up(block, bears_up(name));
        }
        item_placements(blocks.entries, &mut rules.items);
        rules
    }
    /// Select the wire walk once, while registering the level's block families.
    pub fn enable_experimental_redstone(&mut self) {
        self.experimental = true;
        for rule in &mut self.blocks {
            if rule.behaviour.family == Family::Wire {
                rule.behaviour = &Behaviour::EXPERIMENTAL_WIRE;
            } else if rule.behaviour.family == Family::Rail {
                rule.behaviour = &Behaviour::EXPERIMENTAL_RAIL;
            }
        }
    }

    pub fn connection_exception(&self, state: BlockState) -> bool {
        self.vanilla.connection_exceptions.contains(&state.block())
    }
    /// Gives `block` a behaviour, replacing whatever it had.
    pub fn register(&mut self, block: BlockId, behaviour: &'static Behaviour<W>) {
        self.blocks[usize::from(block.0)].behaviour = behaviour;
    }

    /// Sets the shape other blocks rest on, if it isn't the collision shape.
    pub fn set_support(&mut self, block: BlockId, support: SupportShape) {
        self.blocks[usize::from(block.0)].support = support;
    }

    /// Makes `block` count as solid, or not, whatever its shape.
    pub fn set_solid(&mut self, block: BlockId, solid: bool) {
        self.blocks[usize::from(block.0)].solid = Some(solid);
    }

    /// Allows this block to start a bubble column, with the given drag direction.
    pub fn set_bubble_base(&mut self, block: BlockId, drag: bool) {
        self.blocks[usize::from(block.0)].bubble_drag = Some(drag);
    }

    pub fn bubble_base(&self, state: BlockState) -> Option<bool> {
        let id = state.block().0;
        self.blocks[usize::from(id)].bubble_drag.or_else(|| {
            if tags::block::ENABLES_BUBBLE_COLUMN_PUSH_UP.contains(id) {
                Some(false)
            } else {
                tags::block::ENABLES_BUBBLE_COLUMN_DRAG_DOWN
                    .contains(id)
                    .then_some(true)
            }
        })
    }

    pub fn set_streams(&mut self, block: BlockId, streams: Streams) {
        self.blocks[usize::from(block.0)].streams = streams;
    }

    /// Whether the block keeps a stream from pouring over the edge beneath it.
    pub fn dams_streams(&self, state: BlockState) -> bool {
        state.data().stops_movement()
            || self.counts_as_solid(state)
                && self.blocks[usize::from(state.block().0)].streams != Streams::Passes
    }

    /// Whether a stream falling beside the block is drawn down it, where `face`
    /// is the one on the side away from the stream.
    pub fn guides_streams(&self, state: BlockState, face: Direction) -> bool {
        self.blocks[usize::from(state.block().0)].streams != Streams::Sheds
            && self.face_supports(state, face, Support::Full)
    }

    /// Keeps the floor under this block from slowing whatever stands in it.
    pub fn set_bears_up(&mut self, block: BlockId, bears_up: bool) {
        self.blocks[usize::from(block.0)].bears_up = bears_up;
    }

    pub fn bears_up(&self, state: BlockState) -> bool {
        self.blocks[usize::from(state.block().0)].bears_up
    }

    /// Gives one block its own reaction to right clicks, whatever its family does.
    pub fn set_interact(&mut self, block: BlockId, interact: Interact<W>) {
        self.blocks[usize::from(block.0)].interact = Some(interact);
    }

    /// What a right click on `state` does.
    pub fn interact(&self, state: BlockState) -> Interact<W> {
        let rules = &self.blocks[usize::from(state.block().0)];
        rules.interact.unwrap_or(rules.behaviour.interact)
    }

    pub fn register_item(&mut self, item: ItemId, placement: ItemPlacement) {
        self.items[usize::from(item.0)] = placement;
    }

    pub fn behaviour(&self, state: BlockState) -> &'static Behaviour<W> {
        self.blocks[usize::from(state.block().0)].behaviour
    }

    pub fn item(&self, item: ItemId) -> ItemPlacement {
        self.items[usize::from(item.0)]
    }

    pub fn item_action(&self, item: ItemId) -> Option<ItemAction> {
        match self.item(item) {
            ItemPlacement::Action(action) | ItemPlacement::BlockAction(_, action) => Some(action),
            _ => None,
        }
    }

    /// Whether `face` of `state` can hold something up.
    pub fn face_supports(&self, state: BlockState, face: Direction, support: Support) -> bool {
        match self.blocks[usize::from(state.block().0)].support {
            SupportShape::Collision => {
                shape::face_supports(state.data().collision.boxes(), face, support)
            }
            SupportShape::Empty => false,
            SupportShape::Full => true,
            SupportShape::Custom(boxes) => shape::face_supports(&boxes(state), face, support),
        }
    }

    pub fn is_fire(&self, state: BlockState) -> bool {
        self.vanilla.fire.contains(&state.block())
    }

    /// Command, structure, jigsaw and test blocks.
    pub fn needs_operator(&self, state: BlockState) -> bool {
        self.vanilla.game_master.contains(&state.block())
    }

    /// Vanilla's older notion of a solid block, which signs and banners use.
    pub fn counts_as_solid(&self, state: BlockState) -> bool {
        self.blocks[usize::from(state.block().0)]
            .solid
            .unwrap_or_else(|| shape::solid_by_shape(state))
    }
    pub fn is_door(&self, state: BlockState) -> bool {
        self.behaviour(state).family == Family::Door
    }
}
