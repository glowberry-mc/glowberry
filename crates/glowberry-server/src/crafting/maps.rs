//! A map preview still names the old map. Only taking it allocates a new,
//! blank map in the level's shared map directory. No map pixels stay resident.

use std::{fs, io, path::Path};

use glowberry_nbt::{Compound, Limits, Tag, read_gzip_file, write_disk_gzip};

use super::{ComponentType, ItemStack, V, set, value};

const ID: &str = "minecraft:map_id";
const PROCESS: &str = "minecraft:map_post_processing";

fn source(world: &Path, stack: &ItemStack) -> Option<Compound> {
    let V::VarInt(id) = value(stack, ID)? else {
        return None;
    };
    let path = world.join(format!("data/minecraft/maps/{id}.dat"));
    let (_, mut root) = read_gzip_file(path, Limits::network()).ok()?;
    let data = root.as_compound_mut()?.remove("data")?.into_compound()?;
    let scale = data.get("scale").map_or(Some(0), Tag::as_byte)?;
    matches!(scale, 0..=3).then_some(data)
}

pub fn preview(
    world: Option<&Path>,
    grid: &[ItemStack],
    book: &crate::recipe_book::RecipeBook,
) -> ItemStack {
    let stack = super::evaluate_grid(3, 3, grid, book);
    if value(&stack, PROCESS).is_some() && world.and_then(|path| source(path, &stack)).is_none() {
        return ItemStack::EMPTY;
    }
    stack
}

pub fn finish(
    world: Option<&Path>,
    stack: ItemStack,
    shift: bool,
    has_room: impl FnOnce() -> bool,
) -> Option<ItemStack> {
    if value(&stack, PROCESS).is_none() {
        return Some(stack);
    }
    if shift && !has_room() {
        return None;
    }
    let world = world?;
    let source = source(world, &stack)?;
    let scale = source.byte("scale").unwrap_or_default() + 1;
    let span = 128_i64 << scale;
    let centre = |pos: i32| {
        let cell = (i64::from(pos) + 64).div_euclid(span);
        (cell * span + span / 2 - 64) as i32
    };
    let mut data = Compound::new()
        .with("dimension", source.str("dimension")?)
        .with("scale", scale)
        .with("xCenter", centre(source.int("xCenter")?))
        .with("zCenter", centre(source.int("zCenter")?))
        .with("colors", Tag::byte_array(vec![0; 128 * 128]));
    for key in ["trackingPosition", "unlimitedTracking"] {
        if let Some(value) = source.get(key) {
            data.insert(key, value.clone());
        }
    }
    let id = save(&world.join("data/minecraft/maps"), data, shift)
        .map_err(|error| {
            tracing::error!(%error, "could not extend map");
        })
        .ok()?;
    let stack = stack.with_component(ComponentType::from_name(PROCESS)?, None);
    Some(set(&stack, ID, V::VarInt(id)))
}

fn save(dir: &Path, data: Compound, shift: bool) -> io::Result<i32> {
    let counter = dir.join("last_id.dat");
    let mut last = read_gzip_file(&counter, Limits::network())
        .map_err(io::Error::other)?
        .1;
    let fields = last
        .as_compound_mut()
        .and_then(|root| root.compound_mut("data"))
        .ok_or(io::ErrorKind::InvalidData)?;
    let mut id = fields.int("map").ok_or(io::ErrorKind::InvalidData)?;
    // A crash after writing the map can leave the counter one behind.
    // Never overwrite an existing map, even with a stale counter.
    let root = Tag::compound(
        Compound::new()
            .with("DataVersion", glowberry_data::WORLD_VERSION)
            .with("data", data),
    );
    let mut allocate = || -> io::Result<i32> {
        loop {
            id = id.checked_add(1).ok_or(io::ErrorKind::InvalidData)?;
            match fs::File::create_new(dir.join(format!("{id}.dat"))) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                file => write_disk_gzip(file?, "", &root).map_err(io::Error::other)?,
            }
            return Ok(id);
        }
    };
    let taken = allocate()?;
    // A vanilla quick move processes both the moved stack and its copy.
    // Only the first id reaches the player, but both maps persist.
    if shift {
        allocate()?;
    }
    fields.insert("map", id);
    let temp = counter.with_extension("dat.new");
    write_disk_gzip(fs::File::create(&temp)?, "", &last).map_err(io::Error::other)?;
    fs::rename(temp, counter)?;
    Ok(taken)
}
