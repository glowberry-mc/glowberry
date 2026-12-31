#!/usr/bin/env bash
# Runs every replay of a vanilla recording, to notice the ones that no longer match.
# Pull-request CI doesn't see these; .github/workflows/nightly-replays.yml runs `nightly`
# on main each night and throws the recordings away afterwards.
#
#   tools/replays.sh list                                 every replay, its probe and its variables
#   tools/replays.sh shard <k>/<n>                        replays assigned to shard k of n
#   tools/replays.sh record <folder> [name...]            record vanilla into <folder>/<name>
#   tools/replays.sh run <folder> [name...]               replay what the folder has
#   tools/replays.sh nightly <folder> [--shard k/n | ...] record, replay with retries, summarise
#
# A name can be a pattern, such as 'redstone-*'. JOBS (3) sets how many run at once,
# PROFILE=release picks the build and REQUIRE_RECORDINGS=1 fails on missing recordings.
# Keep the folder outside the checkout: recordings hold Mojang's output. Everything a
# replay or a probe printed goes in <folder>/logs.
# `run` prints "passed", "failed" or "no recording" for each and fails if any did.
# The probes' READMEs say what each recording holds and how close a replay has to come.
set -euo pipefail
cd "$(dirname "$0")/.."
export repo="$PWD"
export data_dir="${GLOWBERRY_DATA_DIR:-$repo/data/generated}"

# add <name> <probe> <variables> <tests>
# $D is the recording's own folder. Tests are filters for the server's library tests;
# "-p <package>" first picks another package and "drive <script>" runs that script
# against the server binary instead.
names=()
declare -A probe vars tests
add() {
    [[ ! -v probe[$1] ]] || { echo "Duplicate replay name: $1" >&2; exit 2; }
    names+=("$1")
    probe[$1]=$2 vars[$1]=$3 tests[$1]=$4
}
# Most of the mob probe's modes write mobs.txt and feed one variable.
mob() { add "$1" "tools/mob-probe/run.sh \$D ${4:-$1}" "$2=\$D/mobs.txt" "$3"; }
# Modes recorded side by side in one folder, by scripts that take a folder and a mode.
modes() { echo "for m in $2; do $1 \$D/\$m \$m; done"; }
scoreboard='tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java'
storage='tools/run-java.sh tools/storage-probe/StorageProbe.java'
velocity='tools/run-java.sh tools/velocity-probe'
explosion='tools/run-java.sh tools/explosion-probe/ExplosionProbe.java'

# Blocks, fluids and plants
add player-farms 'python3 tools/farm-probe/farms.py "$D"' 'GLOWBERRY_PLAYER_FARMS="$D/farms.json"' 'drive tools/farm-probe/farms.py'
for mode in grinders machines pickup end slime plants; do
    add "farm-$mode" "python3 tools/farm-probe/farms.py \"\$D\" --mode $mode" "GLOWBERRY_PLAYER_FARMS=\"\$D/$mode.json\"" 'drive tools/farm-probe/farms.py'
done
add farm-livestock 'python3 tools/farm-probe/farms.py "$D" --mode animals' 'GLOWBERRY_PLAYER_FARMS="$D/animals.json"' 'drive tools/farm-probe/farms.py'
add farm 'tools/farm-probe/run.sh $D' 'GLOWBERRY_FARM_TRACE=$D/farm.txt' matches_vanilla_farm_trace
add growth 'tools/farm-probe/run.sh $D growth' 'GLOWBERRY_GROWTH_TRACE=$D/growth.txt' matches_vanilla_growth_trace
add trees 'tools/farm-probe/run.sh $D trees' 'GLOWBERRY_TREE_TRACE=$D/trees.txt' matches_vanilla_tree_trace
add spread 'tools/farm-probe/run.sh $D spread' 'GLOWBERRY_SPREAD_TRACE=$D/spread.txt' matches_vanilla_spread_trace
add natural 'tools/farm-probe/run.sh $D natural' 'GLOWBERRY_NATURAL_TRACE=$D/natural.txt' matches_vanilla_natural_trace
add transform 'tools/farm-probe/run.sh $D transform' 'GLOWBERRY_TRANSFORM_TRACE=$D/transform.txt' matches_vanilla_transform_trace
add transform-pack 'tools/farm-probe/run.sh $D transform-pack; cp -as "$(realpath "$data_dir")" $D/generated; cp --remove-destination tools/farm-probe/axe.json $D/generated/data/minecraft/block_transformer/axe.json' \
    'GLOWBERRY_DATA_DIR=$D/generated GLOWBERRY_TRANSFORM_TRACE=$D/transform-pack.txt' matches_vanilla_transform_trace
add copper 'tools/farm-probe/run.sh $D copper' 'GLOWBERRY_COPPER_TRACE=$D/copper.txt' matches_vanilla_copper_trace
add sniffer-eggs 'tools/farm-probe/run.sh $D sniffer-eggs' 'GLOWBERRY_SNIFFER_EGG_TRACE=$D/sniffer-eggs.txt' matches_vanilla_sniffer_egg_trace
add dried-ghasts 'tools/farm-probe/run.sh $D dried-ghasts' 'GLOWBERRY_DRIED_GHAST_TRACE=$D/dried-ghasts.txt' matches_vanilla_dried_ghast_trace
add block-support 'tools/block-support-probe/run.sh $D' 'GLOWBERRY_BLOCK_SUPPORT_TRACE=$D/vanilla.txt' matches_vanilla_block_support_trace
add blocks 'tools/block-probe/run.sh $D' 'GLOWBERRY_VANILLA_DUMP=$D GLOWBERRY_SPECIAL_BLOCKS=$D/encounters.txt' \
    'mining_matches_vanilla only_empty_dry_hives_stack_with_plain_hives families_match_vanilla wall_posts_match_vanilla tall_breaks_match_vanilla special_blocks_match_vanilla --include-ignored'
add fluids 'tools/fluid-probe/run.sh $D' 'GLOWBERRY_FLUID_TRACE=$D/vanilla.txt GLOWBERRY_BOTTLE_TRACE=$D/bottles.txt' 'matches_vanilla_fluid bottles_match_vanilla'
add surface 'tools/run-java.sh tools/fluid-probe/SurfaceProbe.java $D' 'GLOWBERRY_SURFACE_TRACE=$D/surface.txt' matches_vanilla_surface_trace
add streams 'tools/run-java.sh tools/fluid-probe/StreamProbe.java $D all' 'GLOWBERRY_STREAM_TRACE=$D/streams.txt' streams_match_vanilla
add rivers 'tools/run-java.sh tools/fluid-probe/RiverProbe.java $D all' 'GLOWBERRY_RIVER_TRACE=$D/rivers.txt' rivers_match_vanilla
add gravity 'tools/gravity-probe/run.sh $D' 'GLOWBERRY_GRAVITY_TRACE=$D/vanilla.txt' vanilla_gravity_and_decay
add fire 'tools/fire-probe/run.sh $D' 'GLOWBERRY_FIRE_TRACE=$D/fire.txt' matches_vanilla_fire_trace
add weather 'tools/run-java.sh tools/fire-probe/FireProbe.java $D weather' 'GLOWBERRY_WEATHER_TRACE=$D/fire.txt' weather_intervals
add storm 'tools/fire-probe/run.sh $D storm' 'GLOWBERRY_STORM_TRACE=$D/fire.txt' matches_vanilla_storm_trace
add light 'tools/light-harness/run.sh $D' 'GLOWBERRY_LIGHT_REF=$D' '-p glowberry-light'

# Redstone: the usual layouts, then the ones kept in files of their own
add redstone 'tools/redstone-probe/run.sh $D' 'GLOWBERRY_REDSTONE_TRACE=$D/vanilla.txt' redstone_traces
for plot in wires wire-edges wire-holdout wire-steps wire-sources; do
    add "redstone-$plot" "python3 tools/redstone-probe/$plot.py > \$D/layouts.txt; tools/redstone-probe/run.sh wires \$D \$D/layouts.txt" \
        'GLOWBERRY_REDSTONE_LAYOUTS=$D/layouts.txt GLOWBERRY_WIRE_TRACE=$D/vanilla.txt' experimental_wire_traces
done
add redstone-wire-cuts 'tools/redstone-probe/run.sh wires $D tools/redstone-probe/wire-cuts.txt' \
    'GLOWBERRY_REDSTONE_LAYOUTS=$repo/tools/redstone-probe/wire-cuts.txt GLOWBERRY_WIRE_TRACE=$D/vanilla.txt' experimental_wire_traces
add redstone-wire-viewers 'python3 tools/redstone-probe/viewers.py $D' \
    'GLOWBERRY_WIRE_VIEWERS=$D/packets.txt' 'drive tools/redstone-probe/viewers.py'
for plot in containers shelves playlist song-end sparse place double chains long-chain repower creative hoppers pistons \
    bridge posreset order comparator hopperclock reinsert pots reload sculk-reload wither commands edits switches; do
    add "redstone-$plot" "tools/redstone-probe/run.sh \$D \$repo/tools/redstone-probe/$plot.txt" \
        "GLOWBERRY_REDSTONE_LAYOUTS=\$repo/tools/redstone-probe/$plot.txt GLOWBERRY_REDSTONE_TRACE=\$D/vanilla.txt" matches_vanilla_redstone_traces
done
add redstone-faces 'python3 tools/redstone-probe/transfers.py > $D/faces.txt; tools/redstone-probe/run.sh $D/faces $D/faces.txt' \
    'GLOWBERRY_REDSTONE_LAYOUTS=$D/faces.txt GLOWBERRY_REDSTONE_TRACE=$D/faces/vanilla.txt' matches_vanilla_redstone_traces

# Menus, storage and items
add storage "$storage \$D" 'GLOWBERRY_STORAGE_PROBE=$D/vanilla.tsv' storage_matches_vanilla
add boat-storage "$storage \$D boats" 'GLOWBERRY_BOAT_STORAGE=$D/vanilla.tsv' chest_boat_hopper_matches_vanilla
add bundles "$storage \$D bundles" 'GLOWBERRY_BUNDLE_TRACE=$D/vanilla.tsv' bundles_match_vanilla
add beacon "$storage \$D beacon" 'GLOWBERRY_BEACON_TRACE=$D/vanilla.tsv' beacon
add jukebox "$storage \$D jukebox" 'GLOWBERRY_JUKEBOX_TRACE=$D/vanilla.tsv' jukebox_listeners_match
add brew "$storage \$D brew \$data_dir/data/minecraft/structure/igloo/bottom.nbt" 'GLOWBERRY_BREW_TRACE=$D/vanilla.tsv' stand_totals_match_vanilla
add crafter-menu "$storage \$D crafter" 'GLOWBERRY_CRAFTER_MENU=$D/vanilla.tsv' crafter_menu_matches_vanilla
add archaeology "GLOWBERRY_PROBE_WORK=\$D/structures tools/structure-probe/places.sh \$D ruin_warm_large_8; $storage \$D/brush archaeology \$D/place/ruin_warm_large_8.txt; $storage \$D/extra archextra; $storage \$D/pots potproj; $storage \$D/potdrops potdrops" \
    'GLOWBERRY_BRUSH_TRACE=$D/brush/vanilla.tsv GLOWBERRY_BRUSH_EXTRA=$D/extra/vanilla.tsv GLOWBERRY_POT_TRACE=$D/pots/vanilla.tsv GLOWBERRY_POT_DROPS_TRACE=$D/potdrops/vanilla.tsv' tests::archaeology
add menu-clicks 'tools/run-java.sh tools/workstation-probe/WorkstationProbe.java $D clicks' 'GLOWBERRY_MENU_CLICKS=$D/clicks.tsv' menu_clicks_match_vanilla
add workstations 'tools/run-java.sh tools/workstation-probe/WorkstationProbe.java $D' \
    'GLOWBERRY_WORKSTATION_PROBE=$D/vanilla.tsv GLOWBERRY_CRAFTING_PROBE=$D/crafting.tsv' 'workstation_outcomes_match_vanilla special_crafting_matches_vanilla'
add enchantments 'tools/run-java.sh tools/enchantment-probe/EnchantmentProbe.java $D' 'GLOWBERRY_ENCHANTMENT_PROBE=$D/vanilla.tsv' enchantment_outcomes_match_vanilla
add enchantment-tools 'tools/run-java.sh tools/enchantment-probe/EnchantmentProbe.java $D tools "$repo/tools/enchantment-probe/tools.json"' 'GLOWBERRY_ENCHANTMENT_TOOLS=$D/vanilla.tsv' pack_enchantment_tools
add enchantment-actions 'tools/run-java.sh tools/enchantment-probe/EnchantmentProbe.java $D actions "$repo/tools/enchantment-probe/actions.json"' 'GLOWBERRY_ENCHANTMENT_ACTIONS=$D/vanilla.tsv' pack_enchantment_actions
add enchantment-values 'tools/run-java.sh tools/enchantment-probe/EnchantmentProbe.java $D values "$repo/tools/enchantment-probe/values.json"' 'GLOWBERRY_ENCHANTMENT_VALUES=$D/vanilla.tsv' pack_enchantment_values
add enchantment-effects 'tools/run-java.sh tools/enchantment-probe/EnchantmentProbe.java $D effects' 'GLOWBERRY_ENCHANTMENT_EFFECTS=$D/vanilla.tsv' registered_enchantment_effects_match_vanilla
add command-items 'python3 tools/admin-probe/command_items.py $D' 'GLOWBERRY_COMMAND_ITEMS=$D/items.json' 'drive tools/admin-probe/command_items.py'
add loot 'tools/run-java.sh tools/loot-probe/LootProbe.java $D' 'GLOWBERRY_LOOT_TRACE=$D' replay_vanilla_loot
add maps 'tools/map-probe/run.sh $D' 'GLOWBERRY_MAP_PROBE=$D' maps::
add writing 'tools/run-java.sh tools/writing-probe/WritingProbe.java $D' 'GLOWBERRY_WRITING_PROBE=$D/vanilla.tsv' writing_matches_vanilla

# Players, vehicles and things that fly
flags='level-seed=42\ngenerate-structures=false\nonline-mode=false\n'
player() { echo "printf '$1' > \$D/server.properties; $velocity/PlayerProbe.java \$D $2"; }
for flight in false true; do
    add "player-flight-$flight" "$(player "${flags}allow-flight=$flight\\n" '')" 'GLOWBERRY_PLAYER_TRACE=$D/players.txt' player_packets_and_flight_match_vanilla
done
add movement-edges "$(player "$flags" edges)" 'GLOWBERRY_MOVEMENT_EDGES_TRACE=$D/players.txt' movement_edges
add offsets 'tools/movement-probe/run.sh $D offset' 'GLOWBERRY_OFFSET_TRACE=$D/vanilla.txt' column_offsets_match_vanilla
add offsets-sim 'tools/movement-probe/run.sh $D offset' 'GLOWBERRY_OFFSET_TRACE=$D/vanilla.txt' '-p glowberry-block-updates column_offsets_for_placement_match_vanilla'
add jumps "$(player "$flags" jumps)" 'GLOWBERRY_JUMP_TRACE=$D/players.txt' jumps_match_vanilla
add hunger "$(player "$flags" hunger)" 'GLOWBERRY_HUNGER_TRACE=$D/players.txt' hunger_matches_vanilla
flags='online-mode=false\nenforce-secure-profile=false\nview-distance=2\nsimulation-distance=2\n'
add statistics "$(player "$flags" stats)" 'GLOWBERRY_STATS_TRACE=$D/players.txt' statistics_match_vanilla
add statistics-actions "$(player "$flags" actions)" 'GLOWBERRY_STATS_ACTIONS=$D/players.txt' action_statistics_match_vanilla
add throws 'tools/velocity-probe/record-throws.sh $D' 'GLOWBERRY_THROW_TRACE=$D' game::fireballs
add projectiles 'tools/velocity-probe/record-projectiles.sh $D' 'GLOWBERRY_PROJECTILE_TRACE=$D' game::bows
add vehicle-shots 'tools/run-java.sh tools/velocity-probe/ThrowProbe.java $D vehicles' 'GLOWBERRY_VEHICLE_SHOTS=$D/flight.txt' vehicle_shots_match_vanilla
add fishing "$velocity/FishingProbe.java \$D" 'GLOWBERRY_FISH_TRACE=$D/fishing.txt' game::fishing
# Includes passenger turns, motion, tracking and falls in both cart modes.
add carts "$velocity/CartProbe.java \$D" 'GLOWBERRY_CART_TRACE=$D/carts.txt' game::carts
add boats "$velocity/BoatProbe.java \$D" 'GLOWBERRY_BOAT_TRACE=$D/boats.txt' game::boats
add container-drops "$explosion \$D containers" 'GLOWBERRY_CONTAINER_DROPS=$D/containers.txt' container_drops_match_vanilla
add respawn-blasts "$explosion \$D" 'GLOWBERRY_BLAST_TRACE=$D/respawn-blasts.txt' respawn_blasts_match_vanilla
add end-fight "$explosion \$D end active" 'GLOWBERRY_END_PROBE=$D' 'crystal_matches_vanilla a_found_exit_saves_as_in_vanilla'
add shulkers 'tools/mob-probe/run.sh $D shulkers' 'GLOWBERRY_SHULKER_TRACE=$D/mobs.txt' 'vanilla_lid_and_flight vanilla_shulker_tracking vanilla_shulker_copies dragon_breath_reach_matches_vanilla'
add dragon-ceiling 'tools/run-java.sh tools/dragon-probe/DragonProbe.java $D ceiling' 'GLOWBERRY_CEILING_TRACE=$D/ceiling.txt' exit_heights_at_both_build_limits_survive_a_restart
add dragon-riders 'tools/run-java.sh tools/dragon-probe/DragonProbe.java $D riders' 'GLOWBERRY_DRAGON_RIDERS_TRACE=$D/riders.txt' part_riders
add dragon-rider-trip 'tools/run-java.sh tools/dragon-probe/DragonProbe.java $D rider-trip' 'GLOWBERRY_DRAGON_TRIP_TRACE=$D/rider-trip.txt' part_riders_stay
add dragon-mounted 'tools/run-java.sh tools/dragon-probe/DragonProbe.java $D mounted' 'GLOWBERRY_MOUNTED_TRACE=$D/mounted.txt' mounted_shots_match_vanilla
add dragon-impacts 'tools/run-java.sh tools/dragon-probe/DragonProbe.java $D impacts' 'GLOWBERRY_IMPACT_TRACE=$D/impacts.txt' 'solid_impacts_match_vanilla a_death_ends_wherever_it_starts'
add dragon-flight 'tools/dragon-probe/run.sh $D flight' 'GLOWBERRY_DRAGON_TRACE=$D' vanilla::dragon
add dragon-fight 'tools/dragon-probe/run.sh $D fight' 'GLOWBERRY_FIGHT_TRACE=$D' \
    'game::dragon_fight mobs::dragon crystals_go_where portals::gateways'
add charged "$explosion \$D charged" 'GLOWBERRY_CHARGED_TRACE=$D/charged.txt' charged_matches_vanilla
add wither-blasts "$explosion \$D wither" 'GLOWBERRY_WITHER_BLASTS=$D/wither.txt' wither_blasts_match_vanilla
add sleep 'tools/spawn-probe/run.sh respawn $D' 'GLOWBERRY_RESPAWN_TRACE=$D' game::sleep
add sleep-clock "$scoreboard \$D sleep-clock" 'GLOWBERRY_SLEEP_CLOCK_TRACE=$D/vanilla.tsv' skipping_the_night_matches_vanilla_clock

# Mobs
mob nether-mobs GLOWBERRY_NETHER_MOB_PROBE nether_mob_nbt_matches_vanilla_probe
vars[nether-mobs]='GLOWBERRY_NETHER_MOB_PROBE=$D'
mob ghast GLOWBERRY_GHAST_PROBE ghast_nbt_matches_vanilla_probe
vars[ghast]='GLOWBERRY_GHAST_PROBE=$D'
mob strider GLOWBERRY_STRIDER_PROBE strider_nbt_matches_vanilla_probe
vars[strider]='GLOWBERRY_STRIDER_PROBE=$D'
mob riding GLOWBERRY_RIDING_TRACE riding_matches_vanilla
vars[riding]='GLOWBERRY_RIDING_TRACE=$D'
mob peaceful GLOWBERRY_PEACEFUL_TRACE peaceful_matches_vanilla_trace
mob suffocation GLOWBERRY_SUFFOCATION_TRACE suffocation_matches_vanilla_trace
mob stray-conversion GLOWBERRY_STRAY_TRACE stray_conversion_matches_vanilla
mob bounce GLOWBERRY_BOUNCE_TRACE bounces_match_vanilla
mob path GLOWBERRY_PATH_TRACE path_recompute_matches_vanilla_probe
mob potions GLOWBERRY_POTION_TRACE potions_match_vanilla
mob burn-edges GLOWBERRY_BURN_EDGES_TRACE burn_edges_match_vanilla
mob burning GLOWBERRY_BURN_TRACE burning_matches_vanilla
mob local-rain GLOWBERRY_LOCAL_RAIN local_rain_matches_vanilla
mob sweeps GLOWBERRY_SWEEP_TRACE sweeps_match_vanilla
mob hit-motion GLOWBERRY_HIT_MOTION hit_motion_matches_vanilla
mob hit-tracking GLOWBERRY_HIT_TRACKING hit_tracking_matches_vanilla
mob player-fields GLOWBERRY_FIELD_TRACE player_fields_match_vanilla
mob combat GLOWBERRY_COMBAT_TRACE replay_vanilla_combat
mob tools GLOWBERRY_MINING_TOOL_TRACE replay_vanilla_tools
mob item-edges GLOWBERRY_ITEM_EDGES item_edges_match_vanilla
mob weapons GLOWBERRY_WEAPON_TRACE replay_vanilla_weapons
mob grudges GLOWBERRY_GRUDGE_TRACE grudges_match_vanilla
mob damage GLOWBERRY_DAMAGE_TRACE replay_vanilla_damage
mob armour-timing GLOWBERRY_ARMOUR_TIMING armour_timing_matches_vanilla
mob worn GLOWBERRY_WORN worn_matches_vanilla
add animal-encounters 'python3 tools/animal-probe/encounters.py $D' 'GLOWBERRY_ENCOUNTERS=$D/encounters.json' 'drive tools/animal-probe/encounters.py'
mob animal-gear GLOWBERRY_ANIMAL_GEAR animal_gear_matches_vanilla
mob mount-clicks GLOWBERRY_MOUNT_CLICKS mount_clicks_match_vanilla
mob falls GLOWBERRY_FALL_TRACE 'tests::fall_immunity_matches_vanilla'
mob falls-pack GLOWBERRY_FALL_PACK_TRACE packed_fall_immunity_matches_vanilla
mob effects GLOWBERRY_EFFECT_TRACE game::effects
mob effects-reactions GLOWBERRY_REACTION_TRACE removal_and_launch_match_vanilla
mob boat-seats GLOWBERRY_BOAT_SEATS boat_seats_match_vanilla boats
mob bees GLOWBERRY_BEE_TRACE mobs::bees
mob bee-farms GLOWBERRY_BEE_FARMS matches_vanilla_bee_farms
mob first-bees GLOWBERRY_FIRST_BEES first_bees_match_vanilla
mob bee-stings GLOWBERRY_BEE_STINGS matches_vanilla_sting_delays
mob bee-routes GLOWBERRY_BEE_ROUTES bee_routes_match_vanilla
mob wolf-hunts GLOWBERRY_WOLF_HUNTS wolf_hunts_match_vanilla
mob copper-golems GLOWBERRY_COPPER_GOLEM_TRACE matches_vanilla_copper_golem_trace copper
mob copper-reach GLOWBERRY_COPPER_REACH_TRACE matches_vanilla_copper_reach_trace
mob swimming GLOWBERRY_SWIMMING_TRACE swimming_routes_match_vanilla
mob aquatic GLOWBERRY_AQUATIC_TRACE mobs::aquatic
mob reinforcements GLOWBERRY_REINFORCEMENTS reinforcements_match_vanilla
mob zombie-variants GLOWBERRY_ZOMBIE_VARIANTS zombie_variants
mob variant-groups GLOWBERRY_VARIANT_GROUPS 'zombie_variants variant_spawns'
mob companions GLOWBERRY_COMPANION_TRACE companion_encounters_match_vanilla
for mode in companionBehaviour companionDetails catPlots tamePack skelFamily; do
    mob "companions-$mode" GLOWBERRY_COMPANION_BEHAVIOUR companion_behaviour_matches_vanilla "$mode"
done
mob idle-walks GLOWBERRY_IDLE_WALKS idle_walks_match_vanilla
mob walk-surfaces GLOWBERRY_WALK_SURFACES walk_surfaces_match_vanilla
mob walk-edges GLOWBERRY_WALK_EDGES walk_edges_match_vanilla
mob farm-animals GLOWBERRY_FARM_ANIMALS farm_animals_match_vanilla
mob special GLOWBERRY_SPECIAL_TRACE special_mobs_match_vanilla
mob hearts GLOWBERRY_HEART_TRACE heart_encounters_match_vanilla
mob illagers GLOWBERRY_ILLAGER_TRACE game::mobs::illager
mob vindicator GLOWBERRY_VINDICATOR_TRACE vindicator_approach
add illusions 'tools/run-java.sh tools/mob-probe/StepProbe.java $D illusions' 'GLOWBERRY_ILLUSIONS=$D/illusions' illusions_match_vanilla
mob shore GLOWBERRY_SHORE_TRACE shore_
mob mounts GLOWBERRY_MOUNT_TRACE mounts_match_vanilla
mob camel-idle GLOWBERRY_CAMEL_IDLE idle_mounts_match_vanilla
mob village-mobs GLOWBERRY_VILLAGE_MOBS_TRACE mobs::village
mob portals GLOWBERRY_PORTAL_TRACE recorded_portal_arrivals
mob portal-review GLOWBERRY_PORTAL_REVIEW 'only_root_contact_can_take_a_rider_through pig_enters_the_end_and_returns'
mob leash-long GLOWBERRY_PORTAL_LEASH portal_leads_expire_in_the_destination
add portal-blocks 'tools/block-probe/run.sh $D portals' 'GLOWBERRY_PORTAL_BLOCKS=$D/mobs.txt' recorded_portal_creation_in_a_cold_nether
mob bats GLOWBERRY_BAT_TRACE game::mobs::bat
mob bat-flight GLOWBERRY_BAT_FLIGHT bat_flight_matches_vanilla
mob rabbits GLOWBERRY_RABBIT_TRACE rabbit_plots_match_vanilla
mob rabbit-gardens GLOWBERRY_RABBIT_GARDENS rabbit_gardens_match_vanilla
add rabbit-farms 'for m in spectator creative; do tools/mob-probe/run.sh $D/$m rabbit-gardens $m; done' 'GLOWBERRY_RABBIT_FARMS=$D' rabbit_farms_match_vanilla
mob tuning GLOWBERRY_MOB_TUNING mob_tuning_matches_vanilla
mob attributes GLOWBERRY_MOB_BASES mob_bases_match_vanilla
mob utility GLOWBERRY_UTILITY_TRACE utility_matches_vanilla
mob placement-clicks GLOWBERRY_PLACEMENT_CLICKS placement_clicks_match_vanilla
mob egg-use GLOWBERRY_EGG_USE egg_use_matches_vanilla
mob egg-components GLOWBERRY_EGG_COMPONENTS egg_components_match_vanilla
mob paintings GLOWBERRY_PAINTING_TRACE paintings_match_vanilla
mob wither GLOWBERRY_WITHER_TRACE wither_matches_vanilla
mob wither-fight GLOWBERRY_WITHER_FIGHT 'wither_fight_matches_vanilla wither_idle_matches_vanilla'
mob wither-outcomes GLOWBERRY_WITHER_OUTCOMES "wither_outcomes_match_vanilla wither_soils_match_vanilla" "wither-fight outcomes"
mob guardians GLOWBERRY_GUARDIAN_TRACE guardian_attacks_match_vanilla
mob guardian-review GLOWBERRY_GUARDIAN_REVIEW_TRACE guardian_review
mob guardian-boxed GLOWBERRY_GUARDIAN_BOXED_TRACE guardian_boxed_matches_vanilla
mob chase GLOWBERRY_CHASE_TRACE chases_match_vanilla
mob melee-waits GLOWBERRY_MELEE_WAITS melee_waits_match_vanilla
mob stroll-waits GLOWBERRY_STROLL_WAITS stroll_waits_match_vanilla
mob zombie-doors GLOWBERRY_ZOMBIE_DOORS_TRACE zombie_doors_match_vanilla_probe
mob mob-pickup GLOWBERRY_MOB_PICKUP_TRACE mob_pickup_matches_vanilla_probe
mob creeper-drops GLOWBERRY_CREEPER_DROPS_TRACE creeper_drops_match_vanilla_probe
mob rider-physics GLOWBERRY_RIDER_PHYSICS rider_physics_matches_vanilla
mob horse-turns GLOWBERRY_HORSE_TURNS horse_turns_match_vanilla
mob push GLOWBERRY_PUSH_TRACE replay_vanilla_push
mob noai-motion GLOWBERRY_NOAI_MOTION_TRACE no_ai_motion_matches_vanilla
mob noai-push GLOWBERRY_NOAI_PUSH_TRACE no_ai_pushes
add raids 'tools/mob-probe/run.sh $D raids' 'GLOWBERRY_RAID_TRACE=$D' game::raids
add raid-life 'tools/mob-probe/run.sh $D raids life' 'GLOWBERRY_RAID_LIFE=$D/life/life.txt' raid_life
# Plots on the spawn probe's runner write a file named after the plots.
plots() { add "$1" "tools/mob-probe/run.sh \$D $2" "$3=\$D/$1.txt" "$4"; }
add allays 'for n in 1 2 3 4; do tools/mob-probe/run.sh $D/$n allays; done' 'GLOWBERRY_ALLAY_TRACE=$D' matches_vanilla_allay_trace
plots allay-idle 'allays allay-idle' GLOWBERRY_ALLAY_IDLE_TRACE idle_allays_
plots allay-deliveries 'allays allay-deliveries' GLOWBERRY_ALLAY_DELIVERIES deliveries_take_as_long_as_vanillas
plots sniffers sniffers GLOWBERRY_SNIFFER_TRACE matches_vanilla_sniffer_trace
plots sniffer-habits 'sniffers sniffer-habits' GLOWBERRY_SNIFFER_HABITS sniffers_keep_vanilla_habits
plots goats goats GLOWBERRY_GOAT_TRACE matches_vanilla_goat_trace
plots foxes foxes GLOWBERRY_FOX_TRACE matches_vanilla_fox_trace
plots fox-habits 'foxes fox-habits' GLOWBERRY_FOX_HABITS 'foxes_keep_vanilla_habits foxes_seek_shelter_as_often_as_vanillas'
plots armadillos armadillos GLOWBERRY_ARMADILLO_TRACE matches_vanilla_armadillo_trace
plots pandas pandas GLOWBERRY_PANDA_TRACE matches_vanilla_panda_trace
plots panda-habits 'pandas panda-habits' GLOWBERRY_PANDA_HABITS pandas_keep_vanilla_habits
plots polar-bears polar-bears GLOWBERRY_BEAR_TRACE matches_vanilla_bear_trace
plots polar-bear-habits 'polar-bears polar-bear-habits' GLOWBERRY_BEAR_HABITS bears_keep_vanilla_habits
plots happy-ghasts happy-ghasts GLOWBERRY_HAPPY_GHAST_TRACE 'matches_vanilla_happy_ghast_trace a_rider_who_dies_stays_aboard'
plots happy-ghast-idle 'happy-ghasts happy-ghast-idle' GLOWBERRY_HAPPY_GHAST_IDLE idle_happy_ghasts_drift_like_vanilla
plots gear 'happy-ghasts gear' GLOWBERRY_GEAR_TRACE gear_matches_vanilla
plots mount-jumps 'happy-ghasts mount-jumps' GLOWBERRY_MOUNT_JUMPS mount_jumps_match_vanilla
plots piglins piglins GLOWBERRY_PIGLIN_TRACE piglins_match_vanilla
add departures 'tools/run-java.sh tools/mob-probe/StepProbe.java $D departures' 'GLOWBERRY_DEPARTURES=$D/departures' departures_match_vanilla
add impacts 'tools/run-java.sh tools/mob-probe/StepProbe.java $D impacts' 'GLOWBERRY_IMPACTS=$D/impacts' simultaneous_impacts_match_vanilla
add steps 'tools/mob-probe/run.sh $D steps' 'GLOWBERRY_STEP_TRACE=$D' 'tests::footsteps starting_weapons_match_vanilla'
# Scripts, one recording for each file in a folder
script() { add "$1" "tools/mob-probe/run.sh \$D script \$repo/tools/mob-probe/$1/*.txt" "$2=\$D" "$1_match_vanilla"; }
add status 'tools/mob-probe/run.sh $D script $repo/tools/mob-probe/{status,punch,short-ids}.txt' 'GLOWBERRY_STATUS_TRACE=$D' 'status_resends projectile_punches short_item_ids'
script stands GLOWBERRY_STAND_TRACE
script hazards GLOWBERRY_HAZARD_TRACE
add listeners 'tools/mob-probe/run.sh $D script "$repo/tools/mob-probe/listeners.txt"' 'GLOWBERRY_LISTENER_TRACE=$D/listeners.txt' listeners_match_vanilla
add boarding-edges 'tools/mob-probe/run.sh "$D" script "$repo/tools/mob-probe/boarding-edges.txt"' 'GLOWBERRY_BOARDING_EDGES_TRACE=$D/boarding-edges.txt' boarding_edges_match_vanilla
add boarding 'mkdir "$D/scripts"; python3 tools/mob-probe/boarding.py > "$D/scripts/boarding.txt"; tools/mob-probe/run.sh "$D" script "$D/scripts/boarding.txt"' 'GLOWBERRY_BOARDING_TRACE=$D/boarding.txt' boarding_matches_vanilla
script contacts GLOWBERRY_CONTACT_TRACE
add flight-edge 'tools/mob-probe/run.sh "$D" script "$repo/tools/mob-probe/flight-edge.txt"' 'GLOWBERRY_FLIGHT_EDGE=$D/flight-edge.txt' flight_edge_matches_vanilla
add placed-data 'tools/mob-probe/run.sh $D script "$repo/tools/mob-probe/placed.txt" "$repo/tools/mob-probe/gaps.txt" "$repo/tools/mob-probe/placing.txt"' 'GLOWBERRY_PLACED_TRACE=$D' tests::stands::placement
script cubes GLOWBERRY_CUBE_TRACE
script events GLOWBERRY_EVENT_TRACE
for rate in event-rates witch-rate; do
    add "$rate" "tools/mob-probe/run.sh \$D script \"\$repo/tools/mob-probe/$rate.txt\"" "GLOWBERRY_EVENT_RATES=\$D/$rate.txt" repeated_mob_events_match_vanilla
done
add free-ghast 'tools/mob-probe/run.sh $D script "$repo/tools/mob-probe/free-ghast.txt"' 'GLOWBERRY_GHAST_FLIGHTS=$D/free-ghast.txt' game::tests::events::free_ghasts_
script springs GLOWBERRY_SPRING_TRACE
script displays GLOWBERRY_DISPLAY_TRACE
script mannequins GLOWBERRY_MANNEQUIN_TRACE
tests[mannequins]='mannequins_match_vanilla mannequins_take_their_gear_with_them'
script selectors GLOWBERRY_SELECTOR_TRACE
vars[selectors]='GLOWBERRY_SELECTOR_TRACE=$D/selectors.txt'
script decor GLOWBERRY_DECOR_TRACE
script fixtures GLOWBERRY_FIXTURE_TRACE
tests[decor]=decor_matches_vanilla
# The wildlife replays read each mode's recording from one folder.
add wildlife 'mkdir -p $D/traces; for m in frogs frog-hunt frog-breed frog-leaps frog-pool turtles turtle-eggs turtle-home turtle-sea turtle-homing dolphins dolphin-company dolphin-boats dolphin-anger nautiluses nautilus-hunt nautilus-rides zombie-nautiluses undead-shells sea-life-feeding; do tools/mob-probe/run.sh $D/$m $m; cp $D/$m/mobs.txt $D/traces/$m.txt; done; MOB_PROBE_BIOME=minecraft:ocean tools/mob-probe/run.sh $D/dolphin-treasure dolphin-treasure; cp $D/dolphin-treasure/mobs.txt $D/traces/' \
    'GLOWBERRY_WILDLIFE_TRACE=$D/traces' 'mobs::frog mobs::turtle mobs::eggs mobs::dolphin mobs::nautilus'
probe[wildlife]+='dolphin-treasure.txt'

# Villages and trades
mob village GLOWBERRY_VILLAGE_TRACE village_day_across_save_and_return
vars[village]='GLOWBERRY_VILLAGE_TRACE=$D'
mob village-work GLOWBERRY_VILLAGE_WORK compost_levels_follow_the_vanilla_distribution
mob villager-restock GLOWBERRY_RESTOCK_TRACE restock_replays_every_vanilla_tick
mob trade-progress GLOWBERRY_TRADE_PROGRESS a_discounted_trade_levels_the_farmer
vars[trade-progress]='GLOWBERRY_TRADE_PROGRESS=$D'
add trade-rebalance 'tools/mob-probe/run.sh $D trade-rebalance' 'GLOWBERRY_TRADE_REBALANCE=$D' trade_rebalance_matches_vanilla
add trade-loot 'tools/run-java.sh tools/loot-probe/LootProbe.java $D trade-rebalance' 'GLOWBERRY_REBALANCE_LOOT=$D' trade_rebalance_chests
add trades "$(modes tools/mob-probe/run.sh 'trades trade-normal trade-maps trade-repeat')" \
    'GLOWBERRY_TRADE_TRACE=$D/trades GLOWBERRY_TRADE_MAPS=$D/trade-normal GLOWBERRY_TRADE_FLAT=$D/trade-maps GLOWBERRY_TRADE_REPEAT=$D/trade-repeat' match_vanilla_sequences

# Spawning
spawn() { add "$1" "tools/spawn-probe/run.sh $1 > \$D/spawns.txt" "$2=\$D/spawns.txt" "$3"; }
spawn slimes GLOWBERRY_SLIME_TRACE slime_placement_matches_vanilla_probe
spawn jockeys GLOWBERRY_JOCKEY_TRACE jockey_rates_match_vanilla
spawn bee-spawns GLOWBERRY_BEE_SPAWNS mobs::bees
spawn water-spawns GLOWBERRY_WATER_SPAWNS aquatic_packs_and_placements_match_vanilla
spawn variant-spawns GLOWBERRY_VARIANT_SPAWNS variant_spawns
spawn farm-spawns GLOWBERRY_FARM_SPAWNS farm_animals_spawn_like_vanilla
spawn companion-spawns GLOWBERRY_COMPANION_SPAWNS companion_spawns_match_vanilla
spawn patrols GLOWBERRY_PATROL_TRACE illager_patrols_match_vanilla
mob siege GLOWBERRY_SIEGE_TRACE siege_wave_and_late_viewer
mob siege-edges GLOWBERRY_SIEGE_EDGES siege_edges "siege edges"
spawn mount-spawns GLOWBERRY_MOUNT_SPAWNS mount_groups_match_vanilla
spawn trader-spawns GLOWBERRY_TRADER_TRACE replay_trader
spawn phantoms GLOWBERRY_PHANTOM_TRACE phantom_spawns_match_vanilla
spawn bat-spawns GLOWBERRY_BAT_SPAWNS bat_spawns_match_vanilla
spawn rabbit-spawns GLOWBERRY_RABBIT_SPAWNS rabbit_spawns
spawn wildlife-spawns GLOWBERRY_WILDLIFE_SPAWNS wildlife_spawns
spawn guardian-spawns GLOWBERRY_GUARDIAN_SPAWNS guardian_placement
add bat-plots 'for m in bat-dark bat-floor bat-night3; do tools/mob-probe/run.sh $D/$m $m; done; cat $D/bat-*/mobs.txt > $D/plots.txt' 'GLOWBERRY_BAT_PLOTS=$D/plots.txt' bat_plots_match_vanilla
add surface-scan 'tools/spawn-probe/run.sh surface-scan $D' 'GLOWBERRY_SPAWN_SCAN=$D/spawn-chunks.txt' spiral_covers_the_square_once
add flooded-scan 'tools/spawn-probe/run.sh surface-scan $D flooded' 'GLOWBERRY_SPAWN_NOISE_SCAN=$D/spawn.txt' all_water_spawn_matches_vanilla
add spawners 'tools/spawn-probe/run.sh spawners $D' 'GLOWBERRY_SPAWNER_TRACE=$D/spawners.txt' odd_spawners_match_vanilla
add spawner-cart 'tools/spawn-probe/run.sh cart $D' 'GLOWBERRY_SPAWNER_CART_TRACE=$D/spawner-cart.txt' spawner_cart_matches_vanilla
add egg-spawners 'tools/spawn-probe/run.sh egg-spawners $D' 'GLOWBERRY_EGG_SPAWNERS=$D/mobs.txt' egg_spawners_match_vanilla
add animal-light 'tools/spawn-probe/run.sh animal-light $D' 'GLOWBERRY_ANIMAL_LIGHT_TRACE=$D/animal-light.txt' 'animal_spawner_light animal_population_light'
add categories 'tools/spawn-probe/run.sh categories $D' 'GLOWBERRY_CATEGORY_TRACE=$D/categories.txt' 'categories_match_vanilla ordinary_spawners_match_vanilla spawner_trials_match_vanilla'
add spawn-draws 'tools/mob-probe/run.sh $D natural 1 0 1 10 placement' 'GLOWBERRY_AMBIENT_TRACE=$D/mobs.txt' aborted_ambient_packs_match_vanilla
add spawn-passes 'tools/mob-probe/run.sh $D natural 1 0 1 10 passes' 'GLOWBERRY_PASS_TRACE=$D/mobs.txt' 'live_passes_match_vanilla live_setup_matches_vanilla'
add spawn-setup 'GLOWBERRY_REGIONAL_SETUP=1 tools/mob-probe/run.sh $D natural 1 0 1 10 passes' 'GLOWBERRY_PASS_TRACE=$D/mobs.txt' live_setup_matches_vanilla
add spawn-caps 'for s in 160 224; do tools/mob-probe/run.sh $D/$s natural 2 $s 1 10 caps; done; cat $D/{160,224}/mobs.txt > $D/caps.txt' 'GLOWBERRY_CAP_TRACE=$D/caps.txt' cap_layouts_match_vanilla
add despawning 'tools/mob-probe/run.sh $D natural 1 0 1 10 despawn' 'GLOWBERRY_DESPAWN_TRACE=$D/mobs.txt' idle_rolls_match_vanilla
add population 'tools/mob-probe/run.sh $D flat plains 1 -3 legacy $(seq 1 256)' 'GLOWBERRY_MOB_TRACE=$D/mobs.txt' population_matches_vanilla_probe
add population-normal 'tools/mob-probe/run.sh $D normal 42 -8 -8 8 8' 'GLOWBERRY_MOB_TRACE=$D/mobs.txt' animal_population_real_worldgen_matches_vanilla
add trials 'tools/spawn-probe/run.sh trials $D' 'GLOWBERRY_TRIAL_TRACE=$D/trials.txt' trials_match_vanilla
add vaults 'tools/spawn-probe/run.sh vaults $D' 'GLOWBERRY_VAULT_TRACE=$D/vaults.txt' vaults_match_vanilla
add ominous 'tools/spawn-probe/run.sh ominous $D' 'GLOWBERRY_OMINOUS_TRACE=$D/ominous.txt' releases_match_vanilla
add breezes 'tools/spawn-probe/run.sh breezes $D' 'GLOWBERRY_BREEZE_TRACE=$D/breezes.txt' breezes_match_vanilla
add wardens 'tools/spawn-probe/run.sh wardens $D' 'GLOWBERRY_SHRIEKER_TRACE=$D/shriekers.txt GLOWBERRY_WARDEN_TRACE=$D/wardens.txt' 'shriekers_match_vanilla wardens_match_vanilla'
add catalysts 'tools/spawn-probe/run.sh catalysts $D' 'GLOWBERRY_CATALYST_TRACE=$D/catalysts.txt' deaths_match_vanilla
add sculk-spread 'tools/spawn-probe/run.sh sculk-spread $D' 'GLOWBERRY_SCULK_TRACE=$D/sculk-spread.txt' spreading_matches_vanilla
add monument 'GLOWBERRY_PROBE_WORK=$D/work tools/structure-probe/places.sh $D monument_basin_1; tools/spawn-probe/run.sh monument $D/bounds > $D/bounds.txt; cat $D/place/monument_basin_1.txt $D/bounds.txt > $D/monument.txt' \
    'GLOWBERRY_MONUMENT_TRACE=$D/monument.txt' guardian_bounds

# Commands, chat and administration
admin() { add "$1" "$(modes "python3 tools/admin-probe/$2" "$4"); $scoreboard \$D/tree $5" "$3=\$D" "$6"; }
admin locations locations.py GLOWBERRY_LOCATE_TRACE 'force locate worlds poi complete surfaces heights spacing teams refusals edges dead far' locations 'commands::replay world::locate world::poi'
admin world-edits world_edit.py GLOWBERRY_WORLD_EDIT_TRACE 'setblock fill clone dimensions biomes gaps wide overhangs template jigsaw features-0 features-1 structures-0 structures-1 structures-2 structures-3 complete' edits edit::recorded
admin tick tick.py GLOWBERRY_TICK_TRACE 'replies frozen living more edges travel floating stopwatch random diagnostics diagnostic_limits' ticks 'commands::tick commands::diagnostics'
probe[tick]=${probe[tick]/\/tree /\/trees }
probe[tick]+='; python3 tools/admin-probe/diagnostics.py $D/perms'
add monster-rules 'python3 tools/admin-probe/monster_rules.py $D' 'GLOWBERRY_MONSTER_RULES=$D/rules.json' 'drive tools/admin-probe/monster_rules.py'
add peaceful-spawns 'python3 tools/admin-probe/peaceful_spawns.py $D' 'GLOWBERRY_PEACEFUL_SPAWNS=$D/peaceful.json' 'drive tools/admin-probe/peaceful_spawns.py'
add ticket-move 'python3 tools/admin-probe/ticket_move.py $D' 'GLOWBERRY_TICKET_MOVE=$D/move.json' 'drive tools/admin-probe/ticket_move.py'
add peaceful-biomes 'python3 tools/admin-probe/peaceful_biomes.py $D' 'GLOWBERRY_PEACEFUL_BIOMES=$D/biomes.json' 'drive tools/admin-probe/peaceful_biomes.py'
add inhabited-time 'python3 tools/admin-probe/inhabited.py $D' 'GLOWBERRY_INHABITED_TRACE=$D' 'drive tools/admin-probe/inhabited.py'
add spawn-area 'python3 tools/admin-probe/spawn_area.py $D' 'GLOWBERRY_SPAWN_AREA=$D/area.json' 'drive tools/admin-probe/spawn_area.py'
add command-arguments 'python3 tools/admin-probe/command_arguments.py $D' 'GLOWBERRY_COMMAND_ARGUMENTS=$D/arguments.json' 'drive tools/admin-probe/command_arguments.py'
add command-perf 'python3 tools/admin-probe/command_perf.py $D' 'GLOWBERRY_COMMAND_PERF=$D/perf.json' 'drive tools/admin-probe/command_perf.py'
add command-sprints 'python3 tools/admin-probe/sprints.py $D' 'GLOWBERRY_SPRINT_TRACE=$D/sprints.json' 'drive tools/admin-probe/sprints.py'
add command-parts 'python3 tools/admin-probe/command_parts.py $D' 'GLOWBERRY_COMMAND_PARTS=$D/parts.json' 'drive tools/admin-probe/command_parts.py'
add command-targets 'python3 tools/admin-probe/command_targets.py $D' 'GLOWBERRY_COMMAND_TARGETS=$D/targets.json' 'drive tools/admin-probe/command_targets.py'
add command-scores 'python3 tools/admin-probe/command_scores.py $D' 'GLOWBERRY_COMMAND_SCORES=$D/scores.json' 'drive tools/admin-probe/command_scores.py'
add command-failures 'python3 tools/admin-probe/command_failures.py $D' 'GLOWBERRY_COMMAND_FAILURES=$D/failures.json' 'drive tools/admin-probe/command_failures.py'
add command-more 'python3 tools/admin-probe/command_more.py $D' 'GLOWBERRY_COMMAND_MORE=$D/more.json' 'drive tools/admin-probe/command_more.py'
add command-fill-limits 'python3 tools/admin-probe/fill_limits.py $D' 'GLOWBERRY_FILL_LIMITS=$D/limits.json' 'drive tools/admin-probe/fill_limits.py'
add command-spaces 'python3 tools/admin-probe/command_spaces.py $D' 'GLOWBERRY_COMMAND_SPACES=$D/spaces.json' 'drive tools/admin-probe/command_spaces.py'
add command-values 'python3 tools/admin-probe/command_values.py $D' 'GLOWBERRY_COMMAND_VALUES=$D/values.json' 'drive tools/admin-probe/command_values.py'
for mode in bed text effects; do
    add "command-$mode" "python3 tools/admin-probe/replies.py \$D $mode" "GLOWBERRY_REPLY_TRACE=\$D/$mode.json" 'drive tools/admin-probe/replies.py'
done
add teleports "$(modes 'python3 tools/admin-probe/teleport.py' 'forms mobs flying placed others riders players leads sleepers crossings turns views many far carts cart_trips cart_riders cart_seats cart_order')" 'GLOWBERRY_TELEPORT_TRACE=$D' teleport::recorded
add lists 'rmdir "$D"; python3 tools/admin-probe/lists.py $D' 'GLOWBERRY_LIST_TRACE=$D' damaged_lists_match_vanilla
add anger 'python3 tools/admin-probe/anger.py $D' 'GLOWBERRY_ANGER_TRACE=$D/universal-anger.json GLOWBERRY_PACK_ALERT_TRACE=$D/pack-alerts.json' replays_vanilla_recording
add game-modes 'python3 tools/admin-probe/modes.py $D' 'GLOWBERRY_MODE_TRACE=$D' 'drive tools/admin-probe/modes.py'
add harvest-drops 'python3 tools/admin-probe/harvest.py $D' 'GLOWBERRY_HARVEST_TRACE=$D' 'drive tools/admin-probe/harvest.py'
add placement-obstacles 'python3 tools/admin-probe/obstacles.py $D' 'GLOWBERRY_OBSTACLE_TRACE=$D' 'drive tools/admin-probe/obstacles.py'
add menu-routes 'python3 tools/admin-probe/menu_routes.py $D' 'GLOWBERRY_MENU_ROUTES=$D' 'drive tools/admin-probe/menu_routes.py'
add shared-chest 'python3 tools/admin-probe/shared.py $D' 'GLOWBERRY_SHARED_TRACE=$D' 'drive tools/admin-probe/shared.py'
add using-items 'python3 tools/admin-probe/using.py $D' 'GLOWBERRY_USING_TRACE=$D' 'drive tools/admin-probe/using.py'
add survival-tools 'python3 tools/admin-probe/tools.py $D' 'GLOWBERRY_TOOL_TRACE=$D' 'drive tools/admin-probe/tools.py'
add gameplay 'python3 tools/admin-probe/gameplay.py $D' 'GLOWBERRY_GAMEPLAY_TRACE=$D' 'drive tools/admin-probe/gameplay.py'
add held-items 'python3 tools/admin-probe/held.py $D' 'GLOWBERRY_HELD_TRACE=$D' 'drive tools/admin-probe/held.py'
add spectator 'python3 tools/admin-probe/spectator.py $D' 'GLOWBERRY_SPECTATOR_TRACE=$D' 'drive tools/admin-probe/spectator.py'
add game-rules 'python3 tools/admin-probe/gamerules.py $D' 'GLOWBERRY_GAMERULE_TRACE=$D' 'drive tools/admin-probe/gamerules.py'
add overlays 'rmdir "$D"; python3 tools/admin-probe/overlays.py $D' 'GLOWBERRY_OVERLAY_TRACE=$D' \
    'block_overlays_match_vanilla idle_bee_and_breeze_overlays_match_vanilla village_and_intersection_markers_match_vanilla raid_overlay_matches_vanilla nether_structure_matches_vanilla'
add entity-paths 'rmdir "$D"; python3 tools/admin-probe/overlays.py $D --paths' 'GLOWBERRY_ENTITY_PATH_TRACE=$D' entity_path_follows_the_chase
add pearl-expiry 'python3 tools/admin-probe/pearl_expiry.py $D/isolated stationary && python3 tools/admin-probe/pearl_expiry.py $D/prepared crossing' 'GLOWBERRY_PEARL_TRACE=$D' frozen_pearl_expiry_matches_vanilla
add game-tests 'python3 tools/admin-probe/game_tests.py $D' 'GLOWBERRY_GAME_TEST_TRACE=$D/vanilla.tsv' 'drive tools/admin-probe/game_tests.py'
add test-timelines 'rmdir "$D"; python3 tools/admin-probe/test_timelines.py $D' 'GLOWBERRY_TIMELINE_TRACE=$D' 'drive tools/admin-probe/test_timelines.py'
add pack-tests 'python3 tools/admin-probe/test_instances.py $D runs' 'GLOWBERRY_PACK_TEST_TRACE=$D/vanilla.tsv' 'drive tools/admin-probe/test_instances.py'
add test-instances 'python3 tools/admin-probe/test_instances.py $D' 'GLOWBERRY_TEST_INSTANCE_TRACE=$D/vanilla.tsv' 'drive tools/admin-probe/test_instances.py'
add test-blocks 'python3 tools/admin-probe/test_blocks.py $D' 'GLOWBERRY_TEST_BLOCK_TRACE=$D/vanilla.tsv' 'drive tools/admin-probe/test_blocks.py'
add structure-blocks "$(modes 'python3 tools/admin-probe/structure_blocks.py' 'actions limits loose detect detect-names power saving creatures names loading odd-0 odd-1 files jigsaws dimensions restart players-0 players-1 players-2 players-3 players-4 generate-0 generate-1 generate-2')" \
    'GLOWBERRY_STRUCTURE_BLOCK_TRACE=$D' 'drive tools/admin-probe/structure_blocks.py'
add peers 'python3 tools/admin-probe/peers.py $D' 'GLOWBERRY_PEER_TRACE=$D' 'drive tools/admin-probe/peers.py'
add player-motion 'python3 tools/admin-probe/player_motion.py $D' 'GLOWBERRY_PLAYER_MOTION_TRACE=$D/motion.json' player_motion_matches_vanilla
add usercache 'python3 tools/admin-probe/usercache.py $D/server' 'GLOWBERRY_USERCACHE_TRACE=$D/server' 'drive tools/admin-probe/usercache.py'
add usercache-expiry 'PROBE_EXPIRY=1 python3 tools/admin-probe/usercache.py $D/server' 'PROBE_EXPIRY=1 GLOWBERRY_USERCACHE_TRACE=$D/server' 'drive tools/admin-probe/usercache.py'
add joins 'python3 tools/admin-probe/joins.py $D' 'GLOWBERRY_JOIN_TRACE=$D' 'drive tools/admin-probe/joins.py'
add tick-end 'python3 tools/admin-probe/tick_end.py $D' 'GLOWBERRY_TICK_END_TRACE=$D' 'drive tools/admin-probe/tick_end.py'
add input-order 'python3 tools/admin-probe/input_order.py $D' 'GLOWBERRY_INPUT_ORDER_TRACE=$D' 'drive tools/admin-probe/input_order.py'
add remote 'GLOWBERRY_REMOTE_PARTS=rcon,query,management,joining python3 tools/remote-probe/remote.py $D' 'GLOWBERRY_REMOTE_PARTS=rcon,query,management,joining GLOWBERRY_REMOTE_TRACE=$D' 'drive tools/remote-probe/remote.py'
add client-commands 'GLOWBERRY_REMOTE_PARTS=client-commands python3 tools/remote-probe/remote.py $D' 'GLOWBERRY_REMOTE_PARTS=client-commands GLOWBERRY_REMOTE_TRACE=$D' 'drive tools/remote-probe/remote.py'
add tracking-views 'python3 tools/settings-probe/views.py $D' 'GLOWBERRY_VIEW_TRACE=$D/views.json' 'drive tools/settings-probe/views.py'
add settings 'python3 tools/settings-probe/settings.py $D' 'GLOWBERRY_SETTINGS_TRACE=$D' 'drive tools/settings-probe/settings.py'
add chat 'tools/run-java.sh tools/chat-probe/ChatProbe.java $D' 'GLOWBERRY_CHAT_PROBE=$D/vanilla.tsv' signed_chat
add advancements 'tools/advancement-probe/run.sh $D' 'GLOWBERRY_ADVANCEMENT_PROBE=$D' game::advancements
add advancement-actions 'tools/advancement-probe/run.sh $D actions' 'GLOWBERRY_ACTIONS=$D/actions.tsv' action_criteria_match_vanilla
add body "$scoreboard \$D body" 'GLOWBERRY_BODY_TRACE=$D/vanilla.tsv' body_lifetime_matches_vanilla
add locator "$scoreboard \$D locator" 'GLOWBERRY_LOCATOR_TRACE=$D/vanilla.tsv' 'locator_walk_matches_vanilla scoreboard_components_match_vanilla'
add feedback "mkdir -p \$D/tree; cp tools/scoreboard-probe/feedback.txt \$D/tree/commands.txt; $scoreboard \$D/tree feedback; python3 tools/datapack-probe/data_commands.py \$D/offers offers" 'GLOWBERRY_FEEDBACK_TRACE=$D' 'command_feedback_matches_vanilla feedback_completions_match_vanilla'
add audiences "$scoreboard \$D audiences" 'GLOWBERRY_AUDIENCE_TRACE=$D/vanilla.tsv' command_audiences_match_vanilla
add helmets 'for who in alice witness; do
    pack=$D/$who/worlds/scoreboard/datapacks/probe
    mkdir -p "$pack/data/test/advancement"
    echo "{\"pack\":{\"description\":\"\",\"min_format\":[120,0],\"max_format\":1000}}" > "$pack/pack.mcmeta"
    cp tools/scoreboard-probe/helmet.json "$pack/data/test/advancement/"
    tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$D/$who" "helmet-$who"
done' 'GLOWBERRY_HELMET_TRACE=$D' attack_criteria_match_vanilla
add scoreboard "$scoreboard \$D" 'GLOWBERRY_SCOREBOARD_WORLD=$D/worlds/scoreboard' scoreboard
add execute "$scoreboard \$D execute" 'GLOWBERRY_EXECUTE_TRACE=$D/vanilla.tsv' execute_
add border "$scoreboard \$D border; $scoreboard \$D/extra border-extra; $scoreboard \$D/shots border-shots" \
    'GLOWBERRY_BORDER_TRACE=$D GLOWBERRY_BORDER_EXTRA=$D/extra/extra.tsv GLOWBERRY_BORDER_SHOTS=$D/shots/shots.tsv' border
add time-data "$scoreboard \$D time-data" 'GLOWBERRY_TIME_DATA_TRACE=$D/vanilla.tsv' time_and_data_get_match_vanilla
add time-clocks "$scoreboard \$D time-clocks; $scoreboard \$D time-clocks-restart" 'GLOWBERRY_TIME_CLOCKS_TRACE=$D' time_clocks_match_vanilla
add tags 'tools/datapack-probe/run.sh $D' 'GLOWBERRY_DATAPACK_PROBE=$D' '-p glowberry-protocol update_tags_match_vanilla'
add map-search 'python3 tools/datapack-probe/map_search.py $D' 'GLOWBERRY_MAP_SEARCH=$D' map_searches_match_vanilla
add pack-trades 'python3 tools/datapack-probe/trades.py $D' 'GLOWBERRY_PACK_TRADES=$D' pack_trades_match_vanilla
add functions "$(modes 'python3 tools/datapack-probe/functions.py' 'run macros limits depth forks ticks loading levels high_levels bad_levels contexts queues pending long overflow_calls overflow_lines overflow_tags overflow_ifs'); $scoreboard \$D/trees functions" \
    'GLOWBERRY_FUNCTION_TRACE=$D' functions::tests
add data "$(modes 'python3 tools/datapack-probe/data_commands.py' 'paths edits sources literals deep_values deep_joins deep_paths targets clients blocks entities0 entities1 entities2 entities3 compute compute_edges completions clear slots0 slots1 slots2 block_slots items dressed saddled carried air restart comparators0 comparators1 comparators2 comparators3'); $scoreboard \$D/trees data" \
    'GLOWBERRY_DATA_TRACE=$D' data::recorded
add pack-registries "$(modes 'python3 tools/datapack-probe/registries.py' 'wire damage_new damage_changed enchant_new decor variants restarts')" \
    'GLOWBERRY_REGISTRY_TRACE=$D' 'registry_ entity_replay::damage_new entity_replay::damage_changed'
add pack-references 'rmdir "$D"; PROBE_ONLY="^(damage_tag_missing|pot_empty|timeline_clock|table_enchantment)$" python3 tools/datapack-probe/registries.py $D broken' 'GLOWBERRY_PACK_BROKEN_TRACE=$D' registry_broken_references
add pack-broken 'rmdir "$D"; python3 tools/datapack-probe/registries.py $D broken' 'GLOWBERRY_PACK_BROKEN_TRACE=$D' '-p glowberry-data broken_entries'
add pack-loot "$(modes 'python3 tools/datapack-probe/loot.py' 'broken modifiers predicates players entities numbers selectors modify tables contexts chests')" \
    'GLOWBERRY_PACK_LOOT_TRACE=$D' data::recorded
add environment 'python3 tools/datapack-probe/entity_commands.py $D/environment environment' 'GLOWBERRY_ENVIRONMENT_TRACE=$D' data::recorded::environment_values
add temporary-modifiers 'python3 tools/datapack-probe/data_commands.py $D/temporary temporary' 'GLOWBERRY_TEMPORARY_TRACE=$D' data::recorded::temporary_modifiers
add cast 'python3 tools/datapack-probe/data_commands.py $D/cast cast' 'GLOWBERRY_CAST_TRACE=$D' data::recorded::cast_entities
add fittings 'python3 tools/datapack-probe/data_commands.py $D/fittings fittings' 'GLOWBERRY_FITTINGS_TRACE=$D' data::recorded::container_loot_and_readers
add motion-edits 'python3 tools/datapack-probe/data_commands.py $D/motion motion' 'GLOWBERRY_MOTION_EDITS=$D' data::recorded::stationary_edits
add literal 'python3 tools/datapack-probe/data_commands.py $D/literal literal' 'GLOWBERRY_LITERAL_TRACE=$D' data::recorded::literal_edits
add absorption 'python3 tools/datapack-probe/entity_commands.py $D/absorption absorption' 'GLOWBERRY_ABSORPTION_TRACE=$D' entity_replay::absorption
add entity-commands "$(modes 'python3 tools/datapack-probe/entity_commands.py' 'attributes attribute_ranges attribute_bases0 attribute_bases1 attribute_bases2 attribute_sent attribute_clients attribute_lives damage damage_kinds0 damage_kinds1 damage_kinds2 damage_types0 damage_types1 damage_types2 damage_players damage_rules deaths deadly ride ride_kinds0 ride_kinds1 ride_turns ride_facing rotate enchant swing swing_turns compute_command compute_invalid same_block completions saves stacks0 stacks1 stacks2 lowered0 lowered1 lowered2'); $scoreboard \$D/trees entities" \
    'GLOWBERRY_ENTITY_COMMAND_TRACE=$D' 'data::recorded entity_replay'
add reloads "$(modes 'python3 tools/datapack-probe/reload.py' 'support blocks tags reload broken packs menus joins found scan')" 'GLOWBERRY_RELOAD_TRACE=$D' datapacks::tests

# Chunks
add chunk-packets 'tools/chunk-probe/run.sh $D 42 -3 -3 3 3' 'GLOWBERRY_CHUNK_PACKETS=$D' biome_containers_match_vanilla_chunk_packets
add chunk-upgrade 'tools/chunk-probe/upgrade.sh $D' 'GLOWBERRY_UPGRADE_WORLD=$D' upgraded_vanilla_world_matches_resaved

# World generation. The feature and structure probes' READMEs have more dumps to add by hand.
add generated-ticks 'printf "level-seed=-7201781277196754223\ngenerate-structures=false\n" > "$D/server.properties"; echo eula=true > "$D/eula.txt"; tools/run-java.sh tools/worlddiff-probe/WorldDiffProbe.java "$D" -6 -6 6 6' \
    'GLOWBERRY_GENERATED_TICKS=$D' generated_tick_queues_match_vanilla
add ruin-ticks 'printf "level-seed=42\ngenerate-structures=true\ndifficulty=easy\n" > "$D/server.properties"; echo eula=true > "$D/eula.txt"; tools/run-java.sh tools/worlddiff-probe/WorldDiffProbe.java "$D" 25 -85 37 -73' \
    'GLOWBERRY_RUIN_TICKS=$D' ruin_tick_queues_match_vanilla
add cave-vines 'printf "level-seed=42\ngenerate-structures=false\n" > "$D/server.properties"; echo eula=true > "$D/eula.txt"; PROBE_CAVE_VINES=1 tools/run-java.sh tools/worlddiff-probe/WorldDiffProbe.java "$D" -1 -1 1 1' \
    'GLOWBERRY_VINE_TRACE=$D/vines.txt' marked_lava_exposes_a_cave_vine_tip
add edge-growth 'for seed in 7 31337; do dir=$D/$seed; mkdir "$dir"; printf "level-seed=%s\ngenerate-structures=false\n" "$seed" > "$dir/server.properties"; echo eula=true > "$dir/eula.txt"; PROBE_EDGE_GROWTH=1 tools/run-java.sh tools/worlddiff-probe/WorldDiffProbe.java "$dir" -4 -4 4 4; done' \
    'GLOWBERRY_EDGE_GROWTH_TRACE=$D' edge_growth_matches_vanilla
add worldgen 'for d in "" "nether all" "end all"; do tools/worldgen-harness/run.sh $D $d; done' 'GLOWBERRY_WORLDGEN_REF=$D' '-p glowberry-terrain'
strip="sed 's/^\[[^]]*\] \[[^]]*\]: \[STDOUT\]: //'"
add features "for c in seeds order mth ellipsoids reach simplex states; do tools/feature-probe/run.sh \$c | $strip > \$D/\$c.txt; done; mkdir -p \$D/places; for f in \$repo/tools/feature-probe/places/*.txt; do tools/feature-probe/run.sh places \$f | $strip > \$D/places/\$(basename \$f .txt).out; done" \
    'GLOWBERRY_FEATURE_PROBE=$D' '-p glowberry-features seeds_dump order_matches ellipsoids_match reach_matches shapes_match noise:: trig:: places_match'
add end-cities "mkdir -p \$D/starts \$D/place; export PROBE_DIMENSION=the_end PROBE_BIOME=minecraft:end_highlands GLOWBERRY_PROBE_WORK=\$D/work; tools/structure-probe/run.sh starts 42 -256 -256 255 255 all pieces | $strip > \$D/starts/end_42.txt; tools/structure-probe/run.sh place minecraft:end_city 1..512 3 5 'end_stone*65' none | $strip > \$D/place/end_city.txt" \
    'GLOWBERRY_STRUCTURE_PROBE=$D GLOWBERRY_STRUCTURE_ONLY=end_city' '-p glowberry-structures starts_match places_match'
add structures "GLOWBERRY_PROBE_WORK=\$D/work tools/structure-probe/places.sh \$D; GLOWBERRY_PROBE_WORK=\$D/work tools/structure-probe/run.sh rotations | $strip > \$D/rotations.txt; GLOWBERRY_PROBE_WORK=\$D/work tools/structure-probe/run.sh rings minecraft:strongholds 42 | $strip > \$D/rings.txt" \
    'GLOWBERRY_STRUCTURE_PROBE=$D' '-p glowberry-structures places_match rings_match states_match'

add pack-terrain 'python3 tools/datapack-probe/terrain.py $D' 'GLOWBERRY_PACK_TERRAIN_REF=$D' pack_surface_matches_harness
for kind in 'presets settings glowberry-server preset::tests::settings' 'preset-spawns spawns glowberry-server preset::tests::spawns' \
    'preset-features settings glowberry-features flat_features' 'preset-rings settings glowberry-structures rings'; do
    read -r name mode package test <<< "$kind"
    add "$name" "tools/preset-probe/run.sh \$D $mode" 'GLOWBERRY_PRESET_PROBE=$D' "-p $package $test"
done

# Known failures on main: exact failing test or drive case names plus triage reason.
# Nightly only treats a failure as known if the run finished normally and every
# failing test/case is listed here. Crashes, timeouts or extra failures fail the run.
declare -A known_tests known_reason
known() {
    [[ -v probe[$1] ]] || { echo "Unknown replay in known failures: $1" >&2; exit 2; }
    known_tests[$1]=$2
    known_reason[$1]=$3
}
known raid-life 'game::raids::tests::raid_life::celebrating_raiders_jump_as_often_as_vanillas' 'Glowberry bug: a celebrating raider jumps on 1 chance in 20 where vanilla has 1 in 25, and a witch among the same raiders jumps about twice as often as vanilla'
known world-edits 'game::commands::edit::recorded::jigsaw_wells_stop_above_the_bedrock' 'Glowberry bug: /place jigsaw can write the bottom of a village well over the last layer of dirt and the bedrock, which vanilla leaves alone'
known gameplay 'flight:near current:standing splashes:flying' 'Glowberry bugs: leaving Spectator for Creative just above the ground keeps a player flying, a current pushing a standing player who stays still makes no swimming or step sounds, and water reaching a flying player makes no splash'
known free-ghast 'game::tests::events::free_ghasts_fly_as_high_as_vanillas' 'Glowberry bug: wherever there is ground below, a wild ghast only ever flies downwards, where most of vanilla'\''s set off upwards'
known allay-idle 'game::mobs::allay::tests::idle_allays_drift_like_vanilla' 'Glowberry bug: an allay with nothing to do starts its next stroll without a rest about one time in three, where vanilla'\''s does about one time in 25'
known happy-ghasts 'game::mobs::happy_ghast::tests::a_rider_who_dies_stays_aboard_like_vanillas' 'Glowberry bug: a rider who dies leaves the happy ghast at once, where vanilla'\''s stays aboard'
known mannequins 'game::tests::mannequins::mannequins_take_their_gear_with_them' 'Glowberry bug: each thing worn by a mannequin a player kills has an 8.5% chance to drop, where vanilla'\''s drop nothing'
known fox-habits 'game::mobs::fox::tests::foxes_seek_shelter_as_often_as_vanillas' 'Glowberry bug: in a storm a fox sets off for shelter about 15% more often and sits down a third as often as vanilla'\''s'
known idle-walks 'game::mobs::chase::idle_walks_match_vanilla_out_of_step' 'Glowberry bug: fewer breezes on a deep floor and camels set off within 100 ticks than in vanilla and more wardens, and on a thin floor one armadillo in 13 stays put for 400 ticks where one in 23 of vanilla'\''s does'
known sniffer-habits 'game::mobs::sniffer::tests::sniffers_keep_vanilla_habits_out_of_step' 'Glowberry bug: a sniffer in love sniffs about 1.7 times as often as vanilla'\''s, one that cannot sniff yet (a baby, or one still resting) strolls about two thirds as often, and one standing in water never strolls'
known breezes 'game::mobs::breeze::tests::breezes_match_vanilla_out_of_step' 'Glowberry bug: idle breezes slide 6.4 blocks on average where vanilla'\''s slide 6.7, and a breeze never gives up a leap to slide instead, which vanilla'\''s does about once in ten fights'
known events 'game::tests::events::game_events_match_vanilla' 'test/probe bugs (daylight detector time mismatch and single-run chance plots) plus cactus item fire event'
known structures 'places_match_vanilla' 'test bug: Layered::min_y hardcodes 0 for flat depth instead of -64 used by StructureProbe'
known trials 'game::trials::tests::trials_match_vanilla' 'test bug: stale filter strips vanilla 600-tick trial_omen resends now matched by Glowberry (b77e0a77)'
known effects 'game::effects::tests::reaction_timing_and_counts_match_vanilla' 'test bug: joins player without acknowledge_spawn so spawn_protection (ab6aa507) blocks /kill'
known effects-reactions 'game::effects::tests::removal_and_launch_match_vanilla' 'test bug: joins player without acknowledge_spawn so spawn_protection (ab6aa507) blocks /kill'
known statistics 'game::statistics::tests::statistics_match_vanilla' 'test bug: joins player without acknowledge_spawn so spawn_protection (ab6aa507) blocks /kill'
known catalysts 'game::catalysts::tests::deaths_match_vanilla' 'test bug: joins players without acknowledge_spawn so spawn_protection (ab6aa507) blocks player death cases'
known decor 'game::tests::decor::decor_matches_vanilla' 'test bug: joins Alice without acknowledge_spawn so spawn_protection (ab6aa507) blocks void damage'
known creeper-drops 'game::explosion::tests::creeper_drops_match_vanilla_probe' 'test bug: missing forced chunk ticket after 2820e530 paused projectiles outside simulation'
known redstone-switches 'game::redstone::tests::matches_vanilla_redstone_traces' 'test bug: only forces chunk (0,0), pausing projectiles crossing into (0,1) after 2820e530'
known streams 'game::tests::streams::streams_match_vanilla' 'test bug: uses add_test_chunk without entity chunks or forced tickets, pausing projectiles after 2820e530'
known stands 'game::tests::stands::stands_match_vanilla' 'test bug: inline chunk-gen mob at tick 234 gets highest entity ID and hijacks Alice hit last'
known placed-data 'game::tests::stands::placement::contacts_match_vanilla' 'test bug: formats coordinates to 6 decimals while probe writes 12'
known displays 'game::tests::displays::displays_match_vanilla' 'test bug: skips labelling lightning_bolt in vanilla traces after 3c7a3707 kept bolts tracked'
known surface 'game::tests::surface::matches_vanilla_surface_trace' 'test bug: skips SurfaceProbe hold() pre-tick, diverging on wet drag after 9561e744'
known archaeology 'game::tests::archaeology::pot_projectiles_match_vanilla' 'probe bug: shulker_bullet added to projectile list without updating StorageProbe'
known egg-use 'game::mobs::utility::tests::egg_use_matches_vanilla' 'test bug: never clears awaiting_teleport so mob spawn-egg interactions are rejected'
known bees 'game::mobs::bees::tests::matches_vanilla_hive_entry_with_leads_and_passengers' 'test bug: calls tick_entities without sync_entities after ec82b637 deferred seat broadcasts'

# Measured seconds (record + replay) for the slowest replays, used to pack
# nightly shards evenly and cap retries on long replays. Unlisted default to 24s.
declare -A weight=(
    [entity-commands]=2254 [structure-blocks]=1349 [anger]=1343 [world-edits]=1161
    [structures]=1126 [teleports]=1083 [locations]=989 [data]=907 [settings]=831
    [wildlife]=721 [functions]=706 [features]=646 [tick]=610 [reloads]=510
    [events]=398 [inhabited-time]=341 [pack-broken]=310 [dragon-fight]=296
    [pack-loot]=287 [pack-registries]=269 [rivers]=400 [remote]=251
    [pearl-expiry]=232 [farm-grinders]=218 [idle-walks]=215 [redstone]=194
    [player-farms]=179 [steps]=174 [raids]=169 [dragon-flight]=164
    [farm-plants]=157 [redstone-reload]=154 [growth]=152 [pack-trades]=129
    [game-tests]=127 [rabbit-farms]=125 [bees]=122 [free-ghast]=116
    [farm-livestock]=115 [polar-bears]=111 [sleep-clock]=98 [event-rates]=94
    [sleep]=86 [archaeology]=72 [throws]=70 [spawn-caps]=68 [maps]=68
    [game-rules]=67 [charged]=63 [wither-blasts]=58 [test-timelines]=58
    [movement-edges]=56 [trades]=53 [pack-tests]=53 [time-clocks]=53
    [streams]=52 [allays]=100 [allay-deliveries]=51 [witch-rate]=50 [border]=49
    [monster-rules]=47 [overlays]=44 [contacts]=37 [pack-terrain]=37
)

usage() { sed -n '2,/^set/{/^set/d;s/^# \{0,1\}//;p}' "$0"; exit 2; }
command="${1:-}"
[[ $command == list || ($command == shard && $# -eq 2) || ($command == @(record|run|nightly) && $# -ge 2) ]] || usage

# A replay that nobody listed here would go unnoticed again. These read a whole world or something hand made,
# narrow a run down or, for the admin probe, need a bot to record.
elsewhere='GLOWBERRY_ADMIN_PROBE GLOWBERRY_CARVED_WORLD GLOWBERRY_CHAT_TEST_CERTIFICATE GLOWBERRY_COLUMN
    GLOWBERRY_DECORATED_WORLD GLOWBERRY_END_ORDER GLOWBERRY_WORLD
    GLOWBERRY_GROUND_TRACE GLOWBERRY_PROBE GLOWBERRY_UPGRADE_REF GLOWBERRY_VANILLA_PLAYER GLOWBERRY_VANILLA_WORLD'
unlisted="$(comm -23 \
    <(grep -rhoE '"GLOWBERRY_[A-Z_]+((TRACE|PROBE|SPAWNS|PLOTS|REF|DUMP|SCAN)"|"\)( else|\?|\.map))' crates --include=*.rs |
        grep -oE 'GLOWBERRY_[A-Z_]+' | sort -u) \
    <(printf '%s\n' "${vars[@]}" $elsewhere | grep -oE 'GLOWBERRY_[A-Z_]+' | sort -u))"
[ -z "$unlisted" ] || echo "not in $0:" $unlisted >&2

shard_pick() {
    [[ $1 =~ ^([1-9][0-9]*)/([1-9][0-9]*)$ ]] || { echo "Invalid shard: $1 (expected k/n)" >&2; exit 2; }
    local k=${BASH_REMATCH[1]} n=${BASH_REMATCH[2]}
    (( k >= 1 && k <= n )) || { echo "Shard $k out of range 1..$n" >&2; exit 2; }
    for name in "${names[@]}"; do printf '%s\t%s\n' "$name" "${weight[$name]:-24}"; done |
        python3 "$repo/tools/replays_helper.py" shard "$k" "$n"
}

if [ "$command" = list ]; then
    for name in "${names[@]}"; do
        printf '%s\n    %s\n    %s\n    %s\n' "$name" "${probe[$name]}" "${vars[$name]}" "${tests[$name]}"
    done
    exit
fi
[ "$command" != shard ] || { shard_pick "$2"; exit; }

export folder="$(realpath -m "$2")"
shift 2
case "$folder/" in "$repo"/*) echo "Keep recordings outside the checkout." >&2; exit 2 ;; esac
[[ $folder$repo != *[[:space:]]* ]] || { echo "Neither the folder nor the checkout can have a space in its path." >&2; exit 2; }
mkdir -p "$folder/logs"

chosen=()
shard_label=""
if [ "${1:-}" = --shard ]; then
    [ $# -eq 2 ] || usage
    shard_label="shard $2"
    mapfile -t chosen < <(shard_pick "$2")
else
    for name in "${names[@]}"; do
        for pattern in "${@:-*}"; do
            # shellcheck disable=SC2053
            if [[ $name == $pattern ]]; then chosen+=("$name"); break; fi
        done
    done
fi
[ ${#chosen[@]} != 0 ] || { echo "No such replay: $*" >&2; exit 2; }
export jobs="${JOBS:-3}"

# Records one replay atomically into $folder/$name, keeping probe output private.
record_one() {
    local name=$1 probe_cmd=$2
    export D="$folder/unfinished/$name"
    rm -rf "$D" && mkdir -p "$D"
    if nice -n 15 bash -euo pipefail -c "$probe_cmd" > "$folder/logs/$name.record.log" 2>&1; then
        mv "$D" "$folder/$name"
        return 0
    fi
    rm -rf "$D"
    return 1
}
export -f record_one

if [ "$command" = record ]; then
    record() {
        [ ! -e "$folder/$1" ] || { echo "kept          $1"; return; }
        if record_one "$1" "$2"; then echo "recorded      $1 (${SECONDS}s)"
        else echo "failed        $1 (${SECONDS}s, see logs/$1.record.log)"; return 1; fi
    }
    export -f record
    for name in "${chosen[@]}"; do printf '%s\0%s\0' "$name" "${probe[$name]}"; done |
        xargs -0 -n 2 -P "$jobs" bash -c 'record "$@"' _
    exit
fi

# Build once, keeping compiler output in private logs, and cache each package's --list.
build_targets() {
    local require_existing=$1 packages=() server= rc=0
    for name in "${chosen[@]}"; do
        [ "$require_existing" = 1 ] && [ ! -e "$folder/$name" ] && continue
        case "${tests[$name]}" in
            -p*) read -r _ package _ <<< "${tests[$name]}"; packages+=("$package") ;;
            drive*) server=1 ;;
            *) packages+=(glowberry-server) ;;
        esac
    done
    if [ -n "$server" ]; then
        cargo build --locked ${PROFILE:+--profile "$PROFILE"} -p glowberry-server > "$folder/logs/build-server.log" 2>&1 || rc=$?
        echo "built glowberry-server (exit $rc)"
        [ "$rc" -eq 0 ] || exit "$rc"
    fi
    export programs="$folder/logs/programs" target="${CARGO_TARGET_DIR:-$repo/target}/${PROFILE:-debug}"
    : > "$programs"
    for package in $(printf '%s\n' "${packages[@]}" | sort -u); do
        local only=() json="$folder/logs/build-$package.json"
        [ "$package" != glowberry-server ] || only=(--lib)
        rc=0
        cargo test --locked ${PROFILE:+--profile "$PROFILE"} -p "$package" "${only[@]}" --no-run --message-format=json \
            > "$json" 2> "$folder/logs/build-$package.log" || rc=$?
        echo "built $package tests (exit $rc)"
        [ "$rc" -eq 0 ] || exit "$rc"
        python3 "$repo/tools/replays_helper.py" programs "$package" "$json" >> "$programs"
        rm -f "$json"
        local all="$folder/logs/tests.$package.all" ign="$folder/logs/tests.$package.ignored"
        : > "$all"; : > "$ign"
        while read -r _ program; do
            "$program" --list --include-ignored 2>/dev/null | sed -n 's/: test$//p' >> "$all"
            "$program" --list --ignored 2>/dev/null | sed -n 's/: test$//p' >> "$ign"
        done < <(grep "^$package " "$programs" || true)
        sort -u -o "$all" "$all"; sort -u -o "$ign" "$ign"
        comm -23 "$all" "$ign" > "$folder/logs/tests.$package.active"
    done
}

# Verify every path variable and required recording entry exists and is non-empty.
check_inputs() {
    python3 "$repo/tools/replays_helper.py" check-inputs "$@"
}

# Verify a replay's script or test filters before (and during) execution.
check_spec() {
    local -a filters; read -ra filters <<< "$1"
    if [ "${filters[0]}" = drive ]; then
        [ -f "${filters[1]}" ] || { echo "missing drive script"; return 1; }
        return 0
    fi
    local package=glowberry-server exact=0 f
    if [ "${filters[0]}" = -p ]; then package="${filters[1]}" filters=("${filters[@]:2}"); fi
    local list="$folder/logs/tests.$package.active" matchers=()
    for f in "${filters[@]}"; do
        case "$f" in
            --include-ignored) list="$folder/logs/tests.$package.all" ;;
            --ignored) list="$folder/logs/tests.$package.ignored" ;;
            --exact) exact=1 ;;
            -*) ;;
            *) matchers+=("$f") ;;
        esac
    done
    if [ "${#matchers[@]}" = 0 ]; then [ -s "$list" ] || { echo "ran no tests"; return 1; }; return 0; fi
    local gf=(-Fq); [ "$exact" = 0 ] || gf=(-Fxq)
    for f in "${matchers[@]}"; do grep "${gf[@]}" -- "$f" "$list" || { echo "filter matched no tests: $f"; return 1; }; done
}

# Shared replay runner for both `run` and `nightly`.
# Sets `outcome` (pass|normal_fail|crash_fail|config_fail) and `detail` (allowlisted/fixed text only).
replay_one() {
    local name=$1 var_expr=$2 test_spec=$3
    export D="$folder/$name"
    local log="$folder/logs/$name.log" package=glowberry-server
    local -a set filters
    eval "set=($var_expr)"
    read -ra filters <<< "$test_spec"
    outcome="" detail=""
    if ! detail=$(check_spec "$test_spec"); then outcome=config_fail; return 0; fi
    if ! detail=$(check_inputs "${set[@]}"); then outcome=crash_fail; return 0; fi

    if [ "${filters[0]}" = drive ]; then
        local rc=0
        env GLOWBERRY_DATA_DIR="$data_dir" "${set[@]}" nice -n 15 timeout 3600 python3 "${filters[1]}" "$target/glowberry" > "$log" 2>&1 || rc=$?
        [ "$rc" -eq 0 ] && { outcome=pass; return 0; }
        IFS=$'\t' read -r outcome detail < <(python3 "$repo/tools/replays_helper.py" parse-drive "$rc" "$log")
        return 0
    fi

    [ "${filters[0]}" != -p ] || { package="${filters[1]}"; filters=("${filters[@]:2}"); }
    : > "$log"
    local -a runs=()
    local i=0 program rc bin_log
    while read -r _ program; do
        i=$((i + 1)); bin_log="$folder/logs/$name.bin.$i.$$.log"; rc=0
        (cd "$repo/crates/$package" && env GLOWBERRY_DATA_DIR="$data_dir" "${set[@]}" \
            nice -n 15 timeout 3600 "$program" "${filters[@]}" --nocapture --test-threads 2) > "$bin_log" 2>&1 || rc=$?
        cat "$bin_log" >> "$log"; runs+=("$rc:$bin_log")
    done < <(grep "^$package " "$programs" || true)
    IFS=$'\t' read -r outcome detail < <(python3 "$repo/tools/replays_helper.py" parse-tests "$folder/logs/tests.$package.all" "${runs[@]}")
    for spec in "${runs[@]}"; do rm -f "${spec#*:}"; done
}

# Counts a drive's failing cases and names those its probe command spells out. The rest
# may quote a recording, so they are only counted. Usage: count_cases <cases> <probe command>
count_cases() {
    local item named="" n=0
    set -f
    for item in $1; do
        n=$((n + 1))
        [[ " ${2//[\"\';]/ } " != *" ""$item"" "* ]] || named+=" $item"
    done
    set +f
    echo "$n cases${named:+:$named}"
}

write_result() {
    local tmp="$folder/results/$1.tsv.tmp.$$"
    printf '%s\t%s\t%d\t%d\t%s\n' "$1" "$2" "$3" "$4" "$5" > "$tmp"
    mv -f "$tmp" "$folder/results/$1.tsv"
}
export -f check_inputs check_spec count_cases replay_one write_result

if [ "$command" = nightly ]; then
    nightly_start=$SECONDS
    build_targets 0
    mkdir -p "$folder/results"
    export retries="${RETRIES:-2}"
    nightly_one() {
        local name=$1 probe_cmd=$2 var_expr=$3 test_spec=$4 k_tests=$5 k_reason=$6 wt=$7
        local start=$SECONDS attempt unexpected_err="" last_err="" is_drive=0
        [[ $test_spec != drive\ * ]] || is_drive=1
        if ! detail=$(check_spec "$test_spec"); then
            write_result "$name" failed 0 $((SECONDS - start)) "$detail"
            echo "failed        $name (0s): $detail"; return 0
        fi
        # Cap retries on long replays (>=10 min) to 1 so shards keep clear timeout headroom.
        local max_retries=$retries
        (( wt < 600 || max_retries <= 1 )) || max_retries=1
        local max_attempts=$((max_retries + 1))

        for (( attempt = 1; attempt <= max_attempts; attempt++ )); do
            rm -rf "$folder/$name" "$folder/unfinished/$name"
            if ! record_one "$name" "$probe_cmd"; then
                last_err="record failed"
                [ -n "$unexpected_err" ] || unexpected_err="$last_err"
                continue
            fi
            replay_one "$name" "$var_expr" "$test_spec"
            rm -rf "$folder/$name"
            local elapsed=$((SECONDS - start))
            if [ "$outcome" = pass ]; then
                if [ -n "$unexpected_err" ]; then
                    write_result "$name" unstable "$attempt" "$elapsed" "$unexpected_err"
                    echo "unstable      $name (${elapsed}s, $((attempt - 1))/$max_retries retries): $unexpected_err"
                elif [ -n "$k_tests" ]; then
                    write_result "$name" fixed "$attempt" "$elapsed" "$k_reason"
                    echo "fixed         $name (${elapsed}s, known failure now passing: $k_reason)"
                else
                    write_result "$name" passed 1 "$elapsed" ""
                    echo "passed        $name (${elapsed}s)"
                fi
                return 0
            fi
            if [ "$outcome" = config_fail ]; then
                local err="${unexpected_err:-$detail}"
                write_result "$name" failed "$attempt" "$elapsed" "$err"
                echo "failed        $name (${elapsed}s): $err"; return 0
            fi
            local safe_err="$detail" extra=""
            if [ "$outcome" = normal_fail ]; then
                if [ -n "$k_tests" ]; then
                    local recovered="" item
                    set -f
                    for item in $detail; do
                        [[ " $k_tests " == *" ""$item"" "* ]] || extra+="${extra:+ }$item"
                    done
                    set +f
                    if [ -z "$extra" ]; then
                        if [ -n "$unexpected_err" ] && [ "$attempt" = 2 ]; then
                            write_result "$name" unstable "$attempt" "$elapsed" "$unexpected_err, then only known failures"
                            echo "unstable      $name (${elapsed}s, 1/$max_retries retries): $unexpected_err, then only known failures"; return 0
                        fi
                        # Two or more are no fluke, even if the last attempt had none.
                        if [ -n "$unexpected_err" ]; then
                            write_result "$name" failed "$attempt" "$elapsed" "$unexpected_err"
                            echo "failed        $name (${elapsed}s): $unexpected_err"; return 0
                        fi
                        set -f
                        for item in $k_tests; do
                            [[ " $detail " == *" ""$item"" "* ]] || recovered+="${recovered:+ }$item"
                        done
                        set +f
                        local note="$k_reason"
                        [ -z "$recovered" ] || note+=" [recovered: $recovered]"
                        write_result "$name" known "$attempt" "$elapsed" "$note"
                        echo "known failure $name (${elapsed}s): $note"; return 0
                    fi
                    if [ "$is_drive" = 1 ]; then safe_err="unexpected drive mismatch ($(count_cases "$extra" "$probe_cmd"))"
                    else safe_err="unexpected failing tests: $extra"; fi
                elif [ "$is_drive" = 1 ]; then
                    safe_err="drive mismatch ($(count_cases "$detail" "$probe_cmd"))"
                fi
            fi
            if [ "$outcome" = normal_fail ] && [ "$is_drive" = 0 ]; then
                echo "attempt $attempt     $name: $safe_err"
                python3 "$repo/tools/replays_helper.py" failures "$folder/logs/$name.log" ${extra:-$detail}
            fi
            last_err="$safe_err"
            [ -n "$unexpected_err" ] || unexpected_err="$safe_err"
        done
        local elapsed=$((SECONDS - start)) err="${unexpected_err:-$last_err}"
        write_result "$name" failed "$max_attempts" "$elapsed" "$err"
        echo "failed        $name (${elapsed}s, $max_attempts attempts): $err"
    }
    export -f nightly_one
    for name in "${chosen[@]}"; do
        printf '%s\0%s\0%s\0%s\0%s\0%s\0%s\0' "$name" "${probe[$name]}" "${vars[$name]}" \
            "${tests[$name]}" "${known_tests[$name]:-}" "${known_reason[$name]:-}" "${weight[$name]:-24}"
    done | xargs -0 -n 7 -P "$jobs" bash -c 'nightly_one "$@"' _

    python3 "$repo/tools/replays_helper.py" summary "$shard_label" $((SECONDS - nightly_start)) "$folder/results" "${chosen[@]}"
    exit
fi

build_targets 1

run() {
    if [ ! -e "$folder/$1" ]; then
        echo "no recording  $1"
        [ "${REQUIRE_RECORDINGS:-0}" = 1 ] && return 1 || return 0
    fi
    replay_one "$1" "$3" "$4"
    if [ "$outcome" = pass ]; then echo "passed        $1 (${SECONDS}s)"; return; fi
    local why="$detail"
    [[ $4 != drive\ * || $outcome != normal_fail ]] || why="drive mismatch ($(count_cases "$detail" "$2"))"
    local recorded changed
    recorded=$(stat -L -c %Y "$folder/$1")
    changed=$(git log -1 --format=%ct -- $(grep -oE 'tools/[a-z-]+' <<< "$2" | sort -u))
    [ "$recorded" -ge "${changed:-0}" ] || why+=' (the recording is older than its probe)'
    echo "failed        $1 (${SECONDS}s, see logs/$1.log): $why"
    return 1
}
export -f run
for name in "${chosen[@]}"; do
    printf '%s\0%s\0%s\0%s\0' "$name" "${probe[$name]}" "${vars[$name]}" "${tests[$name]}"
done | xargs -0 -n 4 -P "$jobs" bash -c 'run "$@"' _
