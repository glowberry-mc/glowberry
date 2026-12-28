//! Trades use the same scene, conditions, number providers and item
//! modifiers as loot. Only inline definitions exist at registry load time.
use std::rc::Rc;

use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::item::ItemStack;

use super::{
    CACHE, Cast, Changes, Definition, Number, Ran, Roll, Scene, Stack, Test, Who,
    decode::{self, Decoded, Decoder, Map, Names, Needs, unsupported},
    functions::item,
    item::component_type,
};
use crate::{
    entity::mob::{Mob, villager::Offer},
    loot::LootRandom,
    world::World,
};

pub(super) struct Trade {
    predicate: Option<Test>,
    wants: StackSpec,
    second: Option<StackSpec>,
    gives: StackSpec,
    modifier: Option<Changes>,
    double_price: Option<Names>,
    uses: Number<i32>,
    xp: Number<i32>,
    discount: Number<f32>,
}

struct StackSpec {
    one: ItemStack,
    count: Number<i32>,
}

fn fields(map: Map<'_>, allowed: &[&str]) -> Decoded<()> {
    if let Some((field, _)) = map.fields.iter().find(|(key, _)| !allowed.contains(key)) {
        return Err(unsupported(&format!("trade field {field}")));
    }
    Ok(())
}

impl StackSpec {
    fn read(decoder: &mut Decoder, value: &Tag) -> Decoded<Self> {
        let map = Map::of(value)?;
        fields(map, &["id", "count", "components"])?;
        let id = item(map.need("id")?)?;
        let count = map
            .maybe("count", |v| Number::read(decoder, v))?
            .unwrap_or(Number::Fixed(1));
        let mut one = ItemStack::new(id, 1, None);
        if let Some(components) = map.get("components") {
            let mut patch = Compound::new();
            for (key, value) in Map::of(components)?.fields.iter() {
                let kind = component_type(key)?;
                if kind.name() == "minecraft:additional_trade_cost" {
                    return Err(format!("{key} is not a persistent trade component"));
                }
                let value = kind
                    .canonical_nbt(value)
                    .ok_or_else(|| format!("invalid {key} component"))?;
                patch.insert(kind.name(), value);
            }
            if super::fields(&patch) > 8192 {
                return Err("trade components exceed 8 KiB".into());
            }
            let data = Compound::new()
                .with("id", id.name())
                .with("count", 1)
                .with("components", patch);
            one = ItemStack::from_nbt(&data).map_err(|e| e.to_string())?;
            if one.patch().is_some_and(|patch| !patch.kept().is_empty()) {
                return Err(unsupported("saved-only trade components"));
            }
            if one.max_stack_size() == 0 {
                return Err("empty item stack".into());
            }
        }
        Ok(Self { one, count })
    }

    fn roll(&self, roll: &mut Roll<'_>, extra: i32) -> Ran<ItemStack> {
        // Vanilla wraps both the doubling and the addition before clamping.
        // A negative total drops the offer (the trade probe's overflow case).
        let count = self
            .count
            .or_zero(roll)?
            .wrapping_add(extra)
            .clamp(0, i32::from(self.one.max_stack_size()));
        Ok(self.one.with_count(count))
    }
}

fn check(value: &serde_json::Value, depth: usize) -> Decoded<()> {
    if depth > 32 {
        return Err("trade nested more than 32 deep".into());
    }
    match value {
        serde_json::Value::Object(map) => {
            for child in map.values() {
                check(child, depth + 1)?;
            }
        }
        serde_json::Value::Array(list) => {
            for child in list {
                check(child, depth + 1)?;
            }
        }
        serde_json::Value::Null => return Err("null field in trade".into()),
        serde_json::Value::Number(n)
            if n.as_f64()
                .is_none_or(|v| v < i32::MIN as f64 || v > i32::MAX as f64) =>
        {
            return Err("number out of range".into());
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn read(text: &str) -> Decoded<Trade> {
    let json = serde_json::from_str(text).map_err(|e| e.to_string())?;
    check(&json, 0)?;
    let tag = decode::tag(&json);
    let map = Map::of(&tag)?;
    fields(
        map,
        &[
            "merchant_predicate",
            "wants",
            "additional_wants",
            "gives",
            "given_item_modifier",
            "double_trade_price_enchantments",
            "max_uses",
            "xp",
            "reputation_discount",
        ],
    )?;
    let mut decoder = Decoder::default();
    let trade = Trade {
        predicate: map.maybe("merchant_predicate", |t| Test::read(&mut decoder, t))?,
        wants: StackSpec::read(&mut decoder, map.need("wants")?)?,
        second: map.maybe("additional_wants", |t| StackSpec::read(&mut decoder, t))?,
        gives: StackSpec::read(&mut decoder, map.need("gives")?)?,
        modifier: map.maybe("given_item_modifier", |t| Changes::read(&mut decoder, t))?,
        double_price: map.maybe("double_trade_price_enchantments", |tag| {
            Names::read("minecraft:enchantment", tag)
        })?,
        uses: map
            .maybe("max_uses", |t| Number::read(&mut decoder, t))?
            .unwrap_or(Number::Fixed(4)),
        xp: map
            .maybe("xp", |t| Number::read(&mut decoder, t))?
            .unwrap_or(Number::Fixed(1)),
        discount: map
            .maybe("reputation_discount", |t| Number::read(&mut decoder, t))?
            .unwrap_or(Number::Fixed(0.0)),
    };
    if let Some((kind, name, _)) = decoder.refs.first() {
        return Err(format!(
            "{} {name} is unavailable when trades load",
            kind.dir()
        ));
    }
    let missing = decoder.needs.beyond(Needs::COMMAND);
    if missing != Needs::default() {
        return Err(format!("trade cannot supply {}", missing.names()));
    }
    Ok(trade)
}

pub(crate) fn offer(
    path: &'static str,
    text: &'static str,
    mob: &Mob,
    world: &World,
    rng: &mut dyn LootRandom,
    maps: &super::ChestMaps,
) -> Ran<Option<Offer>> {
    let trade = CACHE.with_borrow_mut(|cache| {
        cache.renew();
        cache.trades.get(path).cloned()
    });
    let trade = if let Some(known) = trade {
        known
    } else {
        super::spend(1 + text.len() as u32)?;
        let trade = read(text).map_err(|why| {
            tracing::error!(path, why, "couldn't read a loaded trade");
            super::Stopped
        })?;
        let trade = Rc::new(trade);
        CACHE.with_borrow_mut(|cache| cache.trades.insert(path, trade.clone()));
        trade
    };
    let mut scene = Scene::new(world, Cast::default().by(Who::Mob(mob)), mob.pos);
    scene.maps = Some(maps);
    scene.join(rng, |roll| {
        if !super::conditions::clear(&trade.predicate, roll)? {
            return Ok(None);
        }
        let mut sell = Stack::new(&trade.gives.roll(roll, 0)?);
        if let Some(modifier) = &trade.modifier {
            modifier.apply(&mut sell, roll)?;
        }
        if maps.waiting.get().is_some() {
            return Ok(None);
        }
        let mut extra = sell.take_cost()?;
        let sell = sell.whole();
        // Vanilla never rolls the price of a discarded map.
        if sell.is_empty() {
            return Ok(None);
        }
        if extra != 0
            && let Some(double) = &trade.double_price
        {
            let stored = crate::enchantments::list(&sell, true);
            let ids = double.members(roll)?;
            roll.spend(super::steps(ids.len().saturating_mul(stored.len())))?;
            if stored.iter().any(|e| ids.contains(&(e.id as u16))) {
                extra = extra.wrapping_mul(2);
            }
        }
        let buy = trade.wants.roll(roll, extra)?;
        let buy_b = match &trade.second {
            Some(spec) => spec.roll(roll, 0)?,
            None => ItemStack::EMPTY,
        };
        if buy.is_empty() || (trade.second.is_some() && buy_b.is_empty()) {
            return Ok(None);
        }
        // A villager can retain five levels of offers. Keep even a
        // full menu inside the packet budget after modifiers run.
        let mut size = 0;
        for stack in [&buy, &buy_b, &sell] {
            if stack.patch().is_some()
                && let Some(saved) = stack.to_nbt(|_| {})
            {
                size += super::fields(&saved);
            }
        }
        if size > 8192 {
            tracing::warn!(path, "trade components exceed 8 KiB");
            return Err(super::Stopped);
        }
        super::spend(size as u32)?;
        super::spend_stack()?;
        Ok(Some(Offer {
            buy,
            buy_b,
            sell,
            uses: 0,
            reward_exp: true,
            demand: 0,
            special_price: 0,
            max_uses: trade.uses.or_zero(roll)?.max(1),
            xp: trade.xp.or_zero(roll)?.max(0),
            price_multiplier: trade.discount.or_zero(roll)?.max(0.0),
        }))
    })
}
