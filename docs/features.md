# What works

Glowberry targets Minecraft Java Edition 26.4 and is early. This page summarises what is implemented and where gaps remain.

## Survival and player mechanics

- **Accounts and chat.** Join with a Microsoft account (or offline), see other players and their skins, and chat.
- **Mining and crafting.** Digging, block drops, inventory and crafting table recipes, and the recipe book (unlocking and filling recipes as vanilla does).
- **Storage and smelting.** Chests and barrels hold items; furnaces, blast furnaces and smokers cook items.
- **Vitals and experience.** Health, hunger and suffocation work, including sand or gravel that lands on a player's or mob's eyes. Smelting, mining ores and killing mobs award experience.
- **Status effects.** Players and supported mobs save status effects in vanilla's format, including weaker effects queued beneath a stronger one. Operators can run `/effect give` and `/effect clear`. Golden apples, pufferfish, spider eyes, rotten flesh and suspicious stew apply their effects when eaten.
- **Enchanting, anvils and grindstones.** Enchanting tables count nearby bookshelves and roll offers from the player's saved enchantment seed. Anvils repair and combine gear and books, and rename items. Grindstones remove non-curse enchantments and return experience. Combat, mining and equipment use the effect components in the vanilla enchantment registry.
- **Spectators.** Click a player or mob to see through their eyes, sneak to leave, or use `/spectate` and the client's teleport menu. The view follows its target into other dimensions. Containers and workstations open read-only. One with unrolled loot stays shut.
- **Held items.** Goat horns carry about 200 blocks, spyglasses count towards their statistic, knowledge books unlock recipes and debug sticks change block states for operators in creative.

## World generation

### Overworld terrain and features

The terrain probes compare biomes, terrain shape, aquifers, ore veins, surface layers, badlands pillars and icebergs against vanilla. Glowberry generates caves, canyons, ores, trees, flowers, plants, lush and dripstone caves, lakes, springs, snow, kelp, coral, geodes, sculk, dungeons, buried fossils, floating icebergs in frozen oceans and ice spikes.

Finished overworld worlds still have block-state differences when both servers decorate the same area in the same order. `cargo xtask worlddiff --exact-order` compares a patch of Glowberry's world with vanilla's using the same decoration order ([how](worlddiff.md)).

- Dungeon chests roll their loot when first opened or broken. Spawners show their mob in the cage and spawn it with vanilla's delays, range and nearby cap for the mobs Glowberry supports. Custom light limits and odd settings from maps work as they do in vanilla.
- Generated bee nests keep their bees.
- After features and lighting, new normal chunks receive their original farm animals, including biome variants, sheep colours and occasional babies. Superflat worlds skip this step, as vanilla does.

### World types

New worlds can be normal, amplified, large biomes, single biome, superflat, flat in all dimensions or the debug world ([how to choose](running.md#world-types)). The spawn point, structures, `/locate` and maps follow the type.

- **Superflat.** Every shipped preset works through `generator-settings`, with its layers, biome, features, lakes and structure sets. The Void has its stone platform.
- **Debug world.** It shows every block state and one of each entity. Entities Glowberry doesn't support yet stay in the save but can't be seen.
- **Bonus chest.** `--bonusChest` places the chest and its torches in the spawn chunk. Glowberry keeps it a block away from the chunk's edge, where vanilla doesn't.

### Overworld structures

Set `GLOWBERRY_GENERATE_STRUCTURES=false` (or `generate-structures=false`) for a world without structures. Structure comparisons track remaining block-state differences.

- **Single-piece and template structures.** Igloos (with basements), swamp huts, buried treasure, desert pyramids, jungle temples, shipwrecks (at sea and beached), ocean ruins (cold and warm, alone or in clusters) and ruined portals (on the surface, on the sea floor, sunk in sand or buried) use vanilla's placement and chest loot seeding.
- **Jigsaw structures.** Villages (including abandoned; pieces shape terrain and streets follow the generated ground), pillager outposts, trail ruins (with seeded archaeology loot in suspicious gravel), ancient cities, trial chambers and all 18 abandoned camp variants (tents, loot and surrounding vegetation).
- **Large procedural structures.** Strongholds (in rings with libraries, seeded chests and a silverfish spawner in every portal room), mineshafts (overworld and badlands, timber bridges, rails, cave spider spawners and seeded chest minecarts), ocean monuments (flooded rooms, sponge chambers, gold vault and saved elder guardians) and woodland mansions (branching corridors, hidden rooms, loot chests and cobblestone foundations).
- **Trial chambers in play.** Trial spawners start when a player comes into view, add mobs for each extra player and pay out once per player. An ominous bottle turns a trial ominous, with better gear, harder mobs and items falling from above. Each player can open each vault once with the right key. Trials and vaults carry on after a restart.
- **Structure mobs.** Village villagers come alive with the chunk. A structure's witch, cat, zombie villager and drowned are saved for when Glowberry supports those mobs, and hostile ones stay away on peaceful.

### Blocks, fluids and physics

- **Fluids and bubble columns.** Water and lava flow in all three dimensions, fall and mix into stone, cobblestone or obsidian. The `water_source_conversion` and `lava_source_conversion` game rules control whether two sources can form another. Water can fill waterloggable blocks. Pending fluid ticks keep their remaining delays across saves. New springs start flowing once their chunk ticks. Magma and soul sand turn water sources into bubble columns, including in newly generated terrain. Currents in water and lava carry items, experience orbs, mobs, armour stands, players, boats, minecarts, projectiles and primed TNT, so item streams, mob farms and bubble lifts work. Fish and other swimmers hold their place. Water puts out burning entities and lava burns them.
- **Buckets.** Collect water and lava sources (including bubble columns), drain waterlogged blocks, pick up powder snow and place their contents. Use a water bucket to catch a fish, axolotl or tadpole. Empty the bucket by hand or with a dispenser to release the animal with its name, health and appearance intact. In the Nether the water evaporates and the animal lands in air.
- **Cauldrons.** Accept water, lava and powder snow buckets. Bottles draw and return one water level, and washing dyed leather, banners and shulker boxes uses a water level. Rain, snow and pointed dripstone fill cauldrons. Pointed dripstone also dries mud above it into clay in the overworld.
- **Plant and fixture support.** Crops and attached faces update at once when their support goes. Sugar cane, cactus, bamboo stalks and kelp collapse one segment per tick. Blocks use their normal loot tables, and water remains where a waterlogged plant or kelp segment breaks.
- **Gravity and leaf decay.** Sand, gravel, anvils and other gravity blocks fall after a support check. Concrete powder hardens in water, unsupported hanging spikes detach, and anvils can injure mobs and players and chip on impact. Natural leaves recalculate their distance from logs and decay with normal drops on random ticks; player-placed leaves are persistent.
- **Ice blocks.** In the overworld and End, mining ice without Silk Touch leaves a water source if the block below stops movement or is water, lava or a bubble column. Brittle ice cracks underfoot, while strays and frostbite cross it safely. Icicles can grow from packed ice and drop when their support breaks or their tips warm up. Ice crystals break when their support goes and leave any water they held.
- **Sulphur springs.** Potent sulphur under one to four blocks of water gives off a gas that turns the stomach of anyone with their head just above the surface. With magma beneath, it erupts every 14 to 60 seconds, depending on the depth and the place, and throws players, mobs, items and boats up to 24 blocks high. Over lava it never stops. A block in the way cuts the water short.

## Dimensions

### The Nether

Light an obsidian frame (from 2x3 up to 21 a side) with flint and steel or a fire charge to open a nether portal. Breaking the frame puts it out. Standing in a portal takes you to the Nether after vanilla's delay (at once in creative) at an eighth of your coordinates. You come out of the nearest portal within 16 blocks there or 128 in the overworld; if none exists, a new one is built on the nearest ground with room or on its own obsidian platform.

- **Generation.** Nether wastes, crimson and warped forests, soul sand valleys and basalt deltas with caves, lava, glowstone, fungi, vines, basalt columns and ores, plus fortresses, bastion remnants, Nether fossils and ruined portals. Patches compared so far match vanilla block for block, with and without structures ([numbers](worlddiff.md#the-nether)).
- **Spawns.** Fortress blaze spawners run, and blazes, zombified piglins, wither skeletons, skeletons and magma cubes spawn naturally inside fortress pieces. Outside, piglins, zombified piglins, hoglins and magma cubes spawn by biome. Bastion piglins, brutes and hoglins are live, including those already saved in existing chunks.
- **Fluids.** On flat ground, lava spreads seven blocks at ten ticks per step in the Nether. In the overworld and End it spreads three blocks at 30 ticks per step. Water poured onto blocks or into slabs evaporates in the Nether. Cauldrons still hold water, and water placed by commands still flows. Wet sponges dry on placement. Breaking or melting ice leaves no water. See the [fluid probe](../tools/fluid-probe/README.md#dimension-rules).
- **Current limits.** Only players travel through portals.
- **Lifecycle.** The Nether takes memory only while someone is in it: it opens with the first traveller and closes half a minute after the last one leaves.

### The End

Fill all twelve inward-facing frames of a stronghold portal with eyes of ender to open it. Throw an eye in the overworld to see which way to go: it flies towards the nearest stronghold in a normal world with structures enabled, then drops or shatters.

Stepping into the portal takes you to the obsidian arrival platform in the End. Like the Nether, the End opens on demand.

- **The dragon.** It waits over the central island on your first visit, with its bar and music for everyone within 192 blocks. It circles, charges, spits fireballs that leave harmful breath behind, and lands on the fountain to breathe at whoever is near. Its wings throw you, its head bites and it flies through most blocks while `mob_griefing` is on. Its head takes full damage and the rest of it about a quarter. Arrows do nothing to it while it sits.
- **Crystals.** Each of the ten obsidian spikes has one, two of them behind iron bars. The dragon heals from the nearest. A hit with a weapon or a wither skull sets one off. A blaze shot stops harmlessly and a ghast blast destroys it without a second explosion. Breaking the one feeding the dragon hurts it.
- **Its death.** The dragon burns away over ten seconds and drops 12,000 points of experience for the first fight. Later dragons and extra summoned dragons drop 500. The exit opens, an egg appears on it once per world and one of twenty gateways opens round the island. The exit takes you to your respawn point, after the credits the first time.
- **Another round.** Put an End crystal on each side of the open exit to bring the dragon back and rebuild the spikes. Crystals go on obsidian and bedrock, by hand only, as in vanilla.
- **Gateways.** Players, mobs, items, pearls, boats and whoever rides them can go out to the islands and back. The first trip through a gateway finds an island a thousand blocks out, or makes a small one, without holding up the game.
- **Leaving.** The fight waits while nobody is there. It carries on after a restart, even halfway through a death or a respawn, and moves both ways between Glowberry and vanilla.

Use a glass bottle near a cloud left by the dragon to collect dragon's breath. Each bottle takes half a block off its radius. In Creative you keep the empty bottle too.

Shulkers from cities, spawn eggs or `/summon` cling to floors, walls and ceilings. You can stand on a shell, and its opening lid can push you. A closed shell stops arrows. Shoot down its homing bullets or block them with a shield to avoid Levitation. A bullet that hits an open shulker can leave a second one behind when it teleports. Shulkers survive Peaceful, but their bullets disappear.

Beyond the void ring are the outer islands, chorus plants and return gateways. Use `/locate structure minecraft:end_city` to find a city in the End highlands or midlands. Shulkers guard its towers and treasure. Some cities have a ship with a dragon head on the bow, healing potions and an elytra in an item frame. Enter a city or its ship to earn The City at the End of the Game.

Previously saved void chunks stay void. Players who logged out in the End return to their saved coordinates. You may need to bridge from the arrival platform to new terrain. If the centre is empty, the exit fountain can appear at y 1. If an older Glowberry already opened the exit, the fight counts as won. Four crystals can summon another dragon, but it will not drop the first egg.

## Mobs and entities

Farm animals, villagers, cod, salmon, tropical fish, pufferfish, squid, glow squid, axolotls, tadpoles, zombies, frostbite, creepers, skeletons, strays, spiders, cave spiders, slimes, sulphur cubes, endermen, ender dragons, shulkers, shulker bullets, piglins, piglin brutes, zombified piglins, hoglins, zoglins, arrows, ice balls, End crystals, item frames, paintings, cushions, armour stands, displays, interactions, markers, falling blocks, dropped items and experience orbs load and save in each dimension's vanilla entity regions. Unsupported entities and passenger trees stay untouched in the world files for vanilla to load again.

Operators can use `/kill @e[type=pig]` to kill loaded pigs or `/kill @e[type=item]` to clear dropped items. **`/kill @e` includes players across all open dimensions.** Add a distance such as `distance=..16` to stay within 16 blocks in the current dimension. With `mob_drops` on, mobs drop their usual loot and can drop experience if a player hit them recently. Unsupported entities and passenger trees are outside the simulation and `/kill` leaves them alone.

Use `/kill @e[type=#minecraft:undead]` for a type tag or `/kill @e[type=!player,type=!item]` to spare players and dropped items. The `name` filter uses the server's English names, such as `/kill @e[name="Primed TNT"]`. A dropped item's entity name takes precedence over the stack's `item_name`. Potions and tipped arrows take their names from their contents. An anvil rename does not change this filter.

Every selector argument in vanilla works. `dx`, `dy` and `dz` pick what touches a box, such as `@e[x=0,y=64,z=0,dx=9,dy=4,dz=9]`, and `nbt` compares saved data, such as `@e[nbt={Tags:["door"]}]` or `@a[nbt=!{SelectedItem:{}}]`. A box or a `distance` limit only looks at the chunks it covers, and `nbt` is read last. `predicate` finds none, as predicates in data packs aren't read yet.

### Cushions, paintings and item frames

Lay a cushion of any colour on whatever you can point at from above, then right-click it to sit down and sneak to get up. Mobs only sit on one if a command puts them there. It breaks when it loses its support, when fire or lava reaches it and when anything hits it, and leaves its item behind. Paintings and frames hang as in vanilla, take their name and data from their item and lose their support the same way.

Arrows, tridents, thrown items, fireballs and wind charges knock all three down. The first hit on a full frame only takes the item out. Players get the blame for what they shoot. A mob's shot does nothing to a painting, a cushion or an empty frame while `mob_griefing` is off. `Fixed` and `Invulnerable` work as they do in vanilla.

A comparator with a block behind it and a frame on that block's far side reads how far the frame's item is turned, from 1 to 8.

### Armour stands

Place a stand by hand or from a dispenser, then click it to put on, swap or take off armour and held items. A stand's height, arms, base plate, pose, name and locked slots all come from vanilla's NBT with `/summon armor_stand`, and `Marker` stands take no space. Two quick hits break one and drop it with everything it wears. Stands fall, float, ride and are pushed by pistons and water as in vanilla, and worn enchantments still work. Saves load both ways with vanilla.

### Displays, interactions and markers

`/summon` takes every field vanilla has for `block_display`, `item_display`, `text_display`, `interaction` and `marker`. That covers both forms of `transformation`, interpolation, brightness, billboards and text styling. Names, scores and command storage in a text display's `text` are filled in when it appears or is edited.

Change one with `/data merge entity` or `/data remove entity` and it animates on screen as in vanilla. An interaction remembers who last hit it and who last used it, for `execute on attacker` and `execute on target`. Markers stay on the server, where selectors and functions can find them.

They can ride other entities, carry riders of their own and be moved by `/tp`. One at rest does no work of its own. Saves load both ways with vanilla. Text can read the data of an entity, a block or a storage with `nbt`, in text displays, chat, titles, names, signs and books.

### Mannequins

`/summon mannequin` makes a body that looks like a player and does nothing of its own accord. Give it a `profile` (a name, a UUID or whole textures), a `pose`, a `main_hand`, `hidden_layers`, a `description` under its name, and any equipment, attributes or effects. It falls, floats, burns, is pushed and dies as a player's body would, or stays put with `immovable:1b`. Change it with `/data`, `/item`, `/attribute`, `/tp` and `/rotate`. One at rest only looks for others to push. Saves load both ways with vanilla.

The server never looks a profile up. Clients fetch the skin for a name or a UUID themselves, as they do with vanilla.

### Natural spawning

Farm animals, zombies, frostbite, creepers, skeletons, strays, spiders, cave spiders, slimes and endermen spawn during play using the loaded biome's weighted packs, mob caps and overworld placement rules. Farm animals get a pass every 400 game ticks. The [four water categories](../tools/spawn-probe/README.md#aquatic-mobs) run every tick, even on Peaceful. Fish count towards water ambient, squid towards water creatures and glow squid towards underground water creatures. Axolotls have their own cap. Peaceful and `/gamerule spawn_monsters false` stop natural hostile spawns, and `/gamerule spawn_mobs false` turns off the whole pass. The Nether runs the same passes with its own light rules across its wastes, valleys and deltas for the mobs Glowberry has. See the [mob probe](../tools/mob-probe/README.md#natural-spawning) for observed spawn rates and remaining differences.

### Supported mobs

- **Fish.** Cod, salmon and tropical fish swim in schools and scatter when a player approaches. Salmon come in three sizes and tropical fish keep their colours and pattern. Pufferfish inflate near threats and poison on contact.
- **Squid and glow squid.** Both release ink and swim away when hurt. Glow squid go dark for five seconds.
- **Axolotls and tadpoles.** Axolotls hunt underwater, play dead to recover and walk back towards water on land. Help one kill its prey to gain Regeneration and clear Mining Fatigue. A bucket of tropical fish tempts and breeds axolotls. Tadpoles swim, can be bucketed and grow into the frog of the biome they are in.
- **Frogs.** They hop between lily pads and dripleaves, catch small slimes and magma cubes with their tongue and turn a magma cube into the froglight of their own colour. Feed two a slimeball and one lays frogspawn on still water.
- **Mules and undead horses.** Use a matching spawn egg on an adult mule, skeleton horse or zombie horse to get a foal. Zombie horses burn in daylight unless they wear horse armour.
- **Turtles.** Feed two seagrass and one carries its eggs back to its home beach to bury them. Eggs crack at random and hatch mostly before dawn, and break under feet and falls. Hatchlings leave a scute when they grow up.
- **Dolphins.** They leap, play with dropped items, dry out on land and swim alongside a player, granting five seconds of Dolphin's Grace at a time. Feed one raw fish and it leads you to the nearest ocean ruin or shipwreck.
- **Nautiluses.** Tame one with pufferfish, then saddle and ride it. Jump to dash. The rider keeps their breath, and nautilus armour protects the mount. Zombie nautiluses can be tamed and ridden too. Interacting with either kind stops it despawning, even with an empty hand.
- **Farm animals.** `/summon pig`, `/summon cow`, `/summon sheep` and `/summon chicken` accept vanilla coordinates and optional SNBT, such as `/summon sheep ~ ~ ~ {Color:14b}`. Chickens lay eggs and sheep can be sheared. Feed two adults of the same species to breed them and earn experience; babies follow adults and grow faster when fed. Farm animals plan ground routes around walls, jump up a block and pass through open doors.
- **Villagers.** `/summon villager`, and village villagers come alive with their chunk. Offers follow profession and level, prices shift with demand and gossip, and trading levels them up. Unemployed villagers claim a free job site within 48 blocks. They follow vanilla's daily schedule (work and restock, gather at a bell, sleep in a claimed bed at night), open wooden doors and run from zombies. They pick up and share food, and two adults with enough food breed if they can reach a spare bed. Babies grow up after 20 minutes and refuse trades until then.
- **Raids.** Drink an ominous bottle and walk into a village. Bad Omen turns to Raid Omen and half a minute later the raid begins, with vanilla's waves, captains, ravager riders, horn and bossbar. Raiders march on the village, tour its beds and open doors. A stronger omen adds a wave and better weapons. Villagers ring the bell and hide, witches heal other raiders and a resonating bell highlights nearby raiders. Win to become Hero of the Village and get cheaper trades and gifts. Lose the last claimed bed, bell or job site and the raiders celebrate. A raid carries on after a restart.
- **Zombies.** `/summon zombie` (or `{IsBaby:1b}` for a faster, smaller zombie). Pursue survival and adventure players, deal melee damage based on difficulty and armour, burn in daylight unless wearing a helmet, and disappear on peaceful. Drop rotten flesh and can drop iron, carrots or potatoes on a player kill.
- **Frostbite.** Spawn in cold biomes, throw held ice balls and inflict Freezing with melee hits. Players can throw ice balls too. Zombies convert to frostbite in powder snow, and frostbite turn back into zombies after submersion.
- **Creepers.** `/summon creeper` (or `{powered:1b}` for a charged creeper). Swell within three blocks of their target and defuse beyond seven blocks or out of sight. Flint and steel and fire charges ignite the fuse. Blasts damage and push entities based on distance and cover; `mob_griefing` controls block breaking and `mob_explosion_drop_decay` controls drop survival. Drop gunpowder and award experience on player kills before detonation.
- **Skeletons and strays.** `/summon skeleton`, `/summon stray` and `/summon arrow` (with vanilla arrow NBT). Approach, strafe and shoot, burn in daylight and drop bones, arrows and sometimes their bow. Stray arrows inflict Slowness. Players can draw and release bows, use Infinity with ordinary arrows and retrieve eligible arrows from blocks.
- **Slimes.** Slimes spawn in slime chunks below y 40, including on superflat worlds. In swamps and mangrove swamps they also spawn near the surface according to the moon phase and light level. Larger slimes hurt players on contact and split when killed. The smallest are harmless and can drop slimeballs.
- **Sulphur cubes.** They hop about in sulphur caves and swallow a block you hand them or leave on the ground. The block decides how they roll, bounce and float when hit or walked into. Wool bounces, ice slides and freezes water, magma burns whoever touches it, soul sand is hard to budge and honeycomb sticks where it lands. TNT inside goes off if lit, powered or caught in a blast. Shears or a dispenser get the block back, a bucket carries the cube with its block inside, and a big one splits into two babies when killed. Active sulphur springs are still to come.
- **Spiders and cave spiders.** `/summon spider` hunts in the dark, bites back in daylight once hit, sometimes gives up in bright light, climbs walls, leaps from two to four blocks away, cannot be poisoned and drops string (plus spider eyes on a player kill). `/summon cave_spider` poisons on Normal and Hard, spawns from dungeon and mineshaft spawners, and spawns naturally in sulfur caves. Spider jockeys are still to come.
- **Endermen.** `/summon enderman`. Look at its head without a carved pumpkin and it turns on you, holds still while watched within 16 blocks, teleports away from a close stare or towards an unreachable player, dodges arrows and fireballs, teleports after most hurts, takes damage in water and rain, and gives up in bright daylight under open sky. With `mob_griefing` on it picks up and places blocks in `enderman_holdable`; carrying a block stops despawning and drops the block with its ender pearl. Spawns in the overworld's dark, in Nether wastes, soul sand valleys and warped forests, and on suitable blocks in the End.
- **Fortress mobs.** `/summon blaze` hovers, charges and shoots small fireballs that set fires, takes damage from water and drops blaze rods and experience. `/summon wither_skeleton` inflicts Wither on melee hits. `/summon magma_cube` hops, bites, splits into smaller cubes when killed and drops magma cream.
- **Breezes.** `/summon breeze`, or fight them in trial chambers. Leaps around its target, slides where the ceiling is low and shoots wind charges that throw players about and work buttons, levers and doors. Other projectiles bounce off it. Drops breeze rods.
- **Wardens.** Stepping on a natural sculk shrieker, or making a noise near a sensor beside it, warns everybody nearby and brings Darkness. The fourth warning calls a warden. It follows vibrations and scents, blames whoever made them, roars, hits through shields and sends sonic booms through walls and armour. Leave it alone for a minute and it digs back down. Shriekers that players place only shriek. The `spawn_wardens` rule turns wardens off.
- **Sculk catalysts.** Anything that dies within eight blocks makes the nearest catalyst bloom. It takes the experience and spreads sculk and veins from where the death happened. Sensors and shriekers grow on sculk away from the catalyst, and those shriekers only shriek. Mine sculk to get experience back, or use Silk Touch to keep the block.
- **Allays.** Hand one an item and it follows you, brings back more of the same from up to 32 blocks away and throws it to you. Play a note block nearby and it delivers there for the next 30 seconds instead. Take the item back with an empty hand and it forgets you. It dances to a jukebox within 10 blocks, and an amethyst shard then makes a second allay, with a five minute rest for both. It heals by itself, can't be hurt by the player it likes and drops everything it carries when it dies. Those locked up at pillager outposts and in woodland mansions are alive too.
- **Sniffers.** Brush an egg out of suspicious sand in a warm ocean ruin and put it down. It cracks twice and hatches after about 20 minutes, or half that on moss. The young one takes two days to grow up. Adults scent and sniff about, walk to a patch of dirt, grass, moss or mud and dig up torchflower seeds or a pitcher pod, then leave the ground alone for eight minutes. They remember the last places they dug. Feed two of them torchflower seeds and they drop another egg.
- **Goats.** They live on snowy slopes and frozen or jagged peaks. Now and then one lowers its head and charges a player or animal four to seven blocks away, hard enough to send you flying. Stand in front of stone, a log, packed ice or most ores and it loses a horn you can pick up and blow. One in fifty screams, rams far more often and drops the louder horns. They leap up to five blocks, shrug off ten blocks of a fall, give milk and breed with wheat.
- **Foxes.** Red ones live in taigas and dappled forests, white ones where it snows. By day they look for shade and sleep. At night they creep up on chickens and rabbits, wiggle and pounce, and now and then end up head first in the snow. They run down fish and young turtles, carry off whatever lies on the ground, eat what they can and help themselves to sweet and glow berries. They run from players who don't sneak, wolves and polar bears. Breed two with berries and the cub trusts you and bites whoever hurts you.
- **Armadillos.** They live in savannas and badlands. One rolls up when a player sprints or rides near it, when the undead come close or when something hits it, and its shell takes most of the blow. It peeks out now and then and unrolls once the danger has gone. Sneak or walk up to one with a brush to take a scute, or let a dispenser do it, and it sheds one by itself every five to ten minutes. Spiders keep away from them. Breed two with spider eyes.
- **Pandas.** They live in jungles, mostly bamboo ones. Each has two genes, and brown and weak only show if it has both. Lazy ones lie on their backs, playful ones and cubs roll about, worried ones hide from storms and strangers, and aggressive ones keep biting and join in each other's fights. Pandas sit down to eat bamboo and cake. A cub's sneeze can leave a slimeball and makes the grown ones jump. Breed two with bamboo, but only where some grows within eight blocks.
- **Polar bears.** They roam snowy plains, ice spikes and frozen oceans and leave you alone until you hit one or come within ten blocks while there is a cub about. A bear rears up to warn you before it strikes. Hit a cub and the grown ones come for you. They hunt foxes, swim well and can't freeze.
- **Happy ghasts.** Barter with piglins or search Nether fossils for a dried ghast, or craft one, then put it in water. A ghastling hatches after about 20 minutes and follows players and friendly animals. Snowballs help it grow up. Put a harness of any colour on the grown one and up to four players can ride it. The first one steers and it stops while anybody stands on top. It heals slowly, and faster in rain or cloud. Use a lead to hang mobs and boats from it. Horses, camels, sniffers and boats hang level by four ropes.
- **Ghasts.** `/summon ghast`. Its face changes while charging a shot in sight of a player. Hit the large fireball to send it back; a returned shot kills the ghast and can earn the Tears music disc along with its normal drops and experience. Explosions damage entities and break and ignite blocks when `mob_griefing` is on. Spawns in Nether wastes, soul sand valleys and basalt deltas.
- **Striders.** `/summon strider`. Walks on lava, shivers and slows on land, follows and breeds with warped fungus, and adults can be saddled (dropping the saddle on death). Spawns in open lava columns across the Nether. Player riding and natural strider jockeys still need passenger support.
- **Rivers.** Land mobs walk round water when the detour is short and wade or swim when it isn't. Nearly all keep out of lava. Cows, villagers, creepers and most others float, while zombies, skeletons and golems sink and walk along the bed.
- **Footsteps.** You can hear mobs and other players walk, swim, splash and land. Each step sounds like the block underfoot, or like the animal: a horse gallops, a spider skitters and a sheep barely makes a sound.
- **Piglins, brutes, zombified piglins, hoglins and zoglins.** Piglins attack players without gold armour; opening a chest in sight or mining gold nearby can anger them through gold armour. Adults admire a given or dropped gold ingot and throw back a reward from the vanilla barter table. Brutes wield golden axes and return to their posts. Hit one piglin and the others nearby join in, even from behind a wall. They hunt hoglins together, dance over a kill and run when the herd outnumbers them. Zombified piglins start neutral, alert neighbours when attacked and drop rotten flesh, gold nuggets or gold ingots. Hoglins toss targets into the air, avoid warped fungus and breed with crimson fungus. After 301 ticks in the overworld, hoglins turn into zoglins and piglins and brutes turn into zombified piglins.

## Redstone

Redstone runs in vanilla's order, tick for tick. The [redstone probe](../tools/redstone-probe/README.md) records vanilla's block changes in order and Glowberry has to reproduce them exactly, so clocks and piston timings behave as they do in vanilla. `cargo xtask redstone-bench` times heavy circuits on both servers.

- **Power and logic.** Wire, torches, repeaters, comparators, levers, buttons, pressure plates, tripwire, daylight detectors, lamps, redstone blocks, target blocks, note blocks and trapped chests carry and switch power. Copper bulbs toggle and bells ring on a rising edge, including a pulse from a lightning rod.
- **Pistons and observers.** Pistons and sticky pistons push up to 12 blocks with slime, honey and quasi-connectivity. Moving blocks push nearby entities. Slime launches them, including primed TNT and falling blocks. Honey carries grounded entities sideways. A shulker box broken by a piston keeps its contents. Observers watch for changes.
- **Rails, doors and TNT.** Powered and activator rails light along their line, and rail junctions switch with power. Detector rails recheck occupied tracks every 20 ticks. Comparators read container carts and command carts through the rail. Doors, trapdoors and fence gates open when powered. Powered TNT primes, falls and explodes.
- **Command blocks and command minecarts.** Impulse, chain and repeating blocks run in vanilla's order, with conditions, success counts, comparators, output and the `command_blocks_work`, `command_block_output` and `max_command_sequence_length` rules. Operators in creative can place, edit and copy them. Nobody else can see a command, even with pick block, a cart in view or a copied block in someone else's hand. The time in a block's last output is UTC.
- **Containers and comparators.** Dispensers shoot arrows, prime TNT, place and dress armour stands and throw other items out. Droppers pass items into the container they face and keep the item if it will not fit. Hoppers and droppers work with brewing stands, composters, crafters, decorated pots, chiselled bookshelves, jukeboxes, shelves and container minecarts. Hoppers move items between containers, collect dropped stacks and lock when powered. Comparators read chests, barrels, hoppers, furnaces, dispensers, droppers, shulker boxes, cakes, composters and cauldrons.

Current redstone limits:

- A player reporting a half step after the server has finished a lift or honey drag can receive a position correction. Other players do not hear footsteps during the drag.
- A daylight detector follows vanilla through the day and in settled rain and thunder, but can step a few ticks apart while weather fades in or out.

## Tick control and other commands

- **`/tick`.** Set the rate from 1 to 10,000 ticks a second, freeze the world, step it or sprint. In a frozen world blocks, fluids, mobs, items, clocks and weather stand still. Players carry on, with whatever they ride and everything else aboard. They can still dig, eat, load chunks, take a portal and sleep through the night. A restart returns to 20 ticks a second.
- **Empty servers.** A minute after the last player leaves, the server saves and stands still until somebody joins. It still answers server lists, the console and RCON, and uses next to no processor time.
- **`/setidletimeout`.** Disconnects players who do nothing for that many minutes.
- **`/stopwatch`.** Named timers that follow the real clock whatever the tick rate. They pause while the server is down.
- **`/random`.** Rolls and named sequences give vanilla's numbers for the same world seed, before and after a restart. Trades and loot share the sequences.
- **`/transfer`.** Sends players to another server. `accepts-transfers` lets them in at the other end.
- **`/dialog`.** Shows a registered or inline dialog, or clears one. Inline dialogs support nested dialogs, multiline inputs, custom payloads and item components understood by the item codec. Nested stacks and text go through the same checks as the outer item. Partial block component predicates are limited to `custom_data`. The server checks custom button replies and discards them.
- **`/posteffect`.** Adds, removes, clears or lists a player’s post effects. Their order survives death, dimension changes and reconnects.
- **Registry entries from data packs.** Add or replace damage types, enchantments, animal variants and sounds, paintings, banner patterns, armour trims, instruments, jukebox songs, chat types and dialogs. A missing pack's entries stay in saved items, mobs and paintings so they can work again when it returns.
- **`/reload` and `/datapack`.** Edit a pack's tags, recipes, advancements, functions, loot tables, predicates or item modifiers and load them without a restart. Players see new recipes and tags at once, and the world keeps running meanwhile. `/datapack` turns packs on and off, orders them, lists them and starts a new one. A broken pack leaves everything as it was and the message says what is wrong. Changes to registry entries take effect on restart. Packs cannot change world generation yet. The [design notes](extensibility.md#data-packs) list the differences from vanilla.
- **Trades from data packs.** Add or replace offers for each villager profession and level or for wandering traders. Restart to change trade and set files. Edit a trade tag and use `/reload` to change the choices for future rolls. Merchants keep offers they already have.
- **Loot from data packs.** A pack can replace or add loot tables for blocks, mobs, chests, fishing, archaeology, gifts, bartering, trials and advancement rewards. Its predicates work in `execute if predicate`, in selectors and in other files. `/item modify` and `/item replace ... from` take its item modifiers. A chest uses the table in force when it is first opened. A mob can name a table of its own with `DeathLootTable`. A pack that asks for millions of items is cut short so the world keeps ticking.
- **`/version`.** Shows the Minecraft release the server speaks.
- **`/debug` and `/perf`.** At level 3, `/debug start` and `/debug stop` time ticks and `/debug function` traces commands in a function or tag. At level 4, `/perf start` runs for ten seconds or until `/perf stop`. Both profilers write a text report in `debug/` with ticks per second, mean and longest tick work, players, entities and loaded and pending chunks. Function traces stop writing at 4 MiB.
- **Debug subscriptions.** Operators at levels 1 to 4 can subscribe to neighbour updates, game events and the client's tick chart. Busy dimensions keep up to 4096 events per tick and skip events for congested clients. Each sample splits the time between ticks into game work, handling events and waiting.
- **Not there yet.** World debug overlays other than neighbour updates and game events. `/jfr` records the Java runtime, which Glowberry doesn't have.

## World editing commands

- **`/setblock`, `/fill` and `/clone`.** Every mode and filter, including `strict`, tags with properties and NBT, block entity data, pending ticks and clones to, from and within other dimensions. Neighbours update in vanilla's order. The `max_block_modifications` rule sets the limit.
- **`/fillbiome`.** Paints biomes block by block with an optional filter. Players see the new colours at once.
- **`/place`.** Puts down a feature, a jigsaw pool, a structure or a template from the world, enabled packs or the game, turned, mirrored, worn by an integrity and seed, or `strict`.
- **Structure blocks.** Save, load, corner and data modes with every field of the editor, size detection, redstone and the messages vanilla gives. Operators in creative can use them. Structures are saved in the world's `generated` folder in vanilla's format, so vanilla can load what Glowberry saved and the other way round. One can hold up to 1,048,576 blocks and 4,096 entities. Links inside the folder aren't followed.
- **Jigsaw blocks.** All twelve orientations, the editor and generating with a depth and "keep jigsaws".
- **Test blocks.** Operators in creative can place and edit start, log, fail and accept blocks. They keep their messages and power through a restart. Log blocks write to the server log when power arrives.
- **Test instance blocks.** Operators in creative can place, copy and edit them, inspect the built-in test, save a structure and reset it with a rotation. Each side is limited to 48 blocks. Export saves the structure locally and reports that exporting is disabled.
- **Game tests.** Creative operators can run a test from the editor or use `/test` to create, run, repeat, verify, reset, clear or stop tests. The built-in test is `minecraft:always_pass`. Block tests power their start blocks and keep them on until a reset or clear, then watch the accept and fail blocks. Tests whose boxes overlap are refused. Results go to chat and the instance block. `/test pos` highlights a block and gives its relative coordinates. A stop leaves the setup and its status in place, as does a restart.
- **Game test limits.** One batch at a time with up to 100 instances, 125,000 blocks including barriers, 16 MiB of saved structure data across the copies and 512 accept or fail inputs per instance. A batch ends after 400 results or 24,000 game ticks, including runs requested with a count of zero. Searches use loaded chunks within 200 blocks. A run can wait up to 1,200 server ticks for files and chunks. Leaving or losing builder access cancels the run.
- **Debug queries.** Operators in creative can inspect entity and block entity data in loaded chunks. Both query types share a limit of 10 per second with a burst of 20. Replies over 1 MiB are dropped.
- **Unloaded chunks.** Once the corners are loaded, an edit can bring in up to 512 missing chunks across all its boxes. Overlapping chunks count once. Glowberry holds the whole area until it has checked every chunk, so a read failure or an edit over the limit leaves the blocks untouched. The cap bounds the extra chunks held in memory while the game keeps ticking. Vanilla pauses its tick and can fill a strip across 545 chunks. On Glowberry, load more of the strip first.
- **Features.** `/place feature` takes a registered name, including `desert_well` and `bonus_chest`. Vanilla also accepts inline definitions such as `{type:void_start_platform}`. Glowberry refuses them because its world generation loader assumes validated data. A command would need to check each feature’s fields, references and nested placement counts before handing it to that loader.
- **Structures.** Operators can place structures and generate jigsaws in any dimension. `/place`, structure blocks and tests read templates from enabled packs. World files take priority. Packs containing any template in the `minecraft` namespace are refused to protect world generation.
- **Saved structures.** Reading or writing a file takes a tick or more, where vanilla stops until the disk is done. A structure holds up to 1,048,576 blocks and its file up to 64 MiB once unpacked. One saved by an older Minecraft version isn't upgraded, so blocks renamed since then come out as air. Size detection only finds corners in loaded chunks. A structure that only redstone saved lives in memory, as in vanilla, but at most about 2 MiB of them are kept.

## Data and item commands

- **`/data`.** Read, merge, edit and remove the saved data of any block, entity or command storage, with vanilla's paths, scales, limits and error messages. `modify` takes `from`, `string`, `value` and `compute` sources. Players nearby see an entity or block change at once. Bad values are dropped without losing what is beside them, and nobody can edit a player.
- **Command storage.** Kept in vanilla's files and shared by `/data`, `/execute if|store`, macros and text.
- **`/clear`.** Counts or takes items by name, tag or components from every slot a player has, including the cursor and the crafting grid.
- **`/item replace`, `fill` and `override`.** Put a stack in any named slot of a block, player or entity, or copy one from another. Armour, saddles and other special slots refuse what doesn't fit.
- **`/item modify`.** Apply an item modifier to a stack or to the copy made by `from`. A `compute` source accepts a number provider by id.

## Entity commands

- **`/attribute`.** Read any attribute, set or reset its base and add, remove or read modifiers, on players, mobs and armour stands. Saved changes last through a restart, a death (bases only, as in vanilla) and a trip to another dimension. A command can remove a modifier while leaving its effect or equipment in place.
- **`/damage`.** Any damage type, at a position or from an attacker and what it used. Armour, enchantments, shields, totems, immunities, thorns and death messages all count.
- **`/ride`.** Puts players, mobs, boats, minecarts, armour stands and displays on one another and takes them off, with vanilla's seats and landing places. Up to 200 entities can sit on one another, players aside.
- **`/rotate`.** Turns anything by angles, towards a place or towards another entity.
- **`/enchant` and `/swing`.** Vanilla's checks and messages, and any swing animation.
- **`/compute`.** Works out a number provider and returns it, with the player, entity, block, damage or fishing context it is given. Float providers can read environment attributes. Predicates can compare numbers, flags and colours.
- **Current limits.** Arrows, items, orbs, lit TNT, crystals and frames can't carry or be carried by command. Entering spectator mode dismounts a player. A command can seat them again.
