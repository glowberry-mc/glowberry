//! Fell a natural tree by sneaking and breaking a log with an axe.

use std::collections::HashSet;

use glowberry_mod_api::{BlockBreak, BlockPos, BlockState, BreakHandler, Mod, Registrar, TagKey};

pub static MOD: Mod = Mod {
    id: "timber",
    register,
};

// Includes the log the player broke. A larger component stays standing.
const MAX_LOGS: usize = 256;

struct Timber {
    logs: TagKey,
    leaves: TagKey,
    axes: TagKey,
}

fn register(registrar: &mut dyn Registrar) -> Result<(), String> {
    let tag = |registry, name| {
        registrar
            .tag(registry, name)
            .ok_or_else(|| format!("missing tag {name}"))
    };
    let timber = Timber {
        logs: tag("minecraft:block", "minecraft:logs")?,
        leaves: tag("minecraft:block", "minecraft:leaves")?,
        axes: tag("minecraft:item", "minecraft:axes")?,
    };
    registrar.after_block_break(Box::new(timber));
    Ok(())
}

impl BreakHandler for Timber {
    fn after_break(&self, action: &mut dyn BlockBreak, origin: BlockPos, state: BlockState) {
        if !action.sneaking()
            || !action.held_item_has_tag(self.axes)
            || !action.block_has_tag(state, self.logs)
        {
            return;
        }

        let mut natural = false;
        let mut tree = vec![(origin, state)];
        let mut seen = HashSet::from([origin]);
        let mut next = 0;
        while let Some(&(pos, _)) = tree.get(next) {
            next += 1;
            for neighbour in neighbours(pos) {
                if !seen.insert(neighbour) {
                    continue;
                }
                let state = action.block(neighbour);
                if action.block_has_tag(state, self.logs) {
                    if tree.len() == MAX_LOGS {
                        return;
                    }
                    tree.push((neighbour, state));
                } else if action.block_has_tag(state, self.leaves)
                    && action.property(state, "persistent") == Some("false")
                    && action.property(state, "distance") == Some("1")
                {
                    natural = true;
                }
            }
        }
        if natural {
            for (pos, state) in tree.into_iter().skip(1) {
                // An update from an earlier break may have changed this block.
                if action.block(pos) == state && !action.break_block(pos, state) {
                    break;
                }
            }
        }
    }
}

fn neighbours(pos: BlockPos) -> [BlockPos; 6] {
    [
        BlockPos::new(pos.x, pos.y - 1, pos.z),
        BlockPos::new(pos.x, pos.y + 1, pos.z),
        BlockPos::new(pos.x - 1, pos.y, pos.z),
        BlockPos::new(pos.x + 1, pos.y, pos.z),
        BlockPos::new(pos.x, pos.y, pos.z - 1),
        BlockPos::new(pos.x, pos.y, pos.z + 1),
    ]
}
