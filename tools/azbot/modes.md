# Choosing an Azbot mode

Use the [local runner](README.md#running-locally). The [README](README.md#what-it-tests)
covers joining questions, End trips, the dragon fight, hoppers, storage, copper
and sleep. The [launcher](run-e2e.sh) sets up the world, permissions, extra
clients and restarts. These are the observations that distinguish the other runs.

## Players and packets

* `walk-flat` checks unobstructed travel. `walk-seed-42` stops at a step.
* `glide` compares the pilot's boost, crash and correction with an observer's pose and motion.
* `suffocate` swaps stone for glass around the player's head. The launcher
  doesn't run it, so pass `--suffocate` to the bot.
* `damage` covers environmental hits, drowning, respawn and offhand death protection.
* `combat` checks PvP, charge, sweeps, shields, knockback, spears and a mace kill from both sides.
* `consume` checks containers, cleansing, hunger and chorus fruit cooldown.
* `effects` checks attribute refresh, milk and Oozing on death.
* `stats` checks mining, pickup and both experience command names.
* `chat` covers private messages, emotes, visibility and spam.
* `settings` checks hidden players, pausing and idle kicks. `admin` checks permission trees, operator feedback, bans and the whitelist. `remote` exercises the three remote services with a player online.

## Items and menus

* `survival` follows hand digging through to dirt pickup. `adventure` checks restrictions on digging and placement.
* `craft` makes a table in the inventory grid. `special-crafting` checks components and leftovers after shift clicks.
* `recipe` checks toasts, placement, ghost recipes and revocation. For a full comparison use the bot's `recipe-dump` option with an output file and `data/generated/data/minecraft/recipe` on each server. Diff the normalised entries. One smithing trim display is unreadable on both.
* `advancements` checks that saved progress cannot unlock a revoked recipe again.
* `smelt` checks ingots and experience. `brew` follows bottles from the stand to a drink, splash and cloud.
* `workstations` covers stonecutting, smithing, trims and weaving.
* `enchant` checks seeded offers, payment, anvil, mining and grindstone refunds. `enchant-effects` covers Soul Speed, Sweeping Edge, Breach and Riptide.
* `bundles` checks selection, nesting and equipment swaps across a restart.
* `loot` checks command rewards, simulated kills and seeded chest slots after restart.
* `maps` checks terrain patches, markers, zoom, locking and both compass targets.
* `signs` checks both faces, wax, book signing and lectern comparator levels.
* `fish` covers hooking a pig, breaking the line, loot, wear and the observer's hook link.
* `projectiles` covers Multishot, spectral arrows, Loyalty and rockets. `throw` covers snowballs, egg variants, experience bottles, pearls and wind charges.
* `utility` covers spawn eggs and naming. `brush` covers archaeology and decorated pots.

## Blocks and machines

* `bucket` covers waterlogging, obsidian, evaporation and Nether lava. `cauldron` adds powder snow, bottles and washing.
* `transform` checks tool wear, direction, obstruction, campfires and copper.
* `interact` checks cake, candles, pots, carving, ore, sponges and campfire cooking.
* `farm` takes wheat from hydrated soil to compost. `growth` checks fruit direction and berry harvests.
* `trees` covers single and square saplings and Nether fungi. `spread` checks grass and dripleaf tilt.
* `natural` covers seagrass, coral, amethyst and dripstone. `plants` checks support loss, drops and remaining water.
* `gravity` checks sand landings, torch drops and leaf decay.
* `fire` checks spread, rain and lava ignition. `storm` covers rods, conversions, snow, freezing and weather across dimensions.
* `redstone` exercises wire, clocks, pistons, TNT and dispenser actions. `piston-entities` separates predicted player launches from item movement.
* `crafter` checks slot masks, balancing, previews, signal and delivery.
* `shelves` checks targeted slots, comparators and record playback.
* `beacon` covers payment and conduit effects. `sculk` tests footsteps, sneaking, a horn and a catalyst.
* `sulphur-spring` checks gas and eruption lift.

## Entities and travel

* `mob` checks pig damage, drops and removal. `path` lures a cow round a wall.
* `spawning` distinguishes midnight, Peaceful and disabled spawning. `wildlife` checks bat roosting and rabbit offspring.
* `breed` checks love, cooldown and experience. `farm-animals` checks milk, stew, shearing, dye and wool regrowth.
* `companions` covers taming, armour and shoulders. `bees` checks delivery and smoke protection.
* `allay-sniffer` covers delivery, breeding, hatching and planting. `goat-fox` includes ramming, fetching, brushing and panda persistence.
* `aquatic` checks bucket contents, puffing, ink and playing dead. `sea-life` adds frogs, clutches, dolphin grace and nautilus riding. `guardian` checks beams, thorns and fatigue.
* `boat` checks paddling, ice, passengers, wobble and cargo. `minecart` checks powered rails, detection, hopper transfer and TNT.
* `ride` checks steering, falls and leads. `mounts` covers taming, jumping, packs, caravans and camel seats. `happy-ghast` covers harnessing and riding after restart.
* `villager` checks trading, employment and sleep. `village` checks unloaded claims and exploration maps. `villager-breed` checks food sharing and spare beds. `village-mobs` checks defenders, curing and trader departure.
* `illagers` covers captains, bottles and spells. `raid` resumes a wave after restart.
* `zombie` checks pursuit, experience and sunlight. `zombie-variants` checks inflicted effects, shearing and tridents. `hostiles` checks conversion, pickup and doors.
* `skeleton` checks archery both ways. `creeper` checks fuse interruption and blast. `spider` checks daylight, climbing and poison.
* `slime` checks splitting and size damage. `sulphur-cube` checks sliding and bucket persistence.
* `special-mobs` covers infestations, phantoms and linked hearts. `enderman` checks gaze, blocks and water escape.
* `trials` checks keys, vault refusal and breezes. `warden` checks emergence, anger and attack.
* `nether` checks a return trip. With seed 42 and structures off, vanilla and Glowberry arrive at (-7.5, 72, 4.5). `portal-entities` adds loose items and riders.
* `piglin` checks barter and shared anger. `ghast` checks sight and deflection. `strider` checks footing, temperature and breeding.
* `fortress` compares spawner and natural encounters. `wither` checks summoning and persistence. `shulkers` covers Levitation, drops and bottling breath.
* `decor` checks painting identity. `cushions` checks seats and frame hits. `armour-stands` checks dressing and drops. `displays` covers edits, clicks and passengers. `mannequin` checks poses, hits and persistence.
* `far-mobs` checks UUID uniqueness after a forced stop.

## Commands and extensions

* `locations` checks forced chunks, searches and spreads. `border` resumes a shrinking border.
* `execute` covers forks, score storage and dimension changes. `data` checks slots, edits and saved attributes.
* `tick` covers pacing, stopwatches and seeded draws. `scoreboard` checks teams, kills and private bars.
* `world-edit` covers strict fills, biomes and cross-dimension clones. `structure-blocks` checks editors, permissions, tests and jigsaws.
* `command-blocks` checks chains and carts. `functions` covers macros, recursion and saved schedules.
* `datapacks` checks reload and disable. `timber` checks selective felling, wear, ingredient tags and smelting.
