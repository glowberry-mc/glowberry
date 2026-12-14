use glowberry_data::{ItemId, StaticRegistry, block};
use glowberry_nbt::Tag;
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::*;
use crate::{
    entity::{
        CLOUDS,
        arrow::Pickup,
        projectile::{self, ProjectileType},
    },
    game::{
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        projectiles::Shot,
    },
    world::chunk::ChunkPos,
};

const CENTRE: [f64; 3] = [8.0, 80.0, 8.0];

fn fixture() -> (TestWorld, Game) {
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-potions-{}", uuid::Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    join_probe(&mut game, [1.0, 80.0, 8.0]);
    game.world.set_block(BlockPos::new(8, 79, 8), block::STONE);
    (dir, game)
}

fn custom(item: &str, scale: Option<f32>) -> ItemStack {
    let mut effects = vec![Tag::compound(
        Compound::new()
            .with("id", "minecraft:poison")
            .with("duration", 333)
            .with("amplifier", 1_i8),
    )];
    if item == "minecraft:splash_potion" {
        effects.push(Tag::compound(
            Compound::new()
                .with("id", "minecraft:instant_damage")
                .with("duration", 1),
        ));
    }
    let mut patch = Compound::new().with(
        "minecraft:potion_contents",
        Compound::new()
            .with("potion", "minecraft:swiftness")
            .with("custom_effects", effects),
    );
    if let Some(scale) = scale {
        patch.insert("minecraft:potion_duration_scale", scale);
    }
    ItemStack::from_nbt(&Compound::new().with("id", item).with("components", patch)).unwrap()
}

pub(in crate::game) fn launch(
    game: &mut Game,
    ty: &ProjectileType,
    position: [f64; 3],
    ammunition: ItemStack,
) -> Slot {
    let player = &game.players[0];
    game.launch_projectile(
        ty,
        Shot {
            owner: (player.entity_id, player.uuid.as_u128()),
            position,
            direction: [1.0, 0.0, 0.0],
            inherited: [0.0; 3],
            speed: 1.0,
            spread: 0.0,
            base_damage: 2.0,
            critical: false,
            pickup: Pickup::Allowed,
            ammunition,
            weapon: ItemStack::EMPTY,
        },
    );
    game.entities.at(game.entities.len() - 1)
}

fn lingering(game: &mut Game) -> Slot {
    let bottle = launch(
        game,
        &projectile::LINGERING,
        CENTRE,
        custom("minecraft:lingering_potion", None),
    );
    game.shatter_potion(bottle, Thrown::Lingering, Impact::Air);
    game.entities.at(game.entities.len() - 1)
}

fn describe<'a>(effects: impl Iterator<Item = &'a Effect>) -> String {
    let mut rows = effects
        .map(|effect| {
            format!(
                "{}:{}:{}",
                effect.id.name().strip_prefix("minecraft:").unwrap(),
                effect.duration,
                effect.amplifier
            )
        })
        .collect::<Vec<_>>();
    rows.sort();
    rows.join(",")
}

fn pig(game: &mut Game, distance: f64) -> Slot {
    game.summon(
        "minecraft:pig",
        [8.0 + distance, 80.0, 8.0],
        Compound::new().with("NoAI", true),
    )
    .unwrap()
}

#[test]
fn reloaded_cloud_keeps_its_owner_age_radius_and_custom_dose() {
    let (_dir, mut game) = fixture();
    let slot = lingering(&mut game);
    for _ in 0..14 {
        game.tick_cloud(slot);
    }
    let nbt = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
    game.entities.remove_where(|_, _| true);
    let slot = game.summon(cloud::NAME, CENTRE, nbt).unwrap();
    let cloud = game.entities.cloud(slot);
    assert_eq!(cloud.owner, game.players[0].uuid.as_u128());
    assert_eq!(cloud.age, 14);
    assert!((cloud.radius - 2.975).abs() < 1e-6);
    let target = pig(&mut game, 0.0);
    game.tick_cloud(slot);
    assert_eq!(
        describe(game.entities.mob(target).effects.iter()),
        "poison:83:1,speed:900:0"
    );
}

fn water_impact(game: &mut Game, line: &str) {
    let mut row = line.split_whitespace().skip(1);
    let custom = row.next().unwrap() == "true";
    let kind = row.next().unwrap();
    let dx = row.next().unwrap().parse::<f64>().unwrap();
    let dz = row.next().unwrap().parse::<f64>().unwrap();
    let target = game
        .summon(
            &format!("minecraft:{kind}"),
            [8.0 + dx, 80.0, 8.0 + dz],
            Compound::new(),
        )
        .unwrap();
    if kind == "pig" {
        game.entities.mob_mut(target).fire = 200;
    }
    let mut contents = Compound::new().with("potion", "minecraft:water");
    if custom {
        contents.insert(
            "custom_effects",
            vec![Tag::compound(
                Compound::new()
                    .with("id", "minecraft:speed")
                    .with("duration", 2000),
            )],
        );
    }
    let stack = ItemStack::from_nbt(&Compound::new().with("id", "minecraft:splash_potion").with(
        "components",
        Compound::new().with("minecraft:potion_contents", contents),
    ))
    .unwrap();
    let bottle = launch(game, &projectile::SPLASH, CENTRE, stack);
    game.shatter_potion(
        bottle,
        Thrown::Splash,
        Impact::Block(BlockPos::new(8, 79, 8), Direction::Up),
    );
    let mob = game.entities.mob(target);
    assert_eq!(mob.fire > 0, row.next().unwrap() == "true", "{line}");
    assert_eq!(
        mob.health,
        row.next().unwrap().parse::<f32>().unwrap(),
        "{line}"
    );
    assert_eq!(
        describe(mob.effects.iter()),
        row.next().unwrap_or_default(),
        "{line}"
    );
    game.entities.remove_where(|_, _| true);
}

#[test]
fn potions_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_POTION_TRACE") else {
        return;
    };
    let path = std::path::Path::new(&path);
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = fixture();
    let registry = StaticRegistry::get("minecraft:potion").unwrap();
    // Stand moves and pack recipes run through the menu and pack tests.
    let mut rows = trace
        .lines()
        .filter(|row| !row.starts_with("shift ") && !row.starts_with("pack "))
        .peekable();
    let item = |id: &str| ItemId::from_name(id).unwrap();
    let potion = |id: &str| registry.id_of(id).unwrap() as u16;
    let mut recipes = 0;
    while let Some(line) = rows.next_if(|line| line.starts_with("brew ")) {
        let fields: Vec<_> = line.split_whitespace().collect();
        let [_, reagent, bottle, input, output, result] = fields[..] else {
            panic!("{line}")
        };
        assert_eq!(
            glowberry_data::brewing::brew(item(reagent), item(bottle), Some(potion(input))),
            Some(glowberry_data::brewing::Product::Bottle(
                item(output),
                potion(result)
            )),
            "{line}"
        );
        recipes += 1;
    }
    assert_eq!(recipes, 292);
    while let Some(line) = rows.next_if(|line| line.starts_with("water ")) {
        water_impact(&mut game, line);
    }

    let fixtures = glowberry_nbt::read_disk_compound(
        std::fs::File::open(path.with_file_name("clouds.nbt")).unwrap(),
        glowberry_nbt::Limits::unlimited(),
    )
    .unwrap();
    for kind in ["empty", "timer"] {
        let mut row = rows.next().unwrap().split_whitespace();
        assert_eq!(row.next(), Some("expiry"));
        assert_eq!(row.next(), Some(kind));
        let ticks = row.next().unwrap().parse::<i32>().unwrap();
        let expires = row.next().unwrap() == "true";
        let nbt = fixtures.compound(kind).unwrap();
        let slot = game.summon(cloud::NAME, CENTRE, nbt.clone()).unwrap();
        let saved = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
        assert!(!saved.contains("potion_contents"));
        assert_eq!(
            saved.get("potion_duration_scale"),
            nbt.get("potion_duration_scale")
        );
        for tick in 1..=ticks {
            game.tick_cloud(slot);
            assert_eq!(
                game.entities.cloud(slot).removed,
                expires && tick == ticks,
                "{kind} tick {tick}"
            );
        }
        game.entities.remove_where(|_, _| true);
    }
    assert!(
        game.summon(
            cloud::NAME,
            CENTRE,
            fixtures.compound("particle").unwrap().clone()
        )
        .is_err()
    );

    let mut revert = rows.next().unwrap().split_whitespace();
    assert_eq!(revert.next(), Some("revert"));
    let ticks = revert.next().unwrap().parse::<i32>().unwrap();
    let tipped = potion::bottle(
        item("minecraft:tipped_arrow"),
        potion("minecraft:swiftness"),
    );
    let arrow = launch(&mut game, &projectile::ARROW, [8.5, 79.5, 8.5], tipped);
    for _ in 0..ticks {
        assert_ne!(game.entities.arrow(arrow).colour, -1);
        game.tick_arrow(arrow);
    }
    assert_eq!(
        game.entities.arrow(arrow).colour,
        revert.next().unwrap().parse::<i32>().unwrap()
    );
    assert_eq!(
        game.entities.arrow(arrow).stack.item(),
        item("minecraft:arrow")
    );
    game.entities.remove_where(|_, _| true);

    for _ in registry.entries {
        let mut base = rows.next().unwrap().split_whitespace();
        assert_eq!(base.next(), Some("base"));
        let name = base.next().unwrap();
        let stack = potion::bottle(item("minecraft:potion"), potion(name));
        let colour = potion::colour(&stack).unwrap();
        assert_eq!(
            colour,
            base.next().unwrap().parse::<i32>().unwrap(),
            "{name}"
        );
        let arrow = potion::bottle(item("minecraft:tipped_arrow"), potion(name));
        let slot = launch(&mut game, &projectile::ARROW, CENTRE, arrow.clone());
        assert_eq!(
            game.entities.arrow(slot).colour,
            base.next().unwrap().parse::<i32>().unwrap(),
            "{name}"
        );
        game.entities.remove_where(|_, _| true);
        assert_eq!(
            describe(potion::effects(&stack).iter()),
            base.next().unwrap_or_default(),
            "{name}"
        );
        let effects = describe(potion::scaled(&arrow).iter());
        assert_eq!(
            rows.next().unwrap().trim(),
            format!("scale {name} {effects}").trim()
        );
    }
    let mut rows = rows.map(str::split_whitespace).peekable();
    for mut row in rows.by_ref().take(3) {
        assert_eq!(row.next(), Some("arrow"));
        let scale = row.next().unwrap().parse().unwrap();
        let target = pig(&mut game, 0.0);
        let arrow = launch(
            &mut game,
            &projectile::ARROW,
            [7.0, 80.4, 8.0],
            custom("minecraft:tipped_arrow", Some(scale)),
        );
        game.tick_arrow(arrow);
        assert_eq!(
            describe(game.entities.mob(target).effects.iter()),
            row.next().unwrap(),
            "arrow {scale}"
        );
        game.entities.remove_where(|_, _| true);
    }
    while let Some(row) = rows.next_if(|row| row.clone().next() == Some("splash")) {
        let mut row = row.skip(1);
        let distance = row.next().unwrap().parse().unwrap();
        let target = pig(&mut game, distance);
        let bottle = launch(
            &mut game,
            &projectile::SPLASH,
            CENTRE,
            custom("minecraft:splash_potion", Some(0.75)),
        );
        game.shatter_potion(bottle, Thrown::Splash, Impact::Air);
        let mob = game.entities.mob(target);
        assert_eq!(
            mob.health,
            row.next().unwrap().parse::<f32>().unwrap(),
            "health at {distance}"
        );
        assert_eq!(
            mob.player_damage_ticks > 0,
            row.next().unwrap() == "true",
            "owner at {distance}"
        );
        assert_eq!(
            describe(mob.effects.iter()),
            row.next().unwrap_or_default(),
            "splash at {distance}"
        );
        game.entities.remove_where(|_, _| true);
    }
    let target = pig(&mut game, 0.0);
    let slot = lingering(&mut game);
    while let Some(row) = rows.next_if(|row| row.clone().next() == Some("cloud")) {
        let mut row = row.skip(1);
        let tick = row.next().unwrap().parse::<i32>().unwrap();
        if tick > 0 {
            game.tick_cloud(slot);
        }
        let cloud = game.entities.cloud(slot);
        assert_eq!(cloud.age, tick);
        assert_eq!(
            cloud.radius,
            row.next().unwrap().parse::<f32>().unwrap(),
            "tick {tick}"
        );
        assert_eq!(
            cloud.waiting(),
            row.next().unwrap() == "true",
            "tick {tick}"
        );
        assert_eq!(cloud.removed, row.next().unwrap() == "true", "tick {tick}");
        assert_eq!(
            cloud.owner == game.players[0].uuid.as_u128(),
            row.next().unwrap() == "true"
        );
        assert_eq!(
            describe(game.entities.mob(target).effects.iter()),
            row.next().unwrap_or_default(),
            "cloud tick {tick}"
        );
        game.clear_effects(Living::Mob(target), None);
    }
    assert!(game.entities.cloud(slot).removed);
    game.entities.remove_where(|_, _| true);
    let creeper = game
        .summon(
            "minecraft:creeper",
            CENTRE,
            Compound::new().with("ignited", true),
        )
        .unwrap();
    let uuid = game.entities.mob(creeper).uuid.as_u128();
    game.add_effect(
        Living::Mob(creeper),
        Effect::new(
            crate::effects::EffectId::named("minecraft:poison").unwrap(),
            600,
            1,
            true,
        ),
    );
    for _ in 0..40 {
        game.tick_entities();
        if game.entities.all_slots().any(|s| s.pool() == CLOUDS) {
            break;
        }
    }
    let slot = game
        .entities
        .all_slots()
        .find(|s| s.pool() == CLOUDS)
        .unwrap();
    let smoke = game.entities.cloud(slot);
    let mut row = rows.next().unwrap();
    assert_eq!(row.next(), Some("creeper"));
    assert_eq!(smoke.radius, row.next().unwrap().parse::<f32>().unwrap());
    assert_eq!(smoke.wait, row.next().unwrap().parse::<i32>().unwrap());
    assert_eq!(smoke.duration, row.next().unwrap().parse::<i32>().unwrap());
    assert_eq!(
        smoke.radius_on_use,
        row.next().unwrap().parse::<f32>().unwrap()
    );
    assert_eq!(smoke.shrink, row.next().unwrap().parse::<f32>().unwrap());
    assert_eq!(smoke.owner == uuid, row.next().unwrap() == "true");
    let target = pig(&mut game, 0.0);
    for _ in 0..11 {
        game.tick_cloud(slot);
    }
    assert_eq!(
        describe(game.entities.mob(target).effects.iter()),
        rows.next().unwrap().nth(1).unwrap()
    );
    assert!(rows.next().is_none());
}
