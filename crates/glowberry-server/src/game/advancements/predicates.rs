//! Conditions are read from the shared image. Missing event data fails a
//! condition, so a new predicate cannot silently award an advancement.

use super::{Game, Player, Victim, tree};
use crate::{
    entity::{Entities, Slot},
    game::{
        storage::lock::{matches as item, member, qualified, range},
        tables::{self, Cast, Scene, Who},
    },
    world::{Dimension, World},
};
use glowberry_data::{BlockState, SyncedRegistry, TagKey};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};
use smallvec::SmallVec;

type Point = [f64; 3];

#[derive(Default)]
pub(in crate::game) struct Event<'a> {
    pub item: Option<&'a ItemStack>,
    pub ingredients: &'a [ItemStack],
    pub at: Option<BlockPos>,
    pub state: Option<BlockState>,
    pub position: Option<Point>,
    pub start: Option<Point>,
    pub from: Option<Dimension>,
    pub entity: Option<&'a str>,
    pub mob: Option<Slot>,
    pub victim: Option<Victim>,
    pub parents: Option<[Slot; 2]>,
    pub direct: Option<&'a str>,
    pub victims: &'a [&'a str],
    pub bystanders: &'a [i32],
    pub struck: &'a [i32],
    pub source_id: Option<i32>,
    pub direct_id: Option<i32>,
    pub taken: Option<f32>,
    pub damage: Option<&'a str>,
    pub dealt: f32,
    pub blocked: bool,
    pub recipe: Option<&'a str>,
    pub loot: Option<&'a str>,
    pub count: Option<i32>,
    pub looking_at: Option<&'a str>,
}

fn fields(value: &Tag, mut check: impl FnMut(&str, &Tag) -> bool) -> bool {
    value.as_compound().is_some_and(|obj| {
        obj.iter()
            .all(|(key, value)| check(key.strip_prefix("minecraft:").unwrap_or(key), value))
    })
}
fn all(value: &Tag, mut check: impl FnMut(&Tag) -> bool) -> bool {
    value
        .as_list()
        .is_some_and(|list| list.iter().all(&mut check))
}

fn distance(test: &Tag, a: Point, b: Point) -> bool {
    let [x, y, z] = std::array::from_fn(|i| (a[i] - b[i]).abs());
    fields(test, |key, v| match key {
        "x" => range(v, x),
        "y" => range(v, y),
        "z" => range(v, z),
        "horizontal" => range(v, x.hypot(z)),
        "absolute" => range(v, x.hypot(z).hypot(y)),
        _ => false,
    })
}

pub(in crate::game) fn block(test: &Compound, state: BlockState) -> bool {
    test.get("blocks")
        .is_none_or(|v| member("minecraft:block", v, state.block().name()))
        && test.get("state").is_none_or(|v| properties(v, state))
}

/// Whether a block has the values, or values within the ranges, wanted.
pub(in crate::game) fn properties(test: &Tag, state: BlockState) -> bool {
    fields(test, |key, value| {
        let Some(actual) = state.get_str(key) else {
            return false;
        };
        if let Some(bounds) = value.as_compound() {
            bounds.iter().all(|(bound, value)| {
                let Some(limit) = value.as_str() else {
                    return false;
                };
                if state.with_str(key, limit).is_none() {
                    return false;
                }
                let order = match (actual.parse::<i32>(), limit.parse::<i32>()) {
                    (Ok(a), Ok(b)) => a.cmp(&b),
                    _ => actual.cmp(limit),
                };
                match bound {
                    "min" => order.is_ge(),
                    "max" => order.is_le(),
                    _ => false,
                }
            })
        } else {
            Some(actual) == value.as_str()
        }
    })
}

fn biome_at(game: &Game, position: Point) -> &'static str {
    let biome = game.world.biome(position.map(|n| n.floor() as i32));
    SyncedRegistry::get("minecraft:worldgen/biome")
        .unwrap()
        .entries[biome as usize]
}

fn location(game: &Game, position: Point, test: &Tag, clicked: Option<BlockState>) -> bool {
    let [x, y, z] = position.map(|n| n.floor() as i32);
    let at = BlockPos::new(x, y, z);
    fields(test, |key, v| match key {
        "position" => fields(v, |axis, test| match axis {
            "x" => range(test, position[0]),
            "y" => range(test, position[1]),
            "z" => range(test, position[2]),
            _ => false,
        }),
        "dimension" => v.as_str() == Some(game.dimension().id()),
        "biomes" => member("minecraft:worldgen/biome", v, biome_at(game, position)),
        "structures" => v
            .as_str()
            .is_some_and(|id| game.world.inside_structure(at, id)),
        "block" => v
            .as_compound()
            .is_some_and(|c| block(c, clicked.unwrap_or_else(|| game.world.block(at)))),
        "smokey" => {
            v.as_bool()
                == Some(crate::block::hive::smoke_from(at, |pos| {
                    game.world.block(pos)
                }))
        }
        _ => false,
    })
}

#[derive(Clone, Copy)]
struct Subject<'a> {
    kind: &'a str,
    position: Point,
    slot: Option<Slot>,
    player: Option<usize>,
}

impl<'a> Subject<'a> {
    fn entity(game: &Game, id: i32) -> Option<Self> {
        if let Some(slot) = game.entities.by_id(id) {
            return Some(Self {
                kind: game.entities.description(slot).0,
                position: game.entities.identity(slot).2,
                slot: Some(slot),
                player: None,
            });
        }
        let index = game.players.iter().position(|p| p.entity_id == id)?;
        Some(Self {
            kind: "minecraft:player",
            position: game.players[index].position,
            slot: None,
            player: Some(index),
        })
    }
}

struct Check<'a> {
    game: &'a Game,
    index: usize,
    event: &'a Event<'a>,
}

impl<'a> Check<'a> {
    fn player(&self, index: usize) -> Subject<'a> {
        Subject {
            kind: "minecraft:player",
            position: self.game.players[index].position,
            player: Some(index),
            slot: None,
        }
    }
    fn subject(&self, kind: &'a str) -> Subject<'a> {
        Subject {
            kind,
            position: self
                .event
                .position
                .unwrap_or(self.player(self.index).position),
            player: None,
            slot: None,
        }
    }
    fn mob(&self, slot: Slot) -> Subject<'a> {
        let entities = &self.game.entities;
        Subject {
            kind: entities.description(slot).0,
            position: entities.identity(slot).2,
            player: None,
            slot: Some(slot),
        }
    }

    fn entity(&self) -> Option<Subject<'a>> {
        self.event
            .mob
            .map(|slot| self.mob(slot))
            .or_else(|| {
                self.event
                    .source_id
                    .and_then(|id| Subject::entity(self.game, id))
            })
            .or_else(|| self.event.entity.map(|name| self.subject(name)))
    }

    fn properties(&self, test: &Tag, subject: Subject<'_>) -> bool {
        let g = self.game;
        let p = &g.players[self.index];
        let mob = subject
            .slot
            .filter(|s| s.is_mob())
            .map(|s| g.entities.mob(s));
        fields(test, |key, v| match key {
            "entity_type" => member("minecraft:entity_type", v, subject.kind),
            "location" => location(g, subject.position, v, None),
            "stepping_on" => {
                let mut pos = subject.position;
                pos[1] -= 0.2;
                location(g, pos, v, None)
            }
            "distance" => distance(v, p.position, subject.position),
            "flags" => fields(v, |name, flag| match mob {
                Some(mob) if name == "is_baby" => flag.as_bool() == Some(mob.age < 0),
                _ => {
                    let flag = Compound::new().with(name, flag.clone());
                    self.general_properties(key, flag, subject)
                }
            }),
            "equipment" => fields(v, |slot, wanted| {
                if let Some(m) = mob {
                    return item(wanted, &m.equipment(slot));
                }
                if subject.kind != "minecraft:player" {
                    return false;
                }
                let p = subject.player.map_or(p, |index| &g.players[index]);
                let stack = match slot {
                    "mainhand" => p.inventory.main_hand(),
                    "offhand" => p.inventory.off_hand(),
                    "head" => p.inventory.slot(5),
                    "chest" => p.inventory.slot(6),
                    "legs" => p.inventory.slot(7),
                    "feet" => p.inventory.slot(8),
                    _ => return false,
                };
                item(wanted, stack)
            }),
            "vehicle" => subject
                .player
                .and_then(|i| Subject::entity(g, g.players[i].controls.vehicle))
                .is_some_and(|vehicle| self.properties(v, vehicle)),
            "passenger" => subject.slot.is_some_and(|s| {
                g.entities
                    .links
                    .riders(g.entities.identity(s).0)
                    .filter_map(|id| Subject::entity(g, id))
                    .any(|r| self.properties(v, r))
            }),
            "components" => fields(v, |key, test| {
                mob.is_some_and(|m| {
                    let Some((kind, field)) = key.split_once('/') else {
                        return false;
                    };
                    let (id, sound) = match field {
                        "variant" => (m.variant, false),
                        "sound_variant" => (m.voice, true),
                        _ => return false,
                    };
                    kind == subject.kind.trim_start_matches("minecraft:")
                        && m.ty
                            .variant_name(id, sound)
                            .is_some_and(|variant| test.as_str() == Some(variant))
                })
            }),
            "type_specific/lightning" => fields(v, |key, test| {
                key == "blocks_set_on_fire" && self.event.count.is_some_and(|n| range(test, n))
            }),
            "type_specific/player" => fields(v, |key, test| {
                if key == "looking_at" {
                    let seen = self.event.looking_at;
                    return seen.is_some_and(|name| self.properties(test, self.subject(name)));
                }
                let test = Compound::new().with(key, test.clone());
                self.general_properties("type_specific/player", test, subject)
            }),
            _ => self.general_properties(key, v.clone(), subject),
        })
    }

    fn condition(&self, test: &Tag, subject: Subject<'_>) -> bool {
        let Some(obj) = test.as_compound() else {
            return self.general(test, subject);
        };
        let e = self.event;
        match obj.str("type") {
            Some("minecraft:all_of") => obj
                .get("terms")
                .is_some_and(|v| all(v, |t| self.condition(t, subject))),
            Some("minecraft:any_of") => obj
                .list("terms")
                .is_some_and(|list| list.iter().any(|t| self.condition(t, subject))),
            Some("minecraft:inverted") => {
                obj.get("term").is_some_and(|t| !self.condition(t, subject))
            }
            Some("minecraft:entity_properties") => obj
                .get("predicate")
                .is_some_and(|v| self.properties(v, subject)),
            Some("minecraft:match_tool") => obj
                .get("predicate")
                .zip(e.item)
                .is_some_and(|(v, stack)| item(v, stack)),
            Some("minecraft:match_block") => e.state.is_some_and(|state| block(obj, state)),
            Some("minecraft:location_check") => {
                obj.get("predicate").zip(e.at).is_some_and(|(v, at)| {
                    let offset = |key| obj.int(key).unwrap_or_default() as f64 + 0.5;
                    location(
                        self.game,
                        [
                            at.x as f64 + offset("offsetX"),
                            at.y as f64 + offset("offsetY"),
                            at.z as f64 + offset("offsetZ"),
                        ],
                        v,
                        e.state.filter(|_| {
                            !["offsetX", "offsetY", "offsetZ"]
                                .iter()
                                .any(|key| obj.contains(key))
                        }),
                    )
                })
            }
            _ => self.general(test, subject),
        }
    }

    /// What only a pack's advancement asks, a predicate by name included.
    fn general(&self, test: &Tag, subject: Subject<'_>) -> bool {
        let Some(test) = tables::test(test) else {
            return false;
        };
        let game = self.game;
        let who = match (subject.player, subject.slot) {
            (Some(index), _) => Who::Player(&game.players[index]),
            (_, Some(slot)) => Who::Slot(&game.entities, slot),
            // All that is known of this one is what it was.
            _ => return false,
        };
        let cast = Cast::around(&game.players, &game.entities).by(who);
        let mut scene = Scene::new(&game.world, cast, subject.position);
        scene.tool = self.event.item;
        scene.state = self.event.state;
        scene.passes(&test) == Ok(true)
    }

    fn general_properties(&self, key: &str, test: impl Into<Tag>, subject: Subject<'_>) -> bool {
        let test = Compound::new()
            .with("type", "minecraft:entity_properties")
            .with("entity", "this")
            .with("predicate", Compound::new().with(key, test));
        self.general(&Tag::compound(test), subject)
    }

    fn damage_type(&self, test: &Tag) -> bool {
        let Some(source) = self.event.damage else {
            return false;
        };
        fields(test, |key, v| match key {
            "direct_entity" => self
                .event
                .direct_id
                .and_then(|id| Subject::entity(self.game, id))
                .or_else(|| self.event.direct.map(|kind| self.subject(kind)))
                .is_some_and(|subject| self.properties(v, subject)),
            "source_entity" => self
                .entity()
                .is_some_and(|subject| self.properties(v, subject)),
            "tags" => all(v, |test| {
                let Some(obj) = test.as_compound() else {
                    return false;
                };
                obj.str("id")
                    .and_then(|s| {
                        TagKey::lookup("minecraft:damage_type", s.trim_start_matches('#'))
                    })
                    .is_some_and(|tag| {
                        crate::enchantments::damage_tag(source, tag)
                            == obj.bool("expected").unwrap_or(true)
                    })
            }),
            _ => false,
        })
    }

    fn field(&self, key: &str, v: &Tag) -> bool {
        let e = self.event;
        let g = self.game;
        let p = &g.players[self.index];
        match key {
            "player" => self.condition(v, self.player(self.index)),
            "parent" | "partner" => e.parents.is_some_and(|parents| {
                let slot = parents[usize::from(key == "partner")];
                self.condition(v, self.mob(slot))
            }),
            "bystander" => e.bystanders.iter().any(|&id| {
                Subject::entity(g, id).is_some_and(|subject| self.condition(v, subject))
            }),
            // Damage predicates still describe the attacker, even for a mob victim.
            "entity" if let Some(victim) = e.victim => self.condition(
                v,
                match victim {
                    Victim::Player(index) => self.player(index),
                    Victim::Entity(slot) => self.mob(slot),
                },
            ),
            "child" | "entity" | "source" | "cause" => self
                .entity()
                .is_some_and(|entity| self.condition(v, entity)),
            "lightning" => self.condition(v, self.subject("minecraft:lightning_bolt")),
            "projectile" => e
                .direct
                .is_some_and(|name| self.condition(v, self.subject(name))),
            "items" => all(v, |test| {
                p.inventory.watched_slots().iter().any(|s| item(test, s))
            }),
            "slots" => fields(v, |kind, test| {
                let slots = p.inventory.watched_slots();
                let n = slots
                    .iter()
                    .filter(|s| match kind {
                        "occupied" => !s.is_empty(),
                        "empty" => s.is_empty(),
                        "full" => !s.is_empty() && s.count() >= i32::from(s.max_stack_size()),
                        _ => false,
                    })
                    .count();
                range(test, n as i32)
            }),
            "ingredients" => distinct(v, e.ingredients, item),
            "item" | "fired_from_weapon" => e.item.is_some_and(|s| item(v, s)),
            "victims" if !e.struck.is_empty() => distinct(v, e.struck, |test, &id| {
                Subject::entity(g, id).is_some_and(|subject| self.condition(test, subject))
            }),
            "victims" => distinct(v, e.victims, |test, name| {
                self.condition(test, self.subject(name))
            }),
            "unique_entity_types" => range(
                v,
                e.victims
                    .iter()
                    .enumerate()
                    .filter(|(i, s)| !e.victims[..*i].contains(s))
                    .count() as i32,
            ),
            "killing_blow" => self.damage_type(v),
            "damage" => fields(v, |k, t| match k {
                "type" => self.damage_type(t),
                "dealt" => range(t, e.dealt),
                "taken" => e.taken.is_some_and(|n| range(t, n)),
                "source_entity" => self
                    .entity()
                    .is_some_and(|subject| self.properties(t, subject)),
                "blocked" => t.as_bool() == Some(e.blocked),
                _ => false,
            }),
            "effects" => v.as_compound().is_some_and(|effects| {
                effects.iter().all(|(id, test)| {
                    let id = qualified(id);
                    p.effects.iter().any(|effect| {
                        effect.id.name() == id
                            && fields(test, |field, value| match field {
                                "amplifier" => range(value, effect.amplifier),
                                "duration" => range(value, effect.duration),
                                "ambient" => value.as_bool() == Some(effect.ambient()),
                                "visible" => value.as_bool() == Some(effect.visible()),
                                _ => false,
                            })
                    })
                })
            }),
            "recipes" => e.recipe.is_some_and(|id| member("minecraft:recipe", v, id)),
            "loot_tables" => e
                .loot
                .is_some_and(|id| member("minecraft:loot_table", v, id)),
            "to" => v.as_str() == Some(g.dimension().id()),
            "from" => e.from.is_some_and(|dim| v.as_str() == Some(dim.id())),
            "level" | "num_bees_inside" | "count" | "signal_strength" => {
                e.count.is_some_and(|n| range(v, n))
            }
            "state" => e.state.is_some_and(|s| {
                fields(v, |key, value| {
                    s.get_str(key)
                        .is_some_and(|actual| Some(actual) == value.as_str())
                })
            }),
            "blocks" => e
                .state
                .is_some_and(|s| member("minecraft:block", v, s.block().name())),
            "location" => self.condition(v, self.player(self.index)),
            "start_position" => e.start.is_some_and(|start| location(g, start, v, None)),
            "distance" => e.start.or(e.position).is_some_and(|start| {
                if v.as_compound()
                    .is_some_and(|c| c.contains("min") || c.contains("max"))
                    || v.as_double().is_some()
                {
                    range(
                        v,
                        (p.position[0] - start[0]).hypot(p.position[2] - start[2]),
                    )
                } else {
                    distance(v, start, p.position)
                }
            }),
            _ => false,
        }
    }
}

fn distinct<T>(test: &Tag, values: &[T], matches: impl Fn(&Tag, &T) -> bool) -> bool {
    let mut remaining = values.iter().collect::<SmallVec<[_; 4]>>();
    all(test, |t| {
        let Some(at) = remaining.iter().position(|value| matches(t, value)) else {
            return false;
        };
        remaining.swap_remove(at);
        true
    })
}

impl Event<'_> {
    pub(super) fn matches(&self, game: &Game, index: usize, test: tree::Conditions) -> bool {
        let check = Check {
            game,
            index,
            event: self,
        };
        // All as one roll, so that one part being stopped fails it whole.
        let passes = tables::limited(|| {
            Ok(match test {
                tree::Conditions::Always => true,
                tree::Conditions::Structure(id) => {
                    let [x, y, z] = game.players[index].position.map(|n| n.floor() as i32);
                    game.world.inside_structure(BlockPos::new(x, y, z), id)
                }
                tree::Conditions::Predicate(ref test) => {
                    test.iter().all(|(key, value)| check.field(key, value))
                }
            })
        });
        passes == Ok(true)
    }
}

impl Game {
    pub(in crate::game) fn dimension_criteria(
        &mut self,
        index: usize,
        from: Dimension,
        origin: Point,
    ) {
        if self.dimension() == from {
            return;
        }
        self.trigger(
            index,
            "minecraft:changed_dimension",
            Event {
                from: Some(from),
                ..Default::default()
            },
        );
        if self.dimension() == Dimension::Nether && from == Dimension::Overworld {
            self.players[index].progress.nether_entry = Some(origin);
        } else if from == Dimension::Nether
            && let Some(start) = self.players[index].progress.nether_entry.take()
            && self.dimension() == Dimension::Overworld
        {
            self.trigger(
                index,
                "minecraft:nether_travel",
                Event {
                    start: Some(start),
                    ..Default::default()
                },
            );
        }
    }

    fn looking_at(&self, index: usize) -> Option<&'static str> {
        let slot = in_sight(&self.players[index], &self.world, &self.entities)?;
        Some(self.entities.mob(slot).type_id.name())
    }

    pub(in crate::game) fn using_item_criteria(&mut self, index: usize) {
        let Some(draw) = &self.players[index].draw else {
            return;
        };
        let item = draw.stack.clone();
        let looking_at = if item.item().name() == "minecraft:spyglass" {
            self.looking_at(index)
        } else {
            None
        };
        self.trigger(
            index,
            "minecraft:using_item",
            Event {
                item: Some(&item),
                looking_at,
                ..Default::default()
            },
        );
    }

    pub(super) fn location_criteria(&mut self, index: usize) {
        let biome = biome_at(self, self.players[index].position);
        self.dispatch(index, tree::for_biome(biome), Event::default());
    }

    pub(super) fn tick_locations(&mut self, index: usize) {
        let player = &mut self.players[index];
        player.progress.age = player.progress.age.wrapping_add(1);
        let location = player.progress.age.is_multiple_of(20);
        let pos = player.position;
        let levitating = if player.effects.level("minecraft:levitation") > 0 {
            Some(*player.progress.levitating.get_or_insert(pos))
        } else {
            player.progress.levitating = None;
            None
        };
        let riding = player.controls.vehicle != 0;
        let hitbox = player.hitbox();
        let falling = !player.on_ground && !player.flying && player.known_movement[1] < 0.;
        if location {
            self.location_criteria(index);
        }
        if let Some(start) = levitating {
            self.trigger(
                index,
                "minecraft:levitation",
                Event {
                    start: Some(start),
                    ..Default::default()
                },
            );
        }
        let mut lava = false;
        let mut visited = SmallVec::<[BlockState; 12]>::new();
        let generic = tree::listeners("minecraft:enter_block");
        let low = hitbox.min.map(|n| (n + 1e-5).floor() as i32);
        let high = hitbox.max.map(|n| (n - 1e-5).floor() as i32);
        for x in low[0]..=high[0] {
            for y in low[1]..=high[1] {
                for z in low[2]..=high[2] {
                    let at = BlockPos::new(x, y, z);
                    let state = self.world.block(at);
                    let name = state.block().name();
                    if !visited.contains(&state) {
                        visited.push(state);
                        let listeners = tree::for_block(name);
                        if !listeners.is_empty() || !generic.is_empty() {
                            self.dispatch(
                                index,
                                listeners.iter().chain(generic),
                                Event {
                                    at: Some(at),
                                    state: Some(state),
                                    ..Default::default()
                                },
                            );
                        }
                    }
                    // The client reports the descent. A honey block's
                    // collision face is inset one sixteenth from its cell.
                    if falling
                        && name == "minecraft:honey_block"
                        && pos[1] < f64::from(y) + 0.9375
                        && ((pos[0] - f64::from(x) - 0.5).abs() >= 0.73749
                            || (pos[2] - f64::from(z) - 0.5).abs() >= 0.73749)
                    {
                        self.trigger(
                            index,
                            "minecraft:slide_down_block",
                            Event {
                                at: Some(at),
                                state: Some(state),
                                ..Default::default()
                            },
                        );
                    }
                    lava |= name == "minecraft:lava";
                }
            }
        }
        if riding && let Some(slot) = self.entities.by_id(self.players[index].controls.vehicle) {
            let [x, y, z] = self.entities.identity(slot).2.map(|n| n.floor() as i32);
            lava |= self.world.block(BlockPos::new(x, y, z)).block().name() == "minecraft:lava";
        }
        if riding && lava {
            let start = *self.players[index].progress.lava_start.get_or_insert(pos);
            self.trigger(
                index,
                "minecraft:ride_entity_in_lava",
                Event {
                    start: Some(start),
                    ..Default::default()
                },
            );
        } else {
            self.players[index].progress.lava_start = None;
        }
    }
}

/// The nearest mob in a player's view that no block hides.
pub(in crate::game) fn in_sight(
    player: &Player,
    world: &World,
    entities: &Entities,
) -> Option<Slot> {
    use crate::game::ray::Ray;
    let actor = player.actor();
    let origin = actor.eye_position();
    let end = Ray::from_actor(&actor).point(100.);
    let ray = Ray::between(origin, end);
    let mut stop = ray.collision(world).map_or(1., |(_, time)| time);
    let area = glowberry_data::Aabb {
        min: std::array::from_fn(|i| origin[i].min(end[i]) - 1.),
        max: std::array::from_fn(|i| origin[i].max(end[i]) + 1.),
    };
    let mut seen = None;
    entities.visit_sections(&area, |slot| {
        if !slot.is_mob() {
            return;
        }
        let mob = entities.mob(slot);
        if mob.health > 0.
            && let Some(time) = ray.entry(&mob.bbox())
            && time < stop
        {
            stop = time;
            seen = Some(slot);
        }
    });
    seen
}
