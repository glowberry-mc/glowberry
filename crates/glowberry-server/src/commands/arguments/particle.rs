//! The particle id selects the schema for the adjacent SNBT compound.
//! Parse once, before any branches of an execute chain run.
use super::*;
use glowberry_protocol::packets::play::{ParticleEffect as Effect, VibrationTarget};

pub(in crate::game::commands) struct Particle {
    pub id: i32,
    pub name: String,
    pub effect: Effect,
}

pub(in crate::game::commands) fn parse_particle(
    reader: &mut Cursor<'_>,
) -> Result<Particle, CommandError> {
    let name = normalise_id(parse_resource_location(reader)?).into_owned();
    let id = StaticRegistry::get("minecraft:particle_type")
        .and_then(|registry| registry.id_of(&name))
        .ok_or_else(|| {
            CommandError::with_args("particle.notFound", [name.clone().into()], Some(reader.pos))
        })?;
    let data = if reader.peek() == Some('{') {
        snbt::parse_compound(reader)?
    } else {
        Compound::new()
    };
    let effect = options(name.strip_prefix("minecraft:").unwrap_or(&name), &data)
        .map_err(|why| CommandError::with_args("particle.invalidOptions", [why.into()], None))?;
    Ok(Particle {
        id: id as i32,
        name,
        effect,
    })
}

fn unknown(registry: &str, id: &str) -> String {
    let name = normalise_id(id);
    format!("Unknown registry key in ResourceKey[minecraft:root / minecraft:{registry}]: {name}")
}

fn either(first: &str, second: &str) -> String {
    format!("Failed to parse either. First: {first}; Second: {second}")
}

fn absent(key: &str, data: &Compound) -> String {
    let value = snbt::write(&Tag::compound(data.clone()), 4096).unwrap_or_else(|| "<...>".into());
    format!("No key {key} in MapLike[{value}]")
}

fn options(kind: &str, data: &Compound) -> Result<Effect, String> {
    let required = |keys: &[&str]| {
        let mut errors = Vec::new();
        for key in keys {
            if !data.contains(key) {
                errors.push(absent(key, data));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    };
    let field = |key| data.get(key).ok_or_else(|| format!("No key {key}"));
    let number = |key| {
        field(key)?
            .as_float()
            .ok_or_else(|| "Not a number".to_owned())
    };
    let integer = |key| {
        field(key)?
            .as_int()
            .ok_or_else(|| "Not a number".to_owned())
    };
    let positive = |key| {
        let n = integer(key)?;
        if n > 0 {
            Ok(n)
        } else {
            Err(format!("Value must be positive: {n}"))
        }
    };
    let power = || data.get("power").map_or(Ok(1.), |_| number("power"));
    Ok(match kind {
        "block" | "block_marker" | "falling_dust" | "dust_pillar" | "block_crumble" => {
            required(&["block_state"])?;
            let tag = field("block_state")?;
            let state = tag.as_compound();
            let name = tag
                .as_str()
                .or_else(|| state?.str("id"))
                .ok_or("No block id")?;
            let block = BlockId::from_name(&normalise_id(name)).ok_or_else(|| {
                let error = unknown("block", name);
                if state.is_some() {
                    either(&either("Not a string", &error), "Not a string")
                } else {
                    either(&either(&error, &format!("Not a map: {name:?}")), &error)
                }
            })?;
            let mut value = block.default_state();
            if let Some(properties) = state.and_then(|s| s.compound("properties")) {
                for (key, v) in properties.iter() {
                    if let Some(next) = v.as_str().and_then(|v| value.with_str(key, v)) {
                        value = next;
                    }
                }
            }
            Effect::Block(value.0.into())
        }
        "item" => {
            required(&["item"])?;
            let tag = field("item")?;
            let short;
            let stack = if let Some(name) = tag.as_str() {
                short = Compound::new().with("id", name);
                &short
            } else {
                tag.as_compound().ok_or("Expected an item stack")?
            };
            let name = stack.str("id").ok_or_else(|| absent("id", stack))?;
            let invalid = |why: &str| {
                if tag.as_str().is_some() {
                    either(&format!("Not a map: {name:?}"), why)
                } else {
                    either(why, "Not a string")
                }
            };
            let item = ItemId::from_name(&normalise_id(name))
                .ok_or_else(|| invalid(&unknown("item", name)))?;
            if item.0 == 0 {
                return Err(invalid(&format!("Item must not be {}", item.name())));
            }
            if let Some(count) = stack.int("count")
                && !(1..=99).contains(&count)
            {
                return Err(format!("Value must be within range [1;99]: {count}"));
            }
            Effect::Item(ItemStack::from_nbt(stack).map_err(|e| e.to_string())?)
        }
        "dust" | "dust_color_transition" => {
            let transition = kind == "dust_color_transition";
            let (from, to) = if transition {
                required(&["scale", "to_color", "from_color"])?;
                (
                    colour(field("from_color")?, false)?,
                    Some(colour(field("to_color")?, false)?),
                )
            } else {
                required(&["scale", "color"])?;
                (colour(field("color")?, false)?, None)
            };
            let scale = number("scale")?;
            if !(0.01..=4.).contains(&scale) {
                return Err(format!("Value must be within range [0.01;4.0]: {scale:?}"));
            }
            Effect::Dust { from, to, scale }
        }
        "entity_effect" | "flash" | "tinted_leaves" => {
            required(&["color"])?;
            Effect::Colour(colour(field("color")?, true)?)
        }
        "effect" | "instant_effect" => Effect::Spell {
            colour: data
                .get("color")
                .map_or(Ok(u32::MAX), |v| colour(v, false))?,
            power: power()?,
        },
        "dragon_breath" => Effect::Scalar(power()?),
        "sculk_charge" => {
            required(&["roll"])?;
            Effect::Scalar(number("roll")?)
        }
        "shriek" => {
            required(&["delay"])?;
            Effect::Delay(integer("delay")?)
        }
        "current_down" => {
            required(&["radius"])?;
            let radius = number("radius")?;
            if radius < 0. {
                return Err(format!("Value must be non-negative: {radius:?}"));
            }
            Effect::Scalar(radius)
        }
        "bubble_column_up" => {
            let chance = data
                .get("pop_chance")
                .map_or(Ok(0.), |_| number("pop_chance"))?;
            if !(0.0..=1.0).contains(&chance) {
                return Err(format!("Value must be within range [0.0;1.0]: {chance:?}"));
            }
            Effect::Scalar(chance)
        }
        "geyser" | "geyser_base" | "geyser_poof" | "geyser_plume" => {
            let impulse = if matches!(kind, "geyser_base" | "geyser_poof") {
                required(&["burst_impulse_base", "water_blocks"])?;
                Some(number("burst_impulse_base")?)
            } else {
                required(&["water_blocks"])?;
                None
            };
            Effect::Geyser {
                water: positive("water_blocks")?,
                impulse,
            }
        }
        "trail" => {
            required(&["duration", "color", "target"])?;
            Effect::Trail {
                target: vector(field("target")?)?,
                colour: colour(field("color")?, false)?,
                duration: positive("duration")?,
            }
        }
        "vibration" => {
            required(&["arrival_in_ticks", "destination"])?;
            let dest = data
                .compound("destination")
                .ok_or("Expected a position source")?;
            match dest.str("type").map(normalise_id).as_deref() {
                Some("minecraft:entity") => {
                    return Err("Entity position sources are not allowed".into());
                }
                Some("minecraft:block") => {}
                Some(id) => return Err(unknown("position_source_type", id)),
                None => return Err(absent("type", dest)),
            }
            let pos = dest.get("pos").ok_or_else(|| absent("pos", dest))?;
            let [x, y, z] = vector(pos)
                .map_err(|_| "Input is not a list of 3 ints")?
                .map(|n| n as i32);
            Effect::Vibration {
                target: VibrationTarget::Block(BlockPos::new(x, y, z)),
                ticks: integer("arrival_in_ticks")?,
            }
        }
        _ => Effect::Simple,
    })
}

fn vector<const N: usize>(tag: &Tag) -> Result<[f64; N], String> {
    let mut result = [0.; N];
    match tag {
        Tag::List(values) if values.len() == N => {
            for (out, v) in result.iter_mut().zip(values) {
                *out = v.as_double().ok_or("Not a number")?;
            }
        }
        Tag::IntArray(values) if values.len() == N => {
            for (out, v) in result.iter_mut().zip(values) {
                *out = f64::from(*v);
            }
        }
        _ => return Err(format!("Input is not a list of {N} elements")),
    }
    Ok(result)
}

fn colour(tag: &Tag, alpha: bool) -> Result<u32, String> {
    if let Some(value) = tag.as_int() {
        return Ok(value as u32);
    }
    let invalid = |why: String| either("Not a number", &why);
    let [r, g, b, a] = if alpha {
        vector(tag).map_err(invalid)?
    } else {
        let [r, g, b] = vector(tag).map_err(invalid)?;
        [r, g, b, 1.]
    };
    Ok(u32::from_be_bytes(
        [a, r, g, b].map(|v| (v as f32 * 255.).floor() as i32 as u8),
    ))
}
