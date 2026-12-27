mod schema;

use bytes::BufMut;
use uuid::Uuid;

use super::{
    ComponentType, ItemStack, ReadContext, StackCodec, check_registry_id, read_len,
    read_registry_id, registry_entries,
};
use crate::{
    DecodeError, Reader, WriteExt,
    nbt::{self, Accounter, Compound, Limits, Tag},
};

#[derive(Clone, Debug)]
pub enum Component {
    Integer(i32),
    Text(Tag),
    Lore(Box<[Tag]>),
    Enchantments(Box<[Enchantment]>),
    EntityData(EntityData),
    CustomData(CompoundData),
    Container(Box<[Option<ItemStack>]>),
    BlockState(Box<[BlockStateProperty]>),
    Other(ComponentValue),
}

/// Enchantments and block properties are maps, so their order means nothing.
impl PartialEq for Component {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Integer(a), Self::Integer(b)) => a == b,
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Lore(a), Self::Lore(b)) => a == b,
            (Self::Enchantments(a), Self::Enchantments(b)) => same_entries(a, b),
            (Self::EntityData(a), Self::EntityData(b)) => a == b,
            (Self::CustomData(a), Self::CustomData(b)) => a == b,
            (Self::Container(a), Self::Container(b)) => a == b,
            (Self::BlockState(a), Self::BlockState(b)) => same_entries(a, b),
            (Self::Other(a), Self::Other(b)) => a == b,
            _ => false,
        }
    }
}

/// Whether both hold the same entries, in any order. No entry comes twice.
pub(super) fn same_entries<T: PartialEq>(a: &[T], b: &[T]) -> bool {
    a.len() == b.len() && a.iter().all(|entry| b.contains(entry))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Enchantment {
    /// The id in the synced enchantment registry.
    pub id: i32,
    pub level: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EntityData {
    /// The id in the entity or block entity type registry.
    pub kind: i32,
    pub data: CompoundData,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockStateProperty {
    pub name: Box<str>,
    pub value: Box<str>,
}

/// NBT known to have a compound root.
#[derive(Clone, Debug, PartialEq)]
pub struct CompoundData(pub(super) Tag);

impl CompoundData {
    pub fn new(compound: Compound) -> Self {
        Self(Tag::compound(compound))
    }

    pub fn as_compound(&self) -> &Compound {
        self.0.as_compound().expect("compound root")
    }
}

/// Values for components that currently need wire support but no game logic.
/// Records retain field order and floating-point values retain their wire bits.
#[derive(Clone, Debug, PartialEq)]
pub enum ComponentValue {
    Unit,
    Bool(bool),
    VarInt(i32),
    Int(i32),
    Long(i64),
    Float(u32),
    Double(u64),
    String(Box<str>),
    Uuid(Uuid),
    Nbt(Tag),
    Optional(Option<Box<Self>>),
    List(Box<[Self]>),
    Record(Box<[Self]>),
    RegistryTag(Box<str>),
    RegistryList(Box<[Self]>),
    Stack(ItemStack),
    Component(Box<Component>),
}

impl ComponentType {
    /// The registry and the wire offset of a component that names one entry.
    /// A holder with an inline form reserves zero for that form.
    pub(super) fn entry_registry(self) -> Option<(&'static str, i32)> {
        let name = self.name().strip_prefix("minecraft:")?;
        match schema::component_shape(name).ok()? {
            schema::Shape::Registry(registry) => Some((registry, 0)),
            schema::Shape::RegistryOrInline(registry, _) => Some((registry, 1)),
            _ => None,
        }
    }

    pub(super) fn read_value(
        self,
        r: &mut Reader<'_>,
        context: &mut ReadContext,
        depth: usize,
    ) -> Result<Component, DecodeError> {
        context.read_value(depth)?;
        let component = match self
            .name()
            .strip_prefix("minecraft:")
            .unwrap_or(self.name())
        {
            "max_stack_size" => Component::Integer(read_integer(r, context, 1, 99)?),
            "max_damage" => Component::Integer(read_integer(r, context, 1, i32::MAX)?),
            "repair_cost" | "damage" => Component::Integer(read_integer(r, context, 0, i32::MAX)?),
            "custom_name" | "item_name" => Component::Text(read_text(r, context, false)?),
            "lore" => Component::Lore(read_list(r, 256, |r| read_text(r, context, false))?),
            "enchantments" | "stored_enchantments" => {
                Component::Enchantments(read_list(r, r.remaining() / 2, |r| {
                    let id = read_registry_id(r, "minecraft:enchantment")?;
                    let level = u8::try_from(r.varint()?)
                        .map_err(|_| DecodeError::Invalid("invalid enchantment level"))?;
                    if level == 0 && context.codec == StackCodec::Untrusted {
                        return Err(DecodeError::Invalid("invalid enchantment level"));
                    }
                    Ok(Enchantment { id, level })
                })?)
            }
            "entity_data" | "block_entity_data" => {
                let registry = if self.name() == "minecraft:entity_data" {
                    "minecraft:entity_type"
                } else {
                    "minecraft:block_entity_type"
                };
                Component::EntityData(EntityData {
                    kind: read_registry_id(r, registry)?,
                    data: read_compound(r, context)?,
                })
            }
            "custom_data" | "bucket_entity_data" => {
                Component::CustomData(read_compound(r, context)?)
            }
            "container" => Component::Container(read_list(r, 256, |r| {
                if r.bool()? {
                    ItemStack::read_template(r, context, depth + 1).map(Some)
                } else {
                    Ok(None)
                }
            })?),
            "block_state" => Component::BlockState(read_list(r, r.remaining() / 2, |r| {
                Ok(BlockStateProperty {
                    name: r.string(32_767)?.into(),
                    value: r.string(32_767)?.into(),
                })
            })?),
            "dispense_behavior" => {
                let tag = read_nbt(r, context, Limits::network())?;
                let canonical = super::dispense::canonical(&tag).ok_or(DecodeError::Invalid(
                    "invalid dispenser behaviour component",
                ))?;
                Component::Other(ComponentValue::Nbt(canonical))
            }
            name => Component::Other(schema::component_shape(name)?.read(r, context, depth)?),
        };
        Ok(component)
    }
}

impl Component {
    pub(super) fn write(&self, out: &mut impl BufMut) -> Result<(), DecodeError> {
        match self {
            Self::Integer(value) => out.put_varint(*value),
            Self::Text(text) => write_nbt(text, out)?,
            Self::Lore(lines) => {
                out.put_varint(lines.len() as i32);
                for line in lines {
                    write_nbt(line, out)?;
                }
            }
            Self::Enchantments(enchantments) => {
                out.put_varint(enchantments.len() as i32);
                for enchantment in enchantments {
                    out.put_varint(enchantment.id);
                    out.put_varint(i32::from(enchantment.level));
                }
            }
            Self::EntityData(entity) => {
                out.put_varint(entity.kind);
                write_nbt(&entity.data.0, out)?;
            }
            Self::CustomData(data) => write_nbt(&data.0, out)?,
            Self::Container(items) => {
                out.put_varint(items.len() as i32);
                for item in items {
                    out.put_bool(item.is_some());
                    if let Some(item) = item {
                        item.write_template(out);
                    }
                }
            }
            Self::BlockState(properties) => {
                out.put_varint(properties.len() as i32);
                for property in properties {
                    out.put_string(&property.name);
                    out.put_string(&property.value);
                }
            }
            Self::Other(value) => value.write(out)?,
        }
        Ok(())
    }
}

impl ComponentValue {
    pub(crate) fn write(&self, out: &mut impl BufMut) -> Result<(), DecodeError> {
        match self {
            Self::Unit => {}
            Self::Bool(value) => out.put_bool(*value),
            Self::VarInt(value) => out.put_varint(*value),
            Self::Int(value) => out.put_i32(*value),
            Self::Long(value) => out.put_i64(*value),
            Self::Float(bits) => out.put_u32(*bits),
            Self::Double(bits) => out.put_u64(*bits),
            Self::String(value) => out.put_string(value),
            Self::Uuid(value) => out.put_uuid(*value),
            Self::Nbt(value) => write_nbt(value, out)?,
            Self::Optional(value) => {
                out.put_bool(value.is_some());
                if let Some(value) = value {
                    value.write(out)?;
                }
            }
            Self::RegistryTag(tag) => {
                out.put_varint(0);
                out.put_string(tag);
            }
            Self::RegistryList(values) => {
                out.put_varint(values.len() as i32 + 1);
                for value in values {
                    value.write(out)?;
                }
            }
            Self::List(values) => {
                out.put_varint(values.len() as i32);
                for value in values {
                    value.write(out)?;
                }
            }
            Self::Record(values) => {
                for value in values {
                    value.write(out)?;
                }
            }
            Self::Stack(stack) => stack.write_template(out),
            Self::Component(value) => value.write(out)?,
        }
        Ok(())
    }
}

fn read_list<T>(
    r: &mut Reader<'_>,
    max: usize,
    mut read: impl FnMut(&mut Reader<'_>) -> Result<T, DecodeError>,
) -> Result<Box<[T]>, DecodeError> {
    // Every list used here has at least one byte per element.
    let count = read_len(r, max.min(r.remaining()))?;
    read_elements(r, count, &mut read)
}

fn read_elements<T>(
    r: &mut Reader<'_>,
    count: usize,
    mut read: impl FnMut(&mut Reader<'_>) -> Result<T, DecodeError>,
) -> Result<Box<[T]>, DecodeError> {
    // Grow with successfully read values, including for truncated packets.
    let mut values = Vec::new();
    for _ in 0..count {
        values.push(read(r)?);
    }
    Ok(values.into_boxed_slice())
}

fn read_integer(
    r: &mut Reader<'_>,
    context: &ReadContext,
    min: i32,
    max: i32,
) -> Result<i32, DecodeError> {
    let value = r.varint()?;
    if context.codec == StackCodec::Untrusted && !(min..=max).contains(&value) {
        return Err(DecodeError::Invalid("item component integer out of range"));
    }
    Ok(value)
}

fn write_nbt(tag: &Tag, out: &mut impl BufMut) -> Result<(), DecodeError> {
    tag.try_write_network(out)
        .map_err(|_| DecodeError::Invalid("invalid item component NBT"))
}

fn read_nbt(
    r: &mut Reader<'_>,
    context: &mut ReadContext,
    limits: Limits,
) -> Result<Tag, DecodeError> {
    let limit = if context.codec == StackCodec::Untrusted {
        limits.max_bytes.min(context.nbt_left)
    } else {
        limits.max_bytes
    };
    let mut accounter = Accounter::new(Limits::new(limit, limits.max_depth));
    let tag = nbt::read_network_slice_with_accounter(r.slice_mut(), &mut accounter)
        .map_err(|_| DecodeError::Invalid("invalid item component NBT"))?;
    if context.codec == StackCodec::Untrusted {
        context.nbt_left -= accounter.used();
    }
    Ok(tag)
}

fn read_compound(
    r: &mut Reader<'_>,
    context: &mut ReadContext,
) -> Result<CompoundData, DecodeError> {
    let tag = read_nbt(r, context, Limits::network())?;
    if tag.as_compound().is_none() {
        return Err(DecodeError::Invalid("expected item component compound"));
    }
    Ok(CompoundData(tag))
}

fn read_text(
    r: &mut Reader<'_>,
    context: &mut ReadContext,
    trusted_text: bool,
) -> Result<Tag, DecodeError> {
    let limits = if trusted_text && context.codec == StackCodec::Trusted {
        Limits::unlimited()
    } else {
        Limits::network()
    };
    let text = read_nbt(r, context, limits)?;
    match &text {
        Tag::String(_) => Ok(text),
        Tag::List(list) if !list.is_empty() => Ok(text),
        Tag::Compound(fields)
            if [
                "text",
                "translate",
                "keybind",
                "score",
                "selector",
                "nbt",
                "object",
            ]
            .iter()
            .any(|field| fields.contains(field)) =>
        {
            Ok(text)
        }
        _ => Err(DecodeError::Invalid("invalid item text component")),
    }
}
