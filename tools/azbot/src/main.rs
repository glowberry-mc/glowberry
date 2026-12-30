//! Joins a server, chats, walks forward for a few seconds and reports.
//!
//! Usage: `cargo run --release -- <name> [address]`. Exits 0 once done, 1 if
//! the server disconnects it. Azalea logs any packet it fails to parse.
//!
//! With `--survival` it digs the block under its feet by hand instead, then
//! checks the drop landed in its inventory.
//!
//! With `--craft` it runs `/give @s oak_log 1`, crafts oak planks and then a
//! crafting table in the 2x2 player grid, and verifies `crafting_table x1`
//! landed in its inventory.
//! With `--smelt` it places and fuels a furnace, then collects an ingot and XP.
//! With `--storage` it checks shulker drops and the same ender inventory in two dimensions.
//! With `--hopper` it checks furnace automation, dropped items and redstone locking.
//! With `--bees` it checks pollination, hive comparators, smoke and harvesting.
//! With `--farm-animals` it checks milk, stew, dyeing, shearing and grazing.
//! With `--allay-sniffer` an allay runs errands, dances and is copied.
//! With `--goat-fox` a goat rams it, a fox carries off an emerald, an armadillo
//! gives up a scute and a panda sits down to eat.
//! With `--happy-ghast` it raises a ghastling from a dried ghast and rides it.
//! With `--farm` it tills and waters a plot, grows wheat and composts seeds.
//! With `--transform` it checks tool transformations, honeycomb and wear.
//! With `--trees` it grows an oak, a 2x2 spruce and a huge crimson fungus.
//! With `--spread` it grows grass and falls through a tilting dripleaf.
//! With `--storm` it checks lightning, snow, ice and dimension weather.
//! With `--fire` it checks spreading fire, rain, eternal fire and lava ignition.
//! With `--natural` it checks seagrass, dry coral, budding amethyst and dripstone.
//! With `--growth` it grows a pumpkin and picks sweet and glow berries.
//! With `--gravity` it checks falling sand, torch drops and leaf decay.
//! With `--suffocate` it checks in-wall damage inside stone and safety inside glass.
//! With `--bucket` it places and collects water, then makes obsidian with lava.
//! With `--copper` it waxes copper and follows a sorter from pumpkin to statue.
//! With `--cauldron` it fills and drains cauldrons, uses bottles and washes dye.
//! With `--mob` it kills a pig with a sword, collects its drops and kills another with `/kill`.
//! With `--breed` it breeds two cows and checks the calf and experience.
//! With `--path` it leads a cow around a wall with wheat.
//! With `--zombie` it checks pursuit, melee, experience and daylight burning.
//! With `--fish` it hooks a pig, swaps off the rod and reels in a catch.
//! With `--projectiles` it checks crossbows, spectral arrows, Loyalty and fireworks.
//! With `--throw` it checks snowballs, eggs, experience bottles, pearls and wind charges.
//! With `--creeper` it checks swelling, blast damage, the crater and defusing.
//! With `--hostiles` it watches a skeleton freeze and become a stray.
//! With `--skeleton` it takes an arrow hit and kills a skeleton with a bow.
//! With `--signs` it writes both sides of a sign and reads a signed book on a lectern.
//! With `--workstations` it cuts stone, upgrades a sword, trims armour and patterns a banner.
//! With `--enchant` it checks enchanting, anvil repair, effects and mining speed.
//! With `--redstone` it checks a lever circuit, a repeater clock, a sticky
//! piston and TNT set off by a button.
//! With `--sleep` it skips the night and respawns beside a bed and a Nether anchor.
//! With `--nether` it lights a portal, goes to the Nether and comes back.
//! With `--end` it fills an End portal, travels and tests the credits and exit.
//! Use `run-end.sh` to start a local Glowberry server for either End check.
//! With `--piglin` it barters in the Nether, checks zombified piglin anger and hears their footsteps.
//! With `--structure-blocks` it saves a build, loads it turned and grows a
//! street from a jigsaw block. `--structure-blocks-restart` loads it again.
//! With `--world-edit` it fills, clones, repaints biomes and places a template.
//! With `--stay` it never leaves by itself, for measuring a server with a
//! player in place: `--cmd` can put it there first.
//! With `--recipe` it unlocks, places and crafts recipes from the recipe
//! book; `--recipe-dump <file> <recipe folder>` writes the whole book for
//! diffing.
//! With `--spawning` it checks natural zombies at night and their absence on peaceful.
//! With `--villager` it trades with a farmer and checks a baby villager refuses.
//! With `--village` and `--village-restart` it checks claims and a cartographer map.
//! With `--far-mobs` and `--far-mobs-restart` it looks for entities summoned far from any player after a kill.
//! With `--raid` and `--raid-restart` it calls a raid and wins it after a restart.
//! With `--villager-breed` it feeds villagers and checks they need a bed to breed.
//! With `--fortress` it fights a blaze, a wither skeleton and a magma cube, and
//! checks a monster spawner.
//! With `--slime` it checks hopping, bites, splitting and slimeball drops.
//! With `--spider` it checks a spider's calm in daylight, its climb into a pen
//! at night, its bite and drops, and a cave spider's poison.
//! With `--trials` it fights a trial for its key, opens a vault once and takes
//! a hit from a breeze.
//! With `--data` it edits a pig, an open chest and a storage, sets slots and
//! clears them.
//! With `--mannequin` it poses, finds and hits a mannequin, and
//! `--mannequin-restart` checks it afterwards.
//! With `--displays` it edits, moves, mounts and clicks displays and
//! interactions and finds them again after a restart.
//! With `--enderman` it angers an enderman with a stare, waits for one to set
//! down the sand it was summoned with, and drives one out of water.
use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

use azalea::{ClientInformation, WalkDirection, core::position::ChunkPos, prelude::*};

mod admin;
mod advancements;
mod allay_sniffer;
mod aquatic;
mod armour_stands;
mod beacon;
mod boat;
mod border;
mod brew;
mod brush;
mod buckets;
mod bundles;
mod cauldrons;
mod chat;
mod client_config;
mod combat;
mod command_blocks;
mod companions;
mod consume;
mod copper;
mod crafter;
mod creeper;
mod cushions;
mod damage;
mod data;
mod datapacks;
mod decor;
mod displays;
mod dragon;
mod effects;
mod enchant;
mod enchant_effects;
mod end;
mod enderman;
mod execute;
mod explore;
mod far_mobs;
mod farm;
mod farm_animals;
mod fish;
mod fortress;
mod functions;
mod ghast;
mod glide;
mod goat_fox;
mod gravity;
mod guardian;
mod happy_ghast;
mod hopper;
mod illagers;
mod locations;
mod loot;
mod mannequins;
mod maps;
mod minecart;
mod mounts;
mod nether;
mod piglin;
mod piston_entities;
mod plants;
mod projectiles;
mod raid;
mod recipe;
mod redstone;
mod ride;
mod scoreboard;
mod sculk;
mod sea_life;
mod settings;
mod shelves;
mod shulkers;
mod signs;
mod skeleton;
mod sleep;
mod slime;
mod spawning;
mod special_crafting;
mod special_mobs;
mod spider;
mod startup;
mod stats;
mod storage;
mod storm;
mod strider;
mod structure_blocks;
mod suffocate;
mod sulphur_cube;
mod sulphur_spring;
mod throw;
mod tick;
mod timber;
mod trials;
mod utility;
mod villager;
mod villager_breed;
mod warden;
mod wildlife;
mod wither;
mod workstations;
mod world_edit;
mod zombie;
mod zombie_variants;

static TICKS: AtomicU32 = AtomicU32::new(0);
static RAM_READY: AtomicBool = AtomicBool::new(false);

#[tokio::main]
async fn main() -> AppExit {
    let name = std::env::args().nth(1).unwrap_or("bot".into());
    let addr = std::env::args().nth(2).unwrap_or("127.0.0.1:25599".into());
    let mut args = std::env::args().skip(3).peekable();
    let mut state = State::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--ram" => {
                let coordinates = args.next().and_then(|x| {
                    let z = args.next()?;
                    Some((x.parse().ok()?, z.parse().ok()?))
                });
                let Some((x, z)) = coordinates else {
                    eprintln!("usage: azbot <name> <address> --ram <x> <z> [y]");
                    std::process::exit(2);
                };
                // The benchmark supplies a height above the terrain. Without
                // one, a manual run starts on a flat world's surface.
                let y = args.peek().and_then(|y| y.parse::<f64>().ok());
                if y.is_some() {
                    args.next();
                }
                state.ram_position = Some((x, y.unwrap_or(-60.0), z));
            }
            "--survival" => state.survival = true,
            "--craft" => state.craft = true,
            "--special-crafting" => state.special_crafting = true,
            "--structure-blocks" => state.structure_blocks = Some(false),
            "--structure-blocks-restart" => state.structure_blocks = Some(true),
            "--far-mobs" => state.far_mobs = Some(false),
            "--far-mobs-restart" => state.far_mobs = Some(true),
            "--data" => state.data = Some(false),
            "--data-restart" => state.data = Some(true),
            "--displays" => state.displays = Some(false),
            "--displays-restart" => state.displays = Some(true),
            "--mannequin" => state.mannequin = Some(false),
            "--mannequin-restart" => state.mannequin = Some(true),
            "--cushions" => state.cushions = Some(false),
            "--cushions-restart" => state.cushions = Some(true),
            "--armour-stands" => state.armour_stands = Some(false),
            "--armour-stands-restart" => state.armour_stands = Some(true),
            "--decor" => state.decor = Some(false),
            "--decor-restart" => state.decor = Some(true),
            "--maps" => state.maps = true,
            "--beacon" => state.beacon = true,
            "--brew" => state.brew = true,
            "--effects" => state.effects = true,
            "--smelt" => state.smelt = true,
            "--advancements" => state.advancements = Some(false),
            "--advancements-restart" => state.advancements = Some(true),
            "--command-blocks" => state.command_blocks = true,
            "--datapacks" | "--datapacks-restart" => {
                state.datapacks = Some(arg.ends_with("restart"))
            }
            "--functions" => state.functions = Some(false),
            "--functions-restart" => state.functions = Some(true),
            "--tick" => state.tick = true,
            "--bundles" => state.bundles = Some(false),
            "--bundles-restart" => state.bundles = Some(true),
            "--loot" => state.loot = Some(false),
            "--loot-restart" => state.loot = Some(true),
            "--storage" => state.storage = Some(storage::Visit::Store),
            "--storage-restart" => state.storage = Some(storage::Visit::Restart),
            "--hopper" => state.hopper = true,
            "--crafter" => state.crafter = true,
            "--shelves" => state.shelves = true,
            "--aquatic" => state.aquatic = true,
            "--sulphur-cube" => state.sulphur_cube = true,
            "--shulkers" => state.shulkers = true,
            "--dragon" => state.dragon = Some(false),
            "--dragon-restart" => state.dragon = Some(true),
            "--sulphur-spring" => state.sulphur_spring = true,
            "--guardian" => state.guardian = true,
            "--sea-life" => state.sea_life = true,
            "--bucket" => state.bucket = true,
            "--copper" => state.copper = true,
            "--trials" => state.trials = true,
            "--wither" => state.wither = Some(false),
            "--wither-restart" => state.wither = Some(true),
            "--cauldron" => state.cauldron = true,
            "--plants" => state.plants = true,
            "--bees" => state.farm = Some(farm::Mode::Bees),
            "--farm" => state.farm = Some(farm::Mode::Farm),
            "--adventure" => state.farm = Some(farm::Mode::Adventure),
            "--transform" => state.farm = Some(farm::Mode::Transform),
            "--interact" => state.farm = Some(farm::Mode::Interact),
            "--startup" => return startup::run(&name, &addr).await,
            "--explore" => return explore::run(&name, &addr, false).await,
            "--explore-stress" => return explore::run(&name, &addr, true).await,
            "--client-config" => return client_config::run(&name, &addr).await,
            "--settings" => return settings::run(&name, &addr).await,
            "--consume" => state.consume = true,
            "--growth" => state.farm = Some(farm::Mode::Growth),
            "--trees" => state.farm = Some(farm::Mode::Trees),
            "--spread" => state.farm = Some(farm::Mode::Spread),
            "--fire" => state.farm = Some(farm::Mode::Fire),
            "--natural" => state.farm = Some(farm::Mode::Natural),
            "--gravity" => state.gravity = true,
            "--brush" => state.brush = true,
            "--stats" => state.stats = true,
            "--scoreboard" => state.scoreboard = Some(scoreboard::Role::Player),
            "--scoreboard-watch" => state.scoreboard = Some(scoreboard::Role::Observer),
            "--scoreboard-restart" => state.scoreboard = Some(scoreboard::Role::Restart),
            "--suffocate" => state.suffocate = true,
            "--damage" => state.damage = true,
            "--signs" => state.signs = Some(Default::default()),
            "--piston-entities" => state.piston_entities = true,
            "--redstone" => state.redstone = true,
            "--sculk" => state.sculk = true,
            "--allay-sniffer" => state.allay_sniffer = true,
            "--warden" | "--warden-restart" => state.warden = Some(arg.ends_with("restart")),
            "--glide" => state.glide = Some(glide::Role::Pilot),
            "--glide-watch" => state.glide = Some(glide::Role::Viewer),
            "--border" => state.border = Some(false),
            "--border-restart" => state.border = Some(true),
            "--locations" => state.locations = Some(false),
            "--locations-restart" => state.locations = Some(true),
            "--execute" => state.execute = true,
            "--world-edit" => state.world_edit = true,
            "--admin" => state.admin = Some(false),
            "--admin-watch" => state.admin = Some(true),
            "--chat" => state.chat = Some(false),
            "--chat-watch" => state.chat = Some(true),
            "--combat" => state.combat = Some(combat::Role::Attacker),
            "--combat-watch" => state.combat = Some(combat::Role::Defender),
            "--mob" => state.mob = true,
            "--breed" => state.breed = true,
            "--farm-animals" => state.farm_animals = true,
            "--path" => state.path = true,
            "--zombie" => state.zombie = true,
            "--zombie-variants" => state.zombie_variants = true,
            "--illagers" => state.illagers = true,
            "--raid" => state.raid = Some(raid::Visit::Start),
            "--raid-restart" => state.raid = Some(raid::Visit::Return),
            "--storm" => state.storm = true,
            "--creeper" => state.creeper = true,
            "--hostiles" => state.hostiles = true,
            "--skeleton" => state.skeleton = true,
            "--workstations" => state.workstations = Some(Default::default()),
            "--enchant" => state.enchant = true,
            "--enchant-effects" => state.enchant_effects = true,
            "--sleep" => state.sleep = true,
            "--fish" => state.fish = Some(fish::Role::Angler),
            "--fish-watch" => state.fish = Some(fish::Role::Observer),
            "--projectiles" => state.projectiles = true,
            "--throw" => state.throw = true,
            "--portal-entities" => state.portal_entities = true,
            "--nether" => state.nether = true,
            "--end" => state.end = true,
            "--end-eye" => {
                state.end = true;
                state.end_eye = true;
            }
            "--piglin" => state.piglin = true,
            "--fortress" => state.fortress = true,
            "--ghast" => state.ghast = true,
            "--boat" => state.boat = Some(boat::Role::Driver),
            "--boat-watch" => state.boat = Some(boat::Role::Observer),
            "--boat-restart" => state.boat = Some(boat::Role::Restart),
            "--minecart" => state.minecart = true,
            "--ride" => state.ride = true,
            "--goat-fox" | "--goat-fox-restart" => {
                state.goat_fox = Some(arg.ends_with("restart"));
            }
            "--happy-ghast" | "--happy-ghast-restart" => {
                state.happy_ghast = Some(arg.ends_with("restart"));
            }
            "--mounts" | "--mounts-restart" => state.mounts = Some(arg.ends_with("restart")),
            "--companions" => state.companions = true,
            "--strider" => state.strider = true,
            "--recipe" => state.recipe = true,
            "--timber" => state.timber = true,
            "--recipe-dump" => {
                state.recipe = true;
                // The output file, then the recipe folder to give from.
                state.recipe_dump = args
                    .next()
                    .zip(args.next())
                    .map(|(file, folder)| format!("{file}\n{folder}"));
            }
            "--spawning" => state.spawning = true,
            "--special-mobs" => state.special_mobs = true,
            "--utility" => state.utility = true,
            "--wildlife" => state.wildlife = true,
            "--slime" => state.slime = true,
            "--spider" => state.spider = true,
            "--enderman" => state.enderman = true,
            "--villager" => state.villager = Some(villager::Visit::Trade),
            "--village-mobs" => state.villager = Some(villager::Visit::Mobs),
            "--village" => state.villager = Some(villager::Visit::Claim),
            "--village-restart" => state.villager = Some(villager::Visit::Return),
            "--villager-breed" => state.villager_breed = true,
            "--stay" => state.stay = true,
            "--cmd" => {
                let Some(cmd) = args.next() else {
                    eprintln!("usage: azbot <name> <address> --cmd <command>");
                    std::process::exit(2);
                };
                state.commands.push(cmd);
            }
            _ => {}
        }
    }
    ClientBuilder::new()
        .set_handler(handle)
        .set_state(state)
        .start(Account::offline(&name), addr.as_str())
        .await
}

#[derive(Clone, Component, Default)]
pub struct State {
    survival: bool,
    craft: bool,
    special_crafting: bool,
    far_mobs: Option<bool>,
    structure_blocks: Option<bool>,
    armour_stands: Option<bool>,
    cushions: Option<bool>,
    data: Option<bool>,
    displays: Option<bool>,
    mannequin: Option<bool>,
    decor: Option<bool>,
    decor_wire: decor::Wire,
    maps: bool,
    map_wire: maps::Wire,
    beacon: bool,
    powers: Arc<AtomicU32>,
    brew: bool,
    effects: bool,
    drank: Arc<AtomicBool>,
    smelt: bool,
    hopper: bool,
    crafter: bool,
    shelves: bool,
    storage: Option<storage::Visit>,
    bundles: Option<bool>,
    command_blocks: bool,
    datapacks: Option<bool>,
    functions: Option<bool>,
    tick: bool,
    loot: Option<bool>,
    advancements: Option<bool>,
    aquatic: bool,
    sulphur_cube: bool,
    /// Whether the server has restarted since the fight.
    dragon: Option<bool>,
    shulkers: bool,
    sulphur_spring: bool,
    guardian: bool,
    sea_life: bool,
    bucket: bool,
    copper: bool,
    trials: bool,
    wither: Option<bool>,
    cauldron: bool,
    plants: bool,
    farm: Option<farm::Mode>,
    consume: bool,
    gravity: bool,
    brush: bool,
    stats: bool,
    scoreboard: Option<scoreboard::Role>,
    suffocate: bool,
    damage: bool,
    suffocate_hits: suffocate::Hits,
    piston_entities: bool,
    redstone: bool,
    sculk: bool,
    allay_sniffer: bool,
    warden: Option<bool>,
    signs: Option<signs::Wire>,
    mob: bool,
    glide: Option<glide::Role>,
    border: Option<bool>,
    locations: Option<bool>,
    execute: bool,
    world_edit: bool,
    admin: Option<bool>,
    chat: Option<bool>,
    combat: Option<combat::Role>,
    breed: bool,
    farm_animals: bool,
    path: bool,
    zombie: bool,
    zombie_variants: bool,
    illagers: bool,
    raid: Option<raid::Visit>,
    storm: bool,
    creeper: bool,
    hostiles: bool,
    skeleton: bool,
    workstations: Option<workstations::Stairs>,
    enchant: bool,
    enchant_effects: bool,
    enchant_wire: enchant::Wire,
    sleep: bool,
    fish: Option<fish::Role>,
    projectiles: bool,
    throw: bool,
    nether: bool,
    portal_entities: bool,
    end: bool,
    end_eye: bool,
    piglin: bool,
    fortress: bool,
    fortress_hits: fortress::Hits,
    ghast: bool,
    boat: Option<boat::Role>,
    minecart: bool,
    ride: bool,
    mounts: Option<bool>,
    goat_fox: Option<bool>,
    happy_ghast: Option<bool>,
    companions: bool,
    strider: bool,
    recipe: bool,
    timber: bool,
    recipe_dump: Option<String>,
    book: recipe::Book,
    spawning: bool,
    special_mobs: bool,
    utility: bool,
    wildlife: bool,
    slime: bool,
    spider: bool,
    enderman: bool,
    villager: Option<villager::Visit>,
    villager_wire: villager::Wire,
    villager_breed: bool,
    villager_breed_wire: villager_breed::Wire,
    ram_position: Option<(f64, f64, f64)>,
    ram_chunks: Arc<Mutex<HashSet<ChunkPos>>>,
    commands: Vec<String>,
    stay: bool,
}

// One bot per process, with one outstanding request. Statistics are answered
// in the play input queue, whereas a command can overtake earlier clicks.
static INPUT_PROCESSED: tokio::sync::Notify = tokio::sync::Notify::const_new();

async fn input_barrier(bot: &Client) -> eyre::Result<()> {
    use azalea::protocol::packets::game::s_client_command::{Action, ServerboundClientCommand};
    bot.write_packet(ServerboundClientCommand {
        action: Action::RequestStats,
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        INPUT_PROCESSED.notified(),
    )
    .await
    .map_err(|_| eyre::eyre!("no statistics reply after play input"))
}

async fn handle(bot: Client, event: Event, state: State) -> eyre::Result<()> {
    if let Event::Packet(packet) = &event
        && matches!(
            &**packet,
            azalea::protocol::packets::game::ClientboundGamePacket::AwardStats(_)
        )
    {
        INPUT_PROCESSED.notify_one();
    }

    // Azalea only emits Spawn when InLoadedChunk is added. If the chunk
    // loaded before the event sender was attached, Init is all we get.
    // Run each scenario once, even if a later respawn emits Spawn.
    match event {
        Event::Spawn => Ok(()),
        Event::Init => {
            dispatch(bot.clone(), Event::Init, state.clone()).await?;
            if state.ram_position.is_some() {
                // The benchmark sets its own limit. A slow start isn't a failed trial.
                while bot.component::<azalea::entity::InLoadedChunk>().is_err() {
                    bot.wait_ticks(2).await;
                }
            } else if let Err(error) = buckets::wait_for_spawn(&bot).await {
                eprintln!("[{}] {error}", bot.username());
                std::process::exit(1);
            }
            dispatch(bot, Event::Spawn, state).await
        }
        _ => dispatch(bot, event, state).await,
    }
}

async fn dispatch(bot: Client, event: Event, state: State) -> eyre::Result<()> {
    if let Some((x, y, z)) = state.ram_position {
        match event {
            Event::Init | Event::Spawn => {
                // The configuration packet can go out before the Init handler.
                // Repeat in play so both servers use the same requested distance.
                bot.set_client_information(ClientInformation {
                    view_distance: 10,
                    ..Default::default()
                })?;
                if matches!(event, Event::Spawn) {
                    bot.write_command_packet(&format!("tp {x} {y} {z}"));
                }
            }
            Event::Tick => {
                if let Ok(position) = bot.position()
                    && (position.x - x).abs() < 0.1
                    && (position.z - z).abs() < 0.1
                    && !RAM_READY.swap(true, Ordering::Relaxed)
                {
                    println!("ram ready");
                }
            }
            Event::ReceiveChunk(chunk) => {
                let mut received = state.ram_chunks.lock().expect("chunk log");
                let centre_x = (x.floor() as i32).div_euclid(16);
                let centre_z = (z.floor() as i32).div_euclid(16);
                let dx = chunk.x.abs_diff(centre_x);
                let dz = chunk.z.abs_diff(centre_z);
                // Require the inner square for progress and the four edges to
                // catch a client that fell back to its default distance of eight.
                let required = (dx <= 6 && dz <= 6) || matches!((dx, dz), (10, 0) | (0, 10));
                if required && received.insert(chunk) && received.len() == 13 * 13 + 4 {
                    println!("ram view ready");
                }
                println!("ram chunk");
            }
            Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
                eprintln!("benchmark bot failed: {event:?}");
                std::process::exit(1);
            }
            _ => {}
        }
        return Ok(());
    }
    if state.survival {
        return survival(bot, event).await;
    }
    if state.farm_animals {
        return farm_animals::handle(bot, event).await;
    }
    if state.breed {
        return breed(bot, event).await;
    }
    if state.path {
        return path(bot, event).await;
    }
    if state.storm {
        return storm::handle(bot, event).await;
    }
    if state.creeper {
        return creeper::handle(bot, event).await;
    }
    if state.skeleton || state.hostiles {
        return skeleton::handle(bot, event, state.hostiles).await;
    }
    if state.utility {
        return utility::handle(bot, event).await;
    }
    if state.wildlife {
        return wildlife::handle(bot, event).await;
    }
    if state.special_mobs {
        return special_mobs::handle(bot, event).await;
    }
    if state.spawning {
        return spawning::handle(bot, event).await;
    }
    if state.slime {
        return slime::handle(bot, event).await;
    }
    if state.spider {
        return spider::handle(bot, event).await;
    }
    if state.enderman {
        return enderman::handle(bot, event).await;
    }
    if let Some(role) = state.glide {
        return glide::handle(bot, event, role).await;
    }
    if let Some(restart) = state.border {
        return border::handle(bot, event, restart).await;
    }
    if let Some(restart) = state.locations {
        return locations::handle(bot, event, restart).await;
    }
    if state.world_edit {
        return world_edit::handle(bot, event).await;
    }
    if state.execute {
        return execute::handle(bot, event).await;
    }
    if let Some(observer) = state.admin {
        return admin::handle(bot, event, observer).await;
    }
    if let Some(observer) = state.chat {
        return chat::handle(bot, event, observer).await;
    }
    if let Some(role) = state.combat {
        return combat::handle(bot, event, role).await;
    }
    if let Some(role) = state.fish {
        return fish::handle(bot, event, role).await;
    }
    if state.effects {
        return effects::handle(bot, event).await;
    }
    if state.beacon {
        return beacon::handle(bot, event, state.powers).await;
    }
    if state.brew {
        return brew::handle(bot, event, state.drank).await;
    }
    if state.projectiles {
        return projectiles::handle(bot, event).await;
    }
    if state.throw {
        return throw::handle(bot, event).await;
    }
    if state.sleep {
        return sleep::handle(bot, event).await;
    }
    if let Some(visit) = state.villager {
        return villager::handle(bot, event, state.villager_wire, visit).await;
    }
    if state.villager_breed {
        return villager_breed::handle(bot, event, state.villager_breed_wire).await;
    }
    if state.illagers {
        return illagers::handle(bot, event).await;
    }
    if let Some(visit) = state.raid {
        return raid::handle(bot, event, visit).await;
    }
    if state.zombie_variants {
        return zombie_variants::handle(bot, event).await;
    }
    if state.zombie {
        return zombie::handle(bot, event).await;
    }
    if state.mob {
        return mob(bot, event).await;
    }
    if let Some(wire) = state.signs {
        return signs::handle(bot, event, wire).await;
    }
    if state.piston_entities {
        return piston_entities::handle(bot, event).await;
    }
    if state.sculk {
        return sculk::handle(bot, event).await;
    }
    if state.allay_sniffer {
        return allay_sniffer::handle(bot, event).await;
    }
    if let Some(restart) = state.warden {
        return warden::handle(bot, event, restart).await;
    }
    if state.redstone {
        return redstone::handle(bot, event).await;
    }
    if state.damage {
        return damage::handle(bot, event).await;
    }
    if let Some(role) = state.scoreboard {
        return scoreboard::handle(bot, event, role).await;
    }
    if state.stats {
        return stats::handle(bot, event).await;
    }
    if state.suffocate {
        return suffocate::handle(bot, event, state.suffocate_hits).await;
    }
    if state.brush {
        return brush::handle(bot, event).await;
    }
    if state.gravity {
        return gravity::handle(bot, event).await;
    }
    if state.piglin {
        return piglin::handle(bot, event).await;
    }
    if state.end {
        return end::handle(bot, event, state.end_eye).await;
    }
    if state.nether || state.portal_entities {
        return nether::handle(bot, event, state.portal_entities).await;
    }
    if let Some(role) = state.boat {
        return boat::handle(bot, event, role).await;
    }
    if state.minecart {
        return minecart::handle(bot, event).await;
    }
    if state.companions {
        return companions::handle(bot, event).await;
    }
    if let Some(restart) = state.goat_fox {
        return goat_fox::handle(bot, event, restart).await;
    }
    if let Some(restart) = state.happy_ghast {
        return happy_ghast::handle(bot, event, restart).await;
    }
    if let Some(restart) = state.mounts {
        return mounts::handle(bot, event, restart).await;
    }
    if state.ride {
        return ride::handle(bot, event).await;
    }
    if state.strider {
        return strider::handle(bot, event).await;
    }
    if state.ghast {
        return ghast::handle(bot, event).await;
    }
    if state.fortress {
        return fortress::handle(bot, event, state.fortress_hits).await;
    }
    if state.consume {
        return consume::handle(bot, event).await;
    }
    if let Some(mode) = state.farm {
        return farm::handle(bot, event, mode).await;
    }
    if state.plants {
        return plants::handle(bot, event).await;
    }
    if state.trials {
        return trials::handle(bot, event).await;
    }
    if let Some(restarted) = state.wither {
        return wither::handle(bot, event, restarted).await;
    }
    if state.copper {
        return copper::handle(bot, event).await;
    }
    if state.cauldron {
        return cauldrons::handle(bot, event).await;
    }
    if state.sea_life {
        return sea_life::handle(bot, event).await;
    }
    if state.guardian {
        return guardian::handle(bot, event).await;
    }
    if state.aquatic {
        return aquatic::handle(bot, event).await;
    }
    if state.sulphur_cube {
        return sulphur_cube::handle(bot, event).await;
    }
    if state.shulkers {
        return shulkers::handle(bot, event).await;
    }
    if let Some(restarted) = state.dragon {
        return dragon::handle(bot, event, restarted).await;
    }
    if state.sulphur_spring {
        return sulphur_spring::handle(bot, event).await;
    }
    if state.bucket {
        return buckets::handle(bot, event).await;
    }
    if let Some(restart) = state.advancements {
        return advancements::handle(bot, event, state.book, restart).await;
    }
    if state.command_blocks {
        return command_blocks::handle(bot, event).await;
    }
    if state.tick {
        return tick::handle(bot, event).await;
    }
    if let Some(restart) = state.datapacks {
        return datapacks::handle(bot, event, state.book, restart).await;
    }
    if let Some(restart) = state.functions {
        return functions::handle(bot, event, restart).await;
    }
    if let Some(restart) = state.bundles {
        return bundles::handle(bot, event, restart).await;
    }
    if let Some(restart) = state.loot {
        return loot::handle(bot, event, restart).await;
    }
    if let Some(visit) = state.storage {
        return storage::handle(bot, event, visit).await;
    }
    if state.shelves {
        return shelves::handle(bot, event).await;
    }
    if state.crafter {
        return crafter::handle(bot, event).await;
    }
    if state.hopper {
        return hopper::handle(bot, event).await;
    }
    if state.smelt {
        return smelt(bot, event).await;
    }
    if let Some(restart) = state.structure_blocks {
        return structure_blocks::handle(bot, event, restart).await;
    }
    if let Some(restart) = state.far_mobs {
        return far_mobs::handle(bot, event, restart).await;
    }
    if let Some(restart) = state.data {
        return data::handle(bot, event, restart).await;
    }
    if let Some(restart) = state.displays {
        return displays::handle(bot, event, restart).await;
    }
    if let Some(restart) = state.mannequin {
        return mannequins::handle(bot, event, restart).await;
    }
    if let Some(restart) = state.cushions {
        return cushions::handle(bot, event, restart).await;
    }
    if let Some(restart) = state.armour_stands {
        return armour_stands::handle(bot, event, restart).await;
    }
    if let Some(restart) = state.decor {
        return decor::handle(bot, event, restart, state.decor_wire).await;
    }
    if state.maps {
        return maps::handle(bot, event, state.map_wire).await;
    }
    if state.special_crafting {
        return special_crafting::handle(bot, event).await;
    }
    if state.craft {
        return craft(bot, event).await;
    }
    if let Some(stairs) = state.workstations {
        return workstations::handle(bot, event, stairs).await;
    }
    if state.enchant_effects {
        return enchant_effects::handle(bot, event).await;
    }
    if state.enchant {
        return enchant::handle(bot, event, state.enchant_wire).await;
    }
    if state.timber {
        return timber::handle(bot, event).await;
    }
    if state.recipe {
        return recipe::handle(bot, event, state.book, state.recipe_dump).await;
    }
    match event {
        Event::Login => println!("[{}] login", bot.username()),
        Event::Spawn => {
            println!("[{}] spawned at {:?}", bot.username(), bot.position());
            if state.commands.is_empty() {
                bot.chat(format!("hello from {}", bot.username()));
                bot.walk(WalkDirection::Forward);
            } else {
                for cmd in &state.commands {
                    bot.write_command_packet(cmd);
                }
            }
        }
        Event::Chat(m) => println!("[{}] chat: {}", bot.username(), m.message()),
        Event::Tick => {
            let t = TICKS.fetch_add(1, Ordering::Relaxed);
            if state.stay {
                return Ok(());
            }
            if !state.commands.is_empty() {
                if t == 60 {
                    println!("[{}] done", bot.username());
                    std::process::exit(0);
                }
                return Ok(());
            }
            if t == 100 {
                bot.walk(WalkDirection::None);
                println!("[{}] after walking: {:?}", bot.username(), bot.position());
            }
            if t == 200 {
                println!("[{}] done", bot.username());
                std::process::exit(0);
            }
        }
        Event::Disconnect(reason) => {
            println!("[{}] disconnected: {reason:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

/// Digs the block underfoot, waits for the drop to be picked up and reports
/// the inventory, health and food.
async fn survival(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            let feet = bot.position()?;
            let below = azalea::BlockPos::new(
                feet.x.floor() as i32,
                feet.y.floor() as i32 - 1,
                feet.z.floor() as i32,
            );
            println!(
                "[{}] spawned at {feet:?}, digging {below:?}",
                bot.username()
            );
            bot.look_at(below.center());
            // Mining aborts unless the bot already faces the block. Waiting
            // also lets the server's digging clock run: a late stop is timed
            // by the tick digging started, as in vanilla.
            bot.wait_ticks(40).await;
            let started = TICKS.load(Ordering::Relaxed);
            bot.mine(below).await;
            let took = TICKS.load(Ordering::Relaxed) - started;
            println!("[{}] dug in {took} ticks", bot.username());
        }
        Event::Tick => {
            let t = TICKS.fetch_add(1, Ordering::Relaxed);
            if t == 240 {
                let items: Vec<_> = bot
                    .menu()?
                    .slots()
                    .into_iter()
                    .filter(|stack| stack.is_present())
                    .map(|stack| format!("{} x{}", stack.kind(), stack.count()))
                    .collect();
                let hunger = bot.hunger()?;
                println!(
                    "[{}] inventory {items:?}, health {}, food {} saturation {}",
                    bot.username(),
                    bot.health()?,
                    hunger.food,
                    hunger.saturation
                );
                std::process::exit(if items.is_empty() { 1 } else { 0 });
            }
        }
        Event::Death(_) | Event::Disconnect(_) => {
            println!("[{}] failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

/// Gives itself an oak log via `/give`, crafts oak planks and then a crafting
/// table in the 2x2 inventory grid, and verifies `crafting_table x1` is in the
/// inventory.
async fn craft(bot: Client, event: Event) -> eyre::Result<()> {
    use azalea_inventory::operations::{ClickOperation, PickupClick, QuickMoveClick};

    match event {
        Event::Spawn => {
            println!("[{}] spawned, running /give @s oak_log 1", bot.username());
            bot.write_command_packet("give @s oak_log 1");
            bot.wait_ticks(15).await;

            // Player inventory (container 0): 0 = result, 1..5 = 2x2 grid, 36 = hotbar 0.
            let Some(menu) = bot.open_inventory()? else {
                eprintln!("[{}] failed to open inventory", bot.username());
                std::process::exit(1);
            };
            menu.click(ClickOperation::Pickup(PickupClick::Left { slot: Some(36) }));
            menu.click(ClickOperation::Pickup(PickupClick::Left { slot: Some(1) }));
            bot.wait_ticks(10).await;

            // Take 4 oak planks from result slot 0, then place one in each of slots 1..5.
            menu.click(ClickOperation::Pickup(PickupClick::Left { slot: Some(0) }));
            for slot in 1..=4 {
                menu.click(ClickOperation::Pickup(PickupClick::Right {
                    slot: Some(slot),
                }));
            }
            bot.wait_ticks(10).await;

            // Shift-click result slot 0 to move the crafting table into the inventory.
            menu.click(ClickOperation::QuickMove(QuickMoveClick::Left { slot: 0 }));
            bot.wait_ticks(10).await;
            drop(menu);
            bot.wait_ticks(10).await;

            let items: Vec<_> = bot
                .menu()?
                .slots()
                .into_iter()
                .filter(|stack| stack.is_present())
                .map(|stack| format!("{} x{}", stack.kind(), stack.count()))
                .collect();
            println!("[{}] craft inventory {items:?}", bot.username());
            let ok = items
                .iter()
                .any(|s| s.contains("crafting_table") && s.ends_with(" x1"));
            std::process::exit(if ok { 0 } else { 1 });
        }
        Event::Chat(m) => println!("[{}] chat: {}", bot.username(), m.message()),
        Event::Death(_) | Event::Disconnect(_) => {
            println!("[{}] failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn smelt(bot: Client, event: Event) -> eyre::Result<()> {
    use azalea::{
        BlockPos,
        core::direction::Direction,
        protocol::packets::game::{
            s_interact::InteractionHand,
            s_use_item_on::{BlockHit, ServerboundUseItemOn},
        },
    };
    use azalea_inventory::operations::{ClickOperation, PickupClick, QuickMoveClick};

    match event {
        Event::Spawn => {
            let result = async {
                let feet = bot.position()?;
                // West of spawn, so `--bucket` (east) can follow in the same world.
                let ground = BlockPos::new(
                    feet.x.floor() as i32 - 2,
                    feet.y.floor() as i32 - 1,
                    feet.z.floor() as i32,
                );
                let furnace = BlockPos::new(ground.x, ground.y + 1, ground.z);
                let initial_xp = bot.experience()?.total;
                for item in ["furnace", "raw_iron", "coal", "diamond_ore"] {
                    bot.write_command_packet(&format!("give @s {item} 1"));
                    bot.wait_ticks(5).await;
                }

                let slots = bot.menu()?.slots();
                let selected = (36..45)
                    .find(|&slot| slots[slot].kind().to_string() == "minecraft:furnace")
                    .ok_or_else(|| eyre::eyre!("give did not put the furnace in the hotbar"))?;
                bot.set_selected_hotbar_slot((selected - 36) as u8);
                bot.look_at(ground.center());
                bot.wait_ticks(5).await;
                let mut hit = ground.center();
                hit.y += 0.5;
                bot.write_packet(ServerboundUseItemOn {
                    hand: InteractionHand::MainHand,
                    block_hit: BlockHit {
                        block_pos: ground,
                        direction: Direction::Up,
                        location: hit,
                        inside: false,
                        world_border: false,
                    },
                    seq: 1,
                });
                bot.look_at(furnace.center());
                bot.wait_ticks(10).await;
                let menu = bot
                    .open_container_at(furnace)
                    .await?
                    .ok_or_else(|| eyre::eyre!("furnace menu did not open"))?;
                let pickup = |slot| ClickOperation::Pickup(PickupClick::Left { slot: Some(slot) });
                let insert = |target, item| -> eyre::Result<()> {
                    let slots = menu
                        .slots()
                        .ok_or_else(|| eyre::eyre!("furnace menu closed"))?;
                    let player_slot = (3..slots.len())
                        .find(|&slot| slots[slot].kind().to_string() == item)
                        .ok_or_else(|| eyre::eyre!("missing {item}"))?;
                    menu.click(pickup(u16::try_from(player_slot)?));
                    menu.click(pickup(target));
                    Ok(())
                };
                insert(1, "minecraft:coal")?;
                // Iron can round down to zero XP. Diamond ore is worth one point.
                for (input, output) in [
                    ("minecraft:raw_iron", "minecraft:iron_ingot"),
                    ("minecraft:diamond_ore", "minecraft:diamond"),
                ] {
                    insert(0, input)?;
                    let mut complete = false;
                    for _ in 0..60 {
                        bot.wait_ticks(5).await;
                        let slots = menu
                            .slots()
                            .ok_or_else(|| eyre::eyre!("furnace menu closed while cooking"))?;
                        if slots[2].kind().to_string() == output && slots[2].count() == 1 {
                            complete = true;
                            break;
                        }
                    }
                    eyre::ensure!(complete, "furnace did not produce {output}");
                    menu.click(ClickOperation::QuickMove(QuickMoveClick::Left { slot: 2 }));
                    buckets::wait_for(&bot, "smelted item did not reach the inventory", || {
                        let slots = menu
                            .slots()
                            .ok_or_else(|| eyre::eyre!("furnace menu closed"))?;
                        Ok(!slots[2].is_present()
                            && slots[3..].iter().any(|stack| {
                                stack.kind().to_string() == output && stack.count() == 1
                            }))
                    })
                    .await?;
                }
                drop(menu);
                buckets::wait_for(&bot, "no experience collected", || {
                    let xp = bot.experience()?;
                    Ok(xp.total > initial_xp && xp.progress > 0.0)
                })
                .await?;
                let items: Vec<_> = bot
                    .menu()?
                    .slots()
                    .into_iter()
                    .filter(|stack| stack.is_present())
                    .map(|stack| format!("{} x{}", stack.kind(), stack.count()))
                    .collect();
                let xp = bot.experience()?;
                println!(
                    "[{}] smelt inventory {items:?}, {} XP, level {}, progress {:.3}",
                    bot.username(),
                    xp.total,
                    xp.level,
                    xp.progress
                );
                eyre::ensure!(
                    items.iter().any(|item| item == "minecraft:iron_ingot x1"),
                    "iron ingot did not reach the inventory"
                );
                Ok::<(), eyre::Report>(())
            }
            .await;
            if let Err(err) = result {
                eprintln!("[{}] smelt failed: {err}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] smelt failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn mob(bot: Client, event: Event) -> eyre::Result<()> {
    use azalea::{
        ecs::query::With,
        entity::metadata::{Item, Pig},
        registry::builtin::ItemKind,
    };

    match event {
        Event::Spawn => {
            let result = async {
                bot.write_command_packet("gamerule spawn_mobs false");
                bot.write_command_packet("give @s iron_sword 1");
                let pig = spider::summoned::<Pig>(&bot, "summon pig ~ ~ ~1.5").await?;
                let id = pig.minecraft_id()?;
                bot.wait_ticks(15).await;
                eyre::ensure!(pig.health()? == 10.0, "pig did not start with 10 health");
                let initial = pig.position()?;
                pig.look_at()?;
                pig.attack();
                bot.wait_ticks(14).await;
                eyre::ensure!(pig.health()? == 4.0, "first sword hit left {} health", pig.health()?);
                let moved = pig.position()?;
                eyre::ensure!(initial.distance_to(moved) > 0.2, "pig never moved after being hit");
                bot.write_command_packet(&format!("tp @s {:.5} {:.5} {:.5}", moved.x, moved.y, moved.z));
                // The pig can still be in the air from the first hit.
                let arrived = || {
                    let at = bot.position()?;
                    Ok::<_, eyre::Report>((at.x - moved.x).hypot(at.z - moved.z) < 0.1)
                };
                for _ in 0..40 {
                    if arrived()? {
                        break;
                    }
                    bot.wait_ticks(1).await;
                }
                eyre::ensure!(arrived()?, "did not teleport to the pig");
                pig.attack();
                // Azalea can remove the pig before we see zero health. Follow
                // the drop instead, unless it has already been picked up.
                for _ in 0..30 {
                    if let Some(item) = bot.nearest_entity_by::<(), With<Item>>(|_| true)? {
                        let id = item.minecraft_id()?;
                        bot.wait_ticks(15).await;
                        if let Some(item) = bot.entity_by_minecraft_id(id)? {
                            let resting = item.position()?;
                            bot.write_command_packet(&format!("tp @s {:.5} {:.5} {:.5}", resting.x, resting.y, resting.z));
                        }
                        break;
                    }
                    if bot.menu()?.slots().into_iter().any(|stack| stack.kind() == ItemKind::Porkchop) {
                        break;
                    }
                    bot.wait_ticks(1).await;
                }
                bot.wait_ticks(20).await;
                eyre::ensure!(bot.entity_by_minecraft_id(id)?.is_none(), "dead pig is still tracked");
                let pork = bot.menu()?.slots().into_iter()
                    .find(|stack| stack.kind() == ItemKind::Porkchop)
                    .map_or(0, |stack| stack.count());
                eyre::ensure!((1..=3).contains(&pork), "expected porkchop x1 to x3, got {pork}");
                println!("[{}] pig health 10 -> 4, moved then killed and removed, collected minecraft:porkchop x{pork}", bot.username());
                let second = spider::summoned::<Pig>(&bot, "summon pig ~ ~ ~3").await?;
                let id = second.minecraft_id()?;
                bot.write_command_packet("kill @e[type=pig]");
                for _ in 0..40 {
                    bot.wait_ticks(1).await;
                    if bot.entity_by_minecraft_id(id)?.is_none() {
                        break;
                    }
                }
                eyre::ensure!(bot.entity_by_minecraft_id(id)?.is_none(), "/kill left the second pig tracked");
                println!("[{}] /kill removed the second pig", bot.username());
                Ok::<(), eyre::Report>(())
            }.await;
            if let Err(error) = result {
                eprintln!("[{}] mob test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] mob test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn breed(bot: Client, event: Event) -> eyre::Result<()> {
    use azalea::{
        EntityRef, Vec3,
        ecs::query::With,
        entity::metadata::{AbstractAgeableBaby, Cow},
        protocol::packets::game::s_interact::{InteractionHand, ServerboundInteract},
        registry::builtin::ItemKind,
    };

    match event {
        Event::Spawn => {
            let result = async {
                let starting_xp = bot.experience()?.total;
                let wheat_count = || -> eyre::Result<i32> {
                    Ok(bot.menu()?.slots().iter().filter(|stack| stack.kind() == ItemKind::Wheat)
                        .map(|stack| stack.count()).sum())
                };
                let wait_for_wheat = |expected| {
                    let bot = &bot;
                    async move {
                        for _ in 0..60 {
                            if wheat_count()? <= expected {
                                break;
                            }
                            bot.wait_ticks(1).await;
                        }
                        let actual = wheat_count()?;
                        eyre::ensure!(actual == expected, "expected {expected} wheat after feeding, got {actual}");
                        Ok::<(), eyre::Report>(())
                    }
                };
                // Azalea's convenience method sends two interactions. One
                // successful vanilla click sends one, which matters for calves.
                let feed = |cow: &EntityRef| -> eyre::Result<()> {
                    bot.write_packet(ServerboundInteract {
                        entity_id: cow.minecraft_id()?,
                        hand: InteractionHand::MainHand,
                        location: Vec3::new(0.0, 0.25, 0.0).into(),
                        using_secondary_action: false,
                    });
                    Ok(())
                };
                bot.write_command_packet("give @s wheat 4");
                bot.write_command_packet("summon cow ~-2.5 ~ ~1.5");
                bot.write_command_packet("summon cow ~2.5 ~ ~1.5");
                let mut adults = Box::default();
                for _ in 0..60 {
                    adults = bot.nearest_entities_by::<&AbstractAgeableBaby, With<Cow>>(|baby: &AbstractAgeableBaby| !baby.0)?;
                    if adults.len() >= 2 && wheat_count()? == 4 {
                        break;
                    }
                    bot.wait_ticks(1).await;
                }
                eyre::ensure!(adults.len() == 2 && wheat_count()? == 4, "expected two adult cows and four wheat");
                feed(&adults[0])?;
                wait_for_wheat(3).await?;
                feed(&adults[0])?;
                bot.wait_ticks(5).await;
                eyre::ensure!(wheat_count()? == 3, "feeding a cow already in love used wheat");
                feed(&adults[1])?;
                wait_for_wheat(2).await?;
                let mut calf = None;
                for _ in 0..160 {
                    calf = bot.nearest_entity_by::<&AbstractAgeableBaby, With<Cow>>(|baby: &AbstractAgeableBaby| baby.0)?;
                    if calf.is_some() && bot.experience()?.total > starting_xp {
                        break;
                    }
                    bot.wait_ticks(1).await;
                }
                let calf = calf.ok_or_else(|| eyre::eyre!("baby cow was never tracked"))?;
                let xp = bot.experience()?.total - starting_xp;
                eyre::ensure!((1..=7).contains(&xp), "expected 1 to 7 XP from breeding, got {xp}");
                eyre::ensure!(wheat_count()? == 2, "two parents should use two wheat");
                feed(&adults[0])?;
                bot.wait_ticks(5).await;
                eyre::ensure!(wheat_count()? == 2, "feeding a cow on cooldown used wheat");
                feed(&calf)?;
                wait_for_wheat(1).await?;
                println!("[{}] bred two cows, gained {xp} XP, fed the calf and checked both feeding cooldowns", bot.username());
                Ok::<(), eyre::Report>(())
            }.await;
            if let Err(error) = result {
                eprintln!("[{}] breed test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] breed test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn path(bot: Client, event: Event) -> eyre::Result<()> {
    use azalea::{
        BlockPos, Vec3,
        ecs::query::With,
        entity::metadata::Cow,
        registry::builtin::{BlockKind, ItemKind},
    };

    match event {
        Event::Spawn => {
            let result = async {
                let player = Vec3::new(8.5, -60.0, 0.5);
                bot.write_command_packet("tp @s 8.5 -60 0.5");
                let world = bot.world()?;
                let mut loaded = false;
                for _ in 0..80 {
                    loaded = {
                        let world = world.read();
                        [-2, 2]
                            .into_iter()
                            .all(|z| world.get_block_state(BlockPos::new(4, -61, z)).is_some())
                    };
                    if loaded {
                        break;
                    }
                    bot.wait_ticks(1).await;
                }
                eyre::ensure!(loaded, "both chunks for the wall must be loaded");
                bot.write_command_packet("fill 4 -60 -2 4 -59 2 stone");
                bot.write_command_packet("give @s wheat 1");
                let mut ready = false;
                for _ in 0..80 {
                    let wall = bot
                        .world()?
                        .read()
                        .get_block_state(BlockPos::new(4, -59, 0));
                    if bot.position()?.distance_to(player) < 0.2
                        && wall.is_some_and(|state| BlockKind::from(state) == BlockKind::Stone)
                        && bot.menu()?.slots()[36].kind() == ItemKind::Wheat
                    {
                        ready = true;
                        break;
                    }
                    bot.wait_ticks(1).await;
                }
                eyre::ensure!(
                    ready,
                    "expected the wall, wheat in hotbar slot 1 and the bot behind the wall"
                );
                bot.set_selected_hotbar_slot(0);
                bot.write_command_packet("summon cow 1.5 -60 0.5");

                let mut passed_end = false;
                let mut last = None;
                for _ in 0..200 {
                    if let Some(cow) = bot.nearest_entity_by::<(), With<Cow>>(|_| true)? {
                        let at = cow.position()?;
                        passed_end |= at.z < -2.0 || at.z > 3.0;
                        if passed_end && at.x > 5.0 && at.distance_to(player) < 3.0 {
                            println!("[{}] cow walked round the wall to {at:?}", bot.username());
                            return Ok(());
                        }
                        last = Some(at);
                    }
                    bot.wait_ticks(1).await;
                }
                eyre::bail!("cow did not follow wheat around the wall, last position {last:?}");
            }
            .await;
            if let Err(error) = result {
                eprintln!("[{}] path test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] path test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

#[tokio::test]
async fn commands_start_from_init_even_if_spawn_is_missing_or_late() {
    use azalea::{
        client_chat::handler::SendChatKindEvent,
        ecs::{message::Messages, schedule::Schedule, world::World},
        entity::InLoadedChunk,
        events::{LocalPlayerEvents, init_listener, spawn_listener},
    };

    for (ram_position, expected) in [(None, "list"), (Some((12.0, 320.0, 0.0)), "tp 12 320 0")] {
        let mut world = World::new();
        world.init_resource::<Messages<SendChatKindEvent>>();
        let entity = world
            .spawn((
                Account::offline("alice"),
                ClientInformation::default(),
                InLoadedChunk,
            ))
            .id();
        // The game tick can load the chunk before start_client attaches the event sender.
        let mut listeners = Schedule::default();
        listeners.add_systems((init_listener, spawn_listener));
        listeners.run(&mut world);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        world.entity_mut(entity).insert(LocalPlayerEvents(tx));
        listeners.run(&mut world);

        let bot = Client::new(entity, Arc::new(world.into()));
        let state = State {
            commands: vec!["list".into()],
            ram_position,
            ..Default::default()
        };
        let init = rx.try_recv().unwrap();
        assert!(matches!(init, Event::Init));
        assert!(rx.try_recv().is_err());
        for event in [init, Event::Spawn] {
            handle(bot.clone(), event, state.clone()).await.unwrap();
            let ecs = bot.ecs.read();
            let commands = ecs.resource::<Messages<SendChatKindEvent>>();
            let mut sent = commands.iter_current_update_messages();
            assert_eq!(sent.next().map(|cmd| cmd.content.as_str()), Some(expected));
            assert!(sent.next().is_none());
        }
    }
}
