//! One allowance per book or sign, including filtered text. The depth limit
//! alone cannot bound a separator copied into every gap in a list of names.

use glowberry_nbt::{Compound, Tag, mutf8};
use glowberry_protocol::item::{Component, ComponentValue as Value, ItemStack};

use super::{BlockEntityData, Failure::Limit, Game, Resolved, Source};

const TAG: usize = 96;

pub(super) struct Budget {
    bytes: usize,
    lookups: usize,
}

impl Budget {
    pub fn new() -> Self {
        Self::limited(usize::MAX)
    }

    pub fn limited(bytes: usize) -> Self {
        Self {
            bytes: bytes.min(1024 * 1024),
            lookups: 128,
        }
    }

    /// Count selector searches and source reads, including cached misses.
    pub fn lookup(&mut self) -> Resolved<()> {
        self.lookups = self.lookups.checked_sub(1).ok_or(Limit)?;
        Ok(())
    }

    pub fn stop(&mut self) {
        self.bytes = 0;
    }

    pub fn spend(&mut self, bytes: usize) -> Resolved<()> {
        self.bytes = self.bytes.checked_sub(bytes).ok_or(Limit)?;
        Ok(())
    }

    fn string(&mut self, value: &str) -> Resolved<()> {
        self.spend(value.len())?;
        if value.len() > u16::MAX as usize / 2 && mutf8::encoded_len(value) > u16::MAX as usize {
            return Err(Limit);
        }
        Ok(())
    }

    /// Charge the whole subtree before copying it. A fixed cost per tag
    /// covers its slot and container overhead even for empty strings.
    pub fn charge(&mut self, value: &Tag) -> Resolved<()> {
        self.visit(value, 0)
    }

    fn visit(&mut self, value: &Tag, depth: usize) -> Resolved<()> {
        // A resolved component level can add both a compound and an extra list.
        if depth > 128 {
            return Err(Limit);
        }
        self.spend(TAG)?;
        match value {
            Tag::String(s) => self.string(s)?,
            Tag::List(parts) => {
                if parts.len() > self.bytes / TAG {
                    return Err(Limit);
                }
                for part in parts {
                    self.visit(part, depth + 1)?;
                }
            }
            Tag::Compound(fields) => self.fields(fields, depth)?,
            Tag::ByteArray(a) => self.spend(size_of_val(a.as_ref()))?,
            Tag::IntArray(a) => self.spend(size_of_val(a.as_ref()))?,
            Tag::LongArray(a) => self.spend(size_of_val(a.as_ref()))?,
            _ => {}
        }
        Ok(())
    }

    fn fields(&mut self, fields: &Compound, depth: usize) -> Resolved<()> {
        for (key, child) in fields.iter() {
            self.string(key)?;
            self.visit(child, depth + 1)?;
        }
        Ok(())
    }

    pub fn copy(&mut self, value: &Tag) -> Resolved<Tag> {
        self.charge(value)?;
        Ok(value.clone())
    }

    /// Check variable-sized data in place before the save codecs allocate.
    /// Charge the larger of the live payload and its saved form, even if the
    /// requested path is missing or a component has no saved representation.
    pub fn snapshot(&mut self, game: &Game, source: &Source) -> Resolved<Tag> {
        let mut live = Self { ..*self };
        let data = match source {
            Source::Storage(id) => {
                let empty = Compound::new();
                let data = game.world.command_storage(id).unwrap_or(&empty);
                live.fields(data, 0)?;
                data.clone()
            }
            &Source::Block(pos) => {
                if let Some(block) = game.world.block_entity(pos) {
                    live.block(&block.data)?;
                    block.data.view_nbt(pos, game.world.game_time())
                } else {
                    Compound::new()
                }
            }
            &(Source::Position(conn) | Source::SelectedItem(conn)) => {
                let mut data = Compound::new();
                if let Some(player) = game.all_players().find(|player| player.conn == conn) {
                    if matches!(source, Source::Position(_)) {
                        data.insert("Pos", Tag::list(player.position.map(Tag::Double)));
                    } else {
                        let item = player.inventory.main_hand();
                        live.stack(item)?;
                        if let Some(item) = item.to_nbt(|_| {}) {
                            data.insert("SelectedItem", item);
                        }
                    }
                }
                data
            }
            // Its codecs write everything at once, so what is copied before
            // the check below stops at what one entity can hold.
            &Source::Player(conn) => game.snapshot_player(conn).unwrap_or_default(),
            &Source::Entity(dim, slot) => (game.entity_sets())
                .find(|&(dimension, ..)| dimension == dim)
                .and_then(|(_, _, entities)| entities.snapshot_data(slot))
                .unwrap_or_default(),
        };
        let root = Tag::compound(data);
        self.charge(&root)?;
        self.bytes = self.bytes.min(live.bytes);
        Ok(root)
    }

    fn block(&mut self, block: &BlockEntityData) -> Resolved<()> {
        match block {
            BlockEntityData::Storage(storage) => {
                if let Some(extra) = &storage.extra {
                    self.fields(extra, 0)?;
                }
                storage.items.iter().try_for_each(|item| self.stack(item))
            }
            BlockEntityData::Display(d) => {
                self.fields(&d.extra, 0)?;
                d.contents
                    .items()
                    .iter()
                    .try_for_each(|item| self.stack(item))
            }
            BlockEntityData::Campfire(fire) => {
                self.fields(&fire.extra, 0)?;
                fire.items.iter().try_for_each(|item| self.stack(item))
            }
            BlockEntityData::Furnace(furnace) => {
                self.fields(&furnace.extra, 0)?;
                self.fields(&furnace.recipes_used, 1)?;
                furnace.items.iter().try_for_each(|item| self.stack(item))
            }
            BlockEntityData::Lectern(desk) => {
                self.fields(&desk.extra, 0)?;
                self.stack(&desk.book)
            }
            BlockEntityData::Sign(sign) => {
                self.fields(&sign.extra, 0)?;
                sign.faces.iter().try_for_each(|face| self.fields(face, 1))
            }
            BlockEntityData::Brush(brush) => self.fields(&brush.data, 0),
            BlockEntityData::Hive(hive) => self.fields(&hive.data, 0),
            BlockEntityData::Command(block) => {
                self.fields(&block.save(glowberry_nbt::Compound::new()), 0)
            }
            BlockEntityData::Structure(block) => {
                self.fields(&block.save(glowberry_nbt::Compound::new()), 0)
            }
            BlockEntityData::Instance(block) => {
                self.fields(&block.save(glowberry_nbt::Compound::new()), 0)
            }
            BlockEntityData::Test(block) => {
                self.fields(&block.save(glowberry_nbt::Compound::new()), 0)
            }
            BlockEntityData::Jigsaw(block) => {
                self.fields(&block.save(glowberry_nbt::Compound::new()), 0)
            }
            BlockEntityData::Beacon(beacon) => beacon
                .extra
                .as_ref()
                .map_or(Ok(()), |extra| self.fields(extra, 0)),
            BlockEntityData::Conduit(data, _) | BlockEntityData::Unmodelled(data) => {
                self.fields(data, 0)
            }
            BlockEntityData::Sensor(sensor) => {
                sensor.extra().map_or(Ok(()), |extra| self.fields(extra, 0))
            }
            BlockEntityData::Catalyst(catalyst) => catalyst
                .extra()
                .map_or(Ok(()), |extra| self.fields(extra, 0)),
            BlockEntityData::Gateway(gateway) => gateway
                .extra()
                .map_or(Ok(()), |extra| self.fields(extra, 0)),
            BlockEntityData::Spring(spring) => {
                spring.extra().map_or(Ok(()), |extra| self.fields(extra, 0))
            }
            BlockEntityData::Comparator(_)
            | BlockEntityData::Moving(_)
            | BlockEntityData::EndPortal => Ok(()),
        }
    }

    fn stack(&mut self, stack: &ItemStack) -> Resolved<()> {
        let Some(patch) = stack.patch() else {
            return Ok(());
        };
        self.spend(TAG * patch.removed().len())?;
        self.fields(patch.kept(), 0)?;
        for (_, component) in patch.added() {
            self.component(component)?;
        }
        Ok(())
    }

    fn component(&mut self, component: &Component) -> Resolved<()> {
        self.spend(TAG)?;
        match component {
            Component::Integer(_) => Ok(()),
            Component::Text(text) => self.charge(text),
            Component::Lore(lines) => lines.iter().try_for_each(|line| self.charge(line)),
            Component::Enchantments(entries) => self.spend(TAG * entries.len()),
            Component::EntityData(entity) => self.fields(entity.data.as_compound(), 0),
            Component::CustomData(data) => self.fields(data.as_compound(), 0),
            Component::Container(slots) => {
                self.spend(TAG * slots.len())?;
                slots.iter().flatten().try_for_each(|item| self.stack(item))
            }
            Component::BlockState(properties) => properties.iter().try_for_each(|property| {
                self.spend(TAG + property.name.len() + property.value.len())
            }),
            Component::Other(value) => self.value(value),
        }
    }

    fn value(&mut self, value: &Value) -> Resolved<()> {
        self.spend(TAG)?;
        match value {
            Value::String(s) | Value::RegistryTag(s) => self.string(s),
            Value::Nbt(tag) => self.charge(tag),
            Value::Optional(Some(inner)) => self.value(inner),
            Value::List(values) | Value::Record(values) | Value::RegistryList(values) => {
                values.iter().try_for_each(|v| self.value(v))
            }
            Value::Stack(stack) => self.stack(stack),
            Value::Component(component) => self.component(component),
            Value::Unit
            | Value::Bool(_)
            | Value::VarInt(_)
            | Value::Int(_)
            | Value::Long(_)
            | Value::Float(_)
            | Value::Double(_)
            | Value::Uuid(_)
            | Value::Optional(None) => Ok(()),
        }
    }
}
