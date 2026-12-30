//! `/damage`. Built to the datapack probe's `damage` recordings.
use super::{
    chain::{Body, Source},
    teleport::{name_of, pick, place},
    vanilla::ENTITY,
    *,
};
use crate::entity::{BOATS, CARTS, CRYSTALS, ITEMS, ORBS, PROPS, Slot};
use crate::game::{boats::VehicleHit, effects::Living, fixtures::Force, projectiles::HitSource};
use crate::loot::enchantment_level;
use crate::vitals::DamageKind;
use glowberry_data::{
    EntityTypeId,
    tags::{damage_type as harm, entity_type::FALL_DAMAGE_IMMUNE},
};

const TYPES: &str = "minecraft:damage_type";

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let argument = Builder::argument;
    let entity = |name| argument(name, ENTITY);
    let amount = CommandArgument::Float {
        min: Some(0.),
        max: None,
    };
    let place = argument("location", CommandArgument::Vec3 { auto_center: true });
    let kind = argument("damageType", CommandArgument::Resource(TYPES))
        .lists_registry(|_, _, prefix| {
            let types = glowberry_data::SyncedRegistry::get(TYPES);
            suggest_ids(
                types.into_iter().flat_map(|r| r.entries.iter().copied()),
                prefix,
            )
        })
        .executes(damage)
        .then(literal("at").then(place.executes(damage)))
        .then(
            literal("by").then(
                entity("entity")
                    .executes(damage)
                    .then(literal("from").then(entity("cause").executes(damage))),
            ),
        );
    commands.register(
        literal("damage")
            .requires(2)
            .then(entity("target").then(argument("amount", amount).executes(damage).then(kind))),
    );
}

fn damage(game: &mut Game, sender: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let source = Source::new(game, sender);
    let target = pick(game, source, context.get("target"))?[0];
    let Some(&Argument::Float(amount)) = context.get("amount") else {
        unreachable!()
    };
    let kind = match context.get("damageType") {
        Some(Argument::String(name)) => DamageKind::named(name).expect("a checked damage type"),
        _ => DamageKind::Generic,
    };
    let one = |name| {
        context
            .get(name)
            .map(|entity| pick(game, source, Some(entity)))
            .transpose()
            .map(|picked| picked.map(|picked| picked[0]))
    };
    let direct = one("entity")?;
    let cause = one("cause")?.or(direct);
    // A victim is knocked away from whatever hit it, whoever is to blame.
    let from = direct.and_then(|id| Body::find(game, id)).map(|b| b.pos);
    let hit = HitSource {
        cause: cause.zip(from),
        direct,
        position: match context.get("location") {
            Some(Argument::Position(at)) => Some(place(game, source, at)),
            _ => None,
        },
        ordered: true,
        ..HitSource::default()
    };
    let who = name_of(game, target);
    let hurt = game.damage_entity(target, amount, kind, hit);
    game.enter(source.dimension());
    if !hurt {
        return Err(CommandError::new("commands.damage.invulnerable"));
    }
    let done = Text::translate("commands.damage.success", [amount.into(), who.into()]);
    feedback(game, sender, done);
    Ok(1)
}

impl Game {
    /// Hits anything there is, in whichever dimension. Returns whether that
    /// did something to it.
    fn damage_entity(&mut self, id: i32, amount: f32, kind: DamageKind, hit: HitSource) -> bool {
        match Living::enter(self, id) {
            Some(Living::Player(index)) => self.hurt_with_source(index, kind, amount, hit),
            Some(Living::Stand(slot)) => self.damage_stand(slot, amount, kind, hit),
            Some(Living::Mob(slot)) => {
                let weapon = hit
                    .cause
                    .and_then(|(id, _)| self.players.iter().find(|p| p.entity_id == id))
                    .map(|player| player.inventory.main_hand());
                let looting = weapon.map_or(0, |w| enchantment_level(w, "minecraft:looting"));
                self.damage_mob_from(slot, amount, kind.registry_name(), hit, looting, false)
            }
            None => {
                let place = self
                    .entity_sets()
                    .find_map(|(dim, _, pool)| Some((dim, pool.by_id(id)?)));
                let Some((dimension, slot)) = place else {
                    return false;
                };
                self.enter(dimension);
                if let Some((owner, part)) = self.entities.by_part(id) {
                    return self.damage_mob_from(
                        owner,
                        amount,
                        kind.registry_name(),
                        HitSource { part, ..hit },
                        0,
                        false,
                    );
                }
                self.damage_thing(slot, amount, kind, hit)
            }
        }
    }

    /// The same for what isn't alive. Most of it can't be hurt.
    fn damage_thing(&mut self, slot: Slot, amount: f32, kind: DamageKind, hit: HitSource) -> bool {
        if self.entities.removed(slot) {
            return false;
        }
        if kind.has(harm::IS_FALL)
            && let Some(id) = EntityTypeId::from_name(self.entities.description(slot).0)
            && FALL_DAMAGE_IMMUNE.contains(id.0)
        {
            return false;
        }
        let striker = hit
            .cause
            .and_then(|(id, _)| self.players.iter().find(|p| p.entity_id == id));
        let creative = striker.is_some_and(|p| p.game_mode == play::GameMode::Creative);
        let bypass = kind.has(harm::BYPASSES_INVULNERABILITY);
        let vehicle_hit = if creative {
            VehicleHit::Creative
        } else if bypass {
            VehicleHit::Bypass
        } else {
            VehicleHit::Normal
        };
        let blast = kind.has(harm::IS_EXPLOSION);
        let fire = kind.has(harm::IS_FIRE);
        match slot.pool() {
            ITEMS | ORBS => self.hurt_drop(slot, kind, amount, creative || bypass),
            _ if self.entities.is_guided(slot) => {
                self.break_guided(slot, true);
                true
            }
            BOATS => self.hurt_boat(slot, amount, vehicle_hit),
            CARTS => self.hurt_cart(slot, amount, vehicle_hit, blast || fire),
            _ if slot.is_fixture() => {
                let force = if bypass {
                    Force::Fatal
                } else if blast {
                    Force::Blast
                } else {
                    Force::Hit
                };
                let blow = self.blow_by(hit.cause.map(|(id, _)| id), force);
                self.knock(slot, blow)
            }
            PROPS if self.entities.prop(slot).is_knot() => {
                self.break_knot(self.entities.prop(slot).id)
            }
            CRYSTALS if fire => false,
            CRYSTALS if blast => {
                let gone = self.entities.crystal_mut(slot).destroy(creative || bypass);
                if gone {
                    self.crystal_lost(slot, hit.cause.map(|(id, _)| id));
                }
                gone
            }
            CRYSTALS => self.hit_crystal(slot, hit.cause.map(|(id, _)| id), creative || bypass),
            _ => false,
        }
    }
}
