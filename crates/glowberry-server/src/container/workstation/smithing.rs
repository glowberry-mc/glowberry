use glowberry_data::{
    SyncedRegistry,
    recipes::{SmithingResult, find_smithing_recipe},
};
use glowberry_protocol::item::{Component, ComponentType, ComponentValue as Value, ItemStack};

pub(super) fn smith(inputs: &[ItemStack; 3]) -> Option<ItemStack> {
    let [_, base, addition] = inputs;
    let items = inputs
        .each_ref()
        .map(|stack| (!stack.is_empty()).then(|| stack.item()));
    match find_smithing_recipe(items)?.1 {
        SmithingResult::Transform(item, count) => {
            Some(ItemStack::new(item, count, base.patch().cloned()))
        }
        SmithingResult::Trim(pattern) => {
            let provider = ComponentType::from_name("minecraft:provides_trim_material")?;
            let material = match addition.patch().and_then(|p| p.get(provider)) {
                Some(Some(Component::Other(value))) => value.clone(),
                Some(_) => return None,
                None => {
                    let id = SyncedRegistry::get("minecraft:trim_material")?
                        .id_of(addition.item().trim_material()?)?;
                    Value::VarInt(id as i32 + 1)
                }
            };
            let ty = ComponentType::from_name("minecraft:trim")?;
            let pattern = i32::from(pattern) + 1;
            // Compare the trim itself. Saved patch order can change when a
            // player enchants, damages or renames an already trimmed item.
            if let Some(Some(Component::Other(Value::Record(old)))) =
                base.patch().and_then(|p| p.get(ty))
                && let [Value::VarInt(previous), Value::VarInt(design)] = old.as_ref()
                && *design == pattern
                && matches!(material, Value::VarInt(id) if id == *previous)
            {
                return None;
            }
            let trim = Value::Record([material, Value::VarInt(pattern)].into());
            Some(
                base.with_count(1)
                    .with_component(ty, Some(Component::Other(trim))),
            )
        }
    }
}
