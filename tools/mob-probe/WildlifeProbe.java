import io.netty.channel.embedded.EmbeddedChannel;
import net.minecraft.network.Connection;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.*;
import java.util.ArrayList;
import java.util.List;
import java.util.TreeMap;

import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.util.ProblemReporter;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.storage.TagValueInput;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;

/** Records frogs, turtles, dolphins and nautiluses for MobProbe. */
final class WildlifeProbe {
    static final List<String> MODES = List.of("dolphin-boats", "nautilus-hunt", "shore", "wildlife-types", "frogs", "frog-hunt", "frog-breed", "frog-jump", "frog-leaps", "frog-pool", "frog-eggs", "turtles", "turtle-eggs", "turtle-home", "turtle-sea", "turtle-homing", "turtle-raid", "dolphins", "dolphin-company", "dolphin-play", "dolphin-treasure", "dolphin-grudge", "dolphin-anger", "nautiluses", "nautilus-rides", "zombie-nautiluses", "undead-shells", "sea-life-feeding");

    static java.io.PrintWriter dump;
    static ServerLevel world;
    static MobProbe.CombatClient client;
    static ServerPlayer player;

    static void run(ServerLevel level, String mode) throws Exception {
        world = level;
        dump = MobProbe.dump;
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, world.getServer());
        world.getGameRules().set(GameRules.ADVANCE_TIME, false, world.getServer());
        world.getGameRules().set(GameRules.RANDOM_TICK_SPEED, 0, world.getServer());
        MobProbe.forceArea(world, 1);
        client = new Listener();
        player = mode.equals("dolphin-boats") ? joinDriver() : client.join(world, "Warden");
        player.setNoGravity(true);
        player.setPos(8.5, 110, 8.5);
        switch (mode) {
            case "shore" -> shore();
            case "wildlife-types" -> types();
            case "frogs" -> frogs();
            case "frog-hunt" -> frogHunt();
            case "frog-breed" -> frogBreed();
            case "frog-jump" -> frogJump();
            case "frog-leaps" -> frogLeaps();
            case "frog-pool" -> frogPool();
            case "frog-eggs" -> frogEggs();
            case "turtles" -> turtles();
            case "turtle-eggs" -> turtleEggs();
            case "turtle-home" -> turtleHome();
            case "turtle-sea" -> turtleSea();
            case "turtle-homing" -> turtleHoming();
            case "turtle-raid" -> turtleRaid();
            case "dolphins" -> dolphins();
            case "dolphin-company" -> dolphinCompany();
            case "dolphin-play" -> dolphinPlay();
            case "dolphin-treasure" -> dolphinTreasure();
            case "dolphin-grudge" -> dolphinGrudge();
            case "dolphin-anger" -> dolphinAnger();
            case "undead-shells" -> undeadShells();
            case "sea-life-feeding" -> feeding();
            case "dolphin-boats" -> boats();
            case "nautilus-hunt" -> hunt();
            case "nautiluses" -> nautiluses();
            case "nautilus-rides" -> nautilusRides();
            case "zombie-nautiluses" -> zombieNautiluses();
            default -> throw new IllegalArgumentException(mode);
        }
        // Its connection is made up, so a closing server would fail to disconnect it.
        world.getServer().getPlayerList().remove(player);
    }

    static void command(String line) {
        var server = world.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(), line);
    }

    /** Java's first few draws hardly change between nearby seeds, so the seed is scrambled first. */
    static <T extends Mob> T spawn(EntityType<T> type, double x, double y, double z, long seed) {
        var mob = type.create(world, EntitySpawnReason.COMMAND);
        mob.setPos(x, y, z);
        mob.getRandom().setSeed(new java.util.SplittableRandom(seed).nextLong());
        if (!world.addFreshEntity(mob)) throw new IllegalStateException("Could not add " + mob);
        return mob;
    }

    static String name(Entity entity) {
        return BuiltInRegistries.ENTITY_TYPE.getKey(entity.getType()).getPath();
    }

    static void biome(String id) {
        var holder = world.registryAccess().lookupOrThrow(Registries.BIOME)
            .getOrThrow(ResourceKey.create(Registries.BIOME, Identifier.parse(id)));
        for (int x = -1; x <= 1; x++) for (int z = -1; z <= 1; z++)
            world.getChunk(x, z).fillBiomes((a, b, c) -> holder);
    }

    /** Every synced field, including those still at their default. */
    static String fields(Mob mob) throws Exception {
        var items = net.minecraft.network.syncher.SynchedEntityData.class.getDeclaredField("itemsById");
        items.setAccessible(true);
        var text = new StringBuilder();
        for (var item : (Object[]) items.get(mob.getEntityData())) {
            var value = ((net.minecraft.network.syncher.SynchedEntityData.DataItem<?>) item);
            text.append(value.getAccessor().id()).append('=').append(value.getValue()).append(' ');
        }
        return text.toString().trim();
    }

    /** Isolate a single turn, hop or approach from the rest of a long stroll. */
    static void shore() throws Exception {
        world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
        player.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);
        command("time set 6000");
        frogArena("stone");
        player.setPos(8.5, 88, 8.5);
        for (int i = 0; i < 20; i++) tick();
        for (var type : List.of(EntityTypes.ZOMBIE_HORSE, EntityTypes.SKELETON_HORSE, EntityTypes.MULE)) {
            settle(1);
            var adult = spawn(type, 8.5, 80, 8.5, 1);
            var egg = BuiltInRegistries.ITEM.getOptional(Identifier.withDefaultNamespace(name(adult) + "_spawn_egg")).orElseThrow();
            player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(egg, 2));
            player.interactOn(adult, InteractionHand.MAIN_HAND, Vec3.ZERO);
            for (var child : world.getEntitiesOfClass(Mob.class, adult.getBoundingBox(), m -> m != adult))
                dump.printf("foal %s %s %d %s %s %s %s%n", name(adult), name(child), player.getMainHandItem().getCount(),
                    MobProbe.saveMob(world, child).get("Age"), child.getBbWidth(), child.getBbHeight(), child.getEyeHeight());
            player.stopRiding();
            player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
        }
        for (String how : List.of("bare", "armour", "helmet", "saddle", "night")) {
            command("time set " + (how.equals("night") ? 18000 : 6000));
            for (int seed = 0; seed < 48; seed++) {
                settle(mix(seed));
                var horse = spawn(EntityTypes.ZOMBIE_HORSE, 8.5, 80, 8.5, seed);
                horse.setNoAi(true);
                if (how.equals("armour")) horse.setItemSlot(net.minecraft.world.entity.EquipmentSlot.BODY, new ItemStack(Items.IRON_HORSE_ARMOR));
                if (how.equals("helmet")) horse.setItemSlot(net.minecraft.world.entity.EquipmentSlot.HEAD, new ItemStack(Items.IRON_HELMET));
                if (how.equals("saddle")) horse.setItemSlot(net.minecraft.world.entity.EquipmentSlot.SADDLE, new ItemStack(Items.SADDLE));
                int time = 0;
                while (!horse.isOnFire() && time < 160) { tick(); time++; }
                dump.printf("sun %s %d %d %d%n", how, seed, time, horse.getRemainingFireTicks());
            }
        }
        turns();
        beached();
        deepSea();
        shellPace();
        hops();
        company();
    }

    // Approach a right angle from the west, then test the same cell as a destination.
    static void turns() {
        for (var type : List.of(EntityTypes.HORSE, EntityTypes.CAMEL, EntityTypes.COW, EntityTypes.CHICKEN)) {
            for (boolean corner : new boolean[]{false, true}) for (double offset : new double[]{-0.9, -0.8, -0.7, -0.6, -0.55000002, -0.55000001, -0.55, -0.54999999, -0.45, -0.3, -0.1, 0, 0.3, 0.5, 0.6, 0.7, 0.8, 0.9}) {
                settle(1);
                var mob = spawn(type, 3.5, 80, 8.5, 1);
                mob.setOnGround(true);
                var nav = mob.getNavigation();
                var nodes = new ArrayList<net.minecraft.world.level.pathfinder.Node>();
                nodes.add(new net.minecraft.world.level.pathfinder.Node(12, 80, 8));
                if (corner) nodes.add(new net.minecraft.world.level.pathfinder.Node(12, 80, 9));
                var path = new net.minecraft.world.level.pathfinder.Path(nodes, nodes.getLast().asBlockPos(), true);
                if (!nav.moveTo(path, 1.)) throw new IllegalStateException(name(mob));
                mob.setPos(12.5 + offset, 80, 8.5);
                nav.tick();
                dump.printf("turn %s %b %s %b%n", name(mob), corner, offset, path.getNextNodeIndex() > 0);
            }
        }
    }

    static void beached() {
        command("time set 18000");
        command("fill -14 77 -14 5 79 29 water");
        for (String how : List.of("idle", "walk", "ridden")) for (int seed = 0; seed < 24; seed++) {
            settle(mix(seed));
            player.setPos(8.5, 80, 18.5);
            var shell = shellOf(EntityTypes.ZOMBIE_NAUTILUS, 8.5, 80, "wild", seed);
            shell.setOnGround(true);
            shell.setYRot(0);
            var rider = how.equals("ridden") ? spawn(EntityTypes.DROWNED, 8.5, 81, 8.5, mix(seed)) : null;
            if (rider != null) {
                if (!rider.startRiding(shell, true, false)) throw new IllegalStateException("drowned seat");
                rider.setTarget(player);
            }
            double far = 0;
            int routes = 0, chasing = 0;
            for (int t = 1; t <= 400; t++) {
                if (how.equals("walk")) shell.getNavigation().moveTo(8.5, 80, 18.5, 1.);
                tick();
                far = Math.max(far, Math.hypot(shell.getX() - 8.5, shell.getZ() - 8.5));
                if (!shell.getNavigation().isDone()) routes++;
                if (rider != null && rider.getTarget() == player && rider.getVehicle() == shell) chasing++;
                if (t == 1 || t == 10 || t == 40 || t == 400)
                    dump.printf("beached %s %d %d %s %s %d %d %s%n", how, seed, t,
                        MobProbe.vector(shell.position()), far, routes, chasing, bound(shell));
            }
        }
        player.setPos(8.5, 88, 8.5);
        command("fill -14 77 -14 5 79 29 stone");
    }

    static void shellPace() throws Exception {
        for (var type : List.of(EntityTypes.NAUTILUS, EntityTypes.ZOMBIE_NAUTILUS)) {
            for (var item : List.of(Items.AIR, Items.STICK, Items.COD, Items.PUFFERFISH, Items.SADDLE, Items.IRON_NAUTILUS_ARMOR)) {
                for (boolean baby : new boolean[]{false, true}) {
                    settle(2);
                    var shell = shellOf(type, 8.5, 74, "wild", 2);
                    if (shell.isPersistenceRequired()) throw new IllegalStateException("Already persistent");
                    shell.setBaby(baby);
                    offer(shell, item, baby ? "young" : "adult", "");
                }
            }
            for (int seed = 0; seed < 48; seed++) {
                settle(mix(seed));
                var shell = shellOf(type, 8.5, 74, "wild", seed);
                shell.setYRot(0);
                for (int t = 1; t <= 40; t++) {
                    shell.getNavigation().moveTo(8.5, 74, 20.5, 1.);
                    tick();
                    if (t <= 3 || t % 10 == 0) dump.printf("pace %s %d %d %s %s %s%n", name(shell), seed, t,
                        MobProbe.vector(shell.position()), MobProbe.vector(shell.getDeltaMovement()), shell.getSpeed());
                }
            }
        }
    }

    static void hops() throws Exception {
        for (int away : new int[]{12, 64}) for (int seed = 0; seed < 512; seed++) {
            settle(mix(seed));
            var turtle = spawn(EntityTypes.TURTLE, 8.5, 74, 8.5, seed);
            merge(turtle, "{home_pos:[I;" + (8 + away) + ",74,8],has_egg:1b}");
            for (int t = 0; t < 10 && turtle.getNavigation().isDone(); t++) tick();
            dump.printf("hop %d %d %s%n", away, seed, bound(turtle));
        }
    }

    static void company() {
        for (int count : new int[]{1, 3}) for (int seed = 0; seed < 64; seed++) {
            settle(mix(seed));
            player.removeAllEffects();
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 74, 8.5, seed);
            dolphin.setYRot(0);
            for (int i = 1; i < count; i++) spawn(EntityTypes.DOLPHIN, 5.5 + 2 * i, 74, 10.5, mix(seed + i));
            for (int t = 1; t <= 400; t++) {
                // The test player does not tick. Clear the effect so we see each renewal.
                player.removeAllEffects();
                player.setPos(8.5, 74, 17.5);
                player.setSwimming(true);
                tick();
                if (t <= 3 || t % 10 == 0 || grace().startsWith("100/"))
                    dump.printf("company %d %d %d %s %s %s%n", count, seed, t, MobProbe.vector(dolphin.position()), dolphin.getSpeed(), grace());
            }
            player.setSwimming(false);
            player.setPos(8.5, 100, 8.5);
        }
    }

    static void types() throws Exception {
        for (var type : List.<EntityType<? extends Mob>>of(EntityTypes.FROG, EntityTypes.TADPOLE, EntityTypes.TURTLE,
                EntityTypes.DOLPHIN, EntityTypes.NAUTILUS, EntityTypes.ZOMBIE_NAUTILUS)) {
            var mob = type.create(world, EntitySpawnReason.COMMAND);
            mob.setPos(8.5, 100, 8.5);
            var label = name(mob);
            for (boolean baby : new boolean[]{false, true}) {
                mob.setBaby(baby);
                dump.printf("size %s %b %s %s %s%n", label, mob.isBaby(), mob.getBbWidth(), mob.getBbHeight(), mob.getEyeHeight());
            }
            mob.setBaby(false);
            var attributes = new TreeMap<String, Double>();
            for (var attribute : BuiltInRegistries.ATTRIBUTE.listElements().toList())
                if (mob.getAttributes().hasAttribute(attribute))
                    attributes.put(attribute.key().identifier().getPath(), mob.getAttributeBaseValue(attribute));
            dump.printf("attributes %s %s%n", label, attributes);
            dump.printf("traits %s category=%s tracking=%d air=%d cluster=%d experience=%d persistent=%b far=%b ambient=%d%n", label,
                type.getCategory(), type.clientTrackingRange(), mob.getMaxAirSupply(), mob.getMaxSpawnClusterSize(),
                mob.getExperienceReward(world, player),
                mob.requiresCustomPersistence(), mob.removeWhenFarAway(20000), mob.getAmbientSoundInterval());
            dump.printf("fields %s %s%n", label, fields(mob));
            dump.printf("nbt %s %s%n", label, MobProbe.saveMob(world, mob));
        }
    }

    // Keep every trial on the same tick phase and random streams.
    static void settle(long seed) {
        for (var entity : world.getEntities((Entity) null, new AABB(-100, 50, -100, 116, 140, 116), e -> e != player)) entity.discard();
        world.getRandom().setSeed(seed);
        tick();
        client.drain();
    }

    static void tick() {
        world.tick(() -> true);
    }

    static String state(Mob mob) {
        var values = mob.getEntityData().getNonDefaultValues();
        if (values == null) return mob.getPose() + " -";
        return mob.getPose() + values.stream().filter(v -> v.id() >= 16 && v.id() != 18)
            .map(v -> " " + v.id() + "=" + v.value()).collect(java.util.stream.Collectors.joining());
    }

    static String memories(Mob mob) {
        return MobProbe.saveMob(world, mob).getCompoundOrEmpty("Brain").getCompoundOrEmpty("memories").toString();
    }

    static void restCooldown(Mob mob, int ticks) throws Exception {
        var data = MobProbe.saveMob(world, mob);
        data.merge(net.minecraft.nbt.TagParser.parseCompoundFully(
            "{Brain:{memories:{\"minecraft:long_jump_cooling_down\":{value:" + ticks + "}}}}"));
        mob.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), data));
    }

    static int cooldown(Mob mob) {
        return MobProbe.saveMob(world, mob).getCompoundOrEmpty("Brain").getCompoundOrEmpty("memories")
            .getCompoundOrEmpty("minecraft:long_jump_cooling_down").getIntOr("value", -1);
    }

    static String sounds() {
        var heard = client.events.stream().filter(e -> e.startsWith("entity.") || e.startsWith("block.") || e.startsWith("event:")).toList();
        client.events.clear();
        return String.join(";", heard);
    }

    static void frogArena(String floor) {
        command("fill -15 76 -15 30 79 30 " + floor);
        command("fill -15 80 -15 30 90 30 air");
        for (String wall : List.of("-15 80 -15 -15 84 30", "30 80 -15 30 84 30", "-15 80 -15 30 84 -15", "-15 80 30 30 84 30"))
            command("fill " + wall + " glass");
    }

    // Sounds attached to an entity use their own packet, which MobProbe leaves out.
    static final class Listener extends MobProbe.CombatClient {
        @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                io.netty.channel.ChannelFutureListener listener, boolean flush) {
            switch (packet) {
                case net.minecraft.network.protocol.game.ClientboundBundlePacket bundle -> bundle.subPackets().forEach(this::send);
                case net.minecraft.network.protocol.game.ClientboundSoundEntityPacket p -> events.add(
                    p.getSound().value().location().getPath() + ":" + p.getSource().getName() + ":" + p.getVolume());
                case net.minecraft.network.protocol.game.ClientboundSoundPacket p -> events.add(
                    p.getSound().value().location().getPath() + ":" + p.getSource().getName() + ":" + p.getVolume());
                default -> super.send(packet, listener, flush);
            }
        }
    }

    static String pose(Mob mob) { return state(mob).replace(' ', ','); }

    static void frogs() throws Exception {
        for (String biome : List.of("plains", "swamp", "mangrove_swamp", "snowy_plains", "desert", "river", "the_end", "nether_wastes")) {
            biome("minecraft:" + biome);
            var mob = EntityTypes.FROG.create(world, EntitySpawnReason.NATURAL);
            mob.setPos(8.5, 80, 8.5);
            mob.finalizeSpawn(world, world.getCurrentDifficultyAt(mob.blockPosition()), EntitySpawnReason.NATURAL, null);
            dump.printf("variant %s %s%n", biome, MobProbe.saveMob(world, mob).getStringOr("variant", "-"));
        }
        biome("minecraft:swamp");
        frogArena("stone");
        player.setPos(8.5, 93, 8.5);
        for (int seed = 0; seed < 48; seed++) {
            settle(seed);
            var frog = spawn(EntityTypes.FROG, 8.5, 80, 8.5, seed * 123L);
            String last = "";
            for (int t = 1; t <= 600; t++) {
                tick();
                var now = pose(frog);
                var heard = sounds();
                if (!now.equals(last) || !heard.isEmpty() || t % 20 == 0)
                    dump.printf("idle %d %d %s %s %s%n", seed, t, MobProbe.vector(frog.position()), now, heard);
                last = now;
            }
        }
        for (int height = 2; height <= 18; height++) {
            settle(3000);
            var frog = spawn(EntityTypes.FROG, 8.5, 80 + height, 8.5, 5);
            for (int t = 1; t <= 50; t++) tick();
            dump.printf("fall %d %s%n", height, frog.getHealth());
        }
        // A hit without a drop in health still starts a flight.
        for (int seed = 0; seed < 24; seed++) {
            settle(3100 + seed);
            var frog = spawn(EntityTypes.FROG, 8.5, 80, 8.5, seed * 123L);
            tick();
            frog.hurtServer(world, frog.damageSources().playerAttack(player), 1);
            frog.setDeltaMovement(Vec3.ZERO);
            for (int t = 1; t <= 140; t++) {
                tick();
                if (t % 5 == 0) dump.printf("panic %d %d %s%n", seed, t, MobProbe.vector(frog.position()));
            }
        }
    }

    static void frogHunt() {
        biome("minecraft:swamp");
        frogArena("stone");
        player.setPos(8.5, 88, 8.5);
        for (String prey : List.of("slime1", "slime2", "magma1", "slime1-far", "slime1-free", "slime1-wall", "slime1-wet")) {
            // The replay times these meals, and a croak or stroll first spreads them widely.
            for (int seed = 0; seed < (prey.equals("slime1") ? 128 : 32); seed++) {
                settle(1000 + seed);
                if (prey.endsWith("wall")) command("fill 10 80 -14 10 82 29 glass");
                if (prey.endsWith("wet")) command("setblock 12 80 8 water");
                var frog = spawn(EntityTypes.FROG, 8.5, 80, 8.5, seed * 123L);
                EntityType<? extends Mob> type = prey.startsWith("slime") ? EntityTypes.SLIME : EntityTypes.MAGMA_CUBE;
                var food = spawn(type, prey.endsWith("far") ? 15.5 : 12.5, 80, 8.5, seed * 321L);
                ((net.minecraft.world.entity.monster.cubemob.AbstractCubeMob) food).setSize(prey.contains("2") ? 2 : 1, true);
                if (!prey.endsWith("free")) food.setNoAi(true);
                String last = "";
                for (int t = 1; t <= 400; t++) {
                    tick();
                    var now = pose(frog).replaceAll("OptionalInt\\[.*", "target");
                    var heard = sounds();
                    if (!now.equals(last) || !heard.isEmpty() || t % 20 == 0) dump.printf("hunt %s %d %d %s %s %.4f %.1f %s%n", prey, seed, t,
                        MobProbe.vector(frog.position()), now, frog.distanceTo(food), food.getHealth(), heard);
                    last = now;
                    if (food.isRemoved()) break;
                }
                // The tongue closes and the hunt cools down before another meal.
                if (food.isRemoved() && prey.equals("slime1")) {
                    food = spawn(type, frog.getX() + 1, 80, frog.getZ(), seed);
                    ((net.minecraft.world.entity.monster.cubemob.AbstractCubeMob) food).setSize(1, true);
                    food.setNoAi(true);
                    for (int t = 1; t <= 200 && !food.isRemoved(); t++) {
                        tick();
                        var now = pose(frog).replaceAll("OptionalInt\\[.*", "target");
                        var heard = sounds();
                        if (!now.equals(last) || !heard.isEmpty()) dump.printf("again %d %d %s %s%n", seed, t, now, heard);
                        last = now;
                    }
                }
                for (var item : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, MobProbe.PLOT))
                    dump.printf("hunted %s %d %s %d%n", prey, seed, item.getItem().getItem(), item.getItem().getCount());
                command("fill 10 80 -14 12 82 29 air");
            }
        }
    }

    static void feed(Mob mob, net.minecraft.world.item.Item item) {
        player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(item));
        mob.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
        player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
    }

    static void frogBreed() {
        biome("minecraft:swamp");
        frogArena("stone");
        command("fill 12 79 5 16 79 11 water");
        for (int seed = 0; seed < 40; seed++) {
            settle(2000 + seed);
            player.setPos(8.5, 88, 8.5);
            var a = spawn(EntityTypes.FROG, 5.5, 80, 8.5, seed * 123L);
            var b = spawn(EntityTypes.FROG, 8.5, 80, 8.5, seed * 321L);
            tick();
            feed(a, Items.SLIME_BALL);
            feed(b, Items.SLIME_BALL);
            dump.printf("fed %d %s%n", seed, sounds());
            String last = "";
            int bred = 0;
            for (int t = 1; t <= 1200; t++) {
                tick();
                var now = memories(a).contains("is_pregnant") + "," + memories(b).contains("is_pregnant");
                var heard = java.util.Arrays.stream(sounds().split(";")).filter(e -> !e.contains("step") && !e.contains("ambient"))
                    .collect(java.util.stream.Collectors.joining(";"));
                int orbs = world.getEntitiesOfClass(net.minecraft.world.entity.ExperienceOrb.class, MobProbe.PLOT).size();
                if (!now.equals(last) || !heard.isEmpty() || t % 20 == 0)
                    dump.printf("breed %d %d %s %s %s orbs=%d %s%n", seed, t, now, MobProbe.vector(a.position()), MobProbe.vector(b.position()), orbs, heard);
                if (!last.isEmpty() && now.contains("true") && !last.contains("true")) bred = t;
                if (bred > 0 && t == bred + 20) {
                    feed(a, Items.SLIME_BALL);
                    feed(b, Items.SLIME_BALL);
                    dump.printf("refed %d %s %s%n", seed, MobProbe.saveMob(world, a).get("InLove"), MobProbe.saveMob(world, b).get("InLove"));
                }
                last = now;
                if (heard.contains("lay_spawn")) {
                    for (var at : BlockPos.betweenClosed(11, 79, 4, 17, 82, 12)) if (world.getBlockState(at).is(Blocks.FROGSPAWN)) {
                        dump.printf("laid %d %d %d,%d,%d %s %s%n", seed, t, at.getX(), at.getY(), at.getZ(), MobProbe.vector(a.position()), MobProbe.vector(b.position()));
                        world.setBlock(at.immutable(), Blocks.AIR.defaultBlockState(), 2);
                    }
                    break;
                }
            }
        }
        command("fill 12 79 5 16 79 11 stone");
        for (int seed = 0; seed < 24; seed++) {
            settle(2500 + seed);
            player.setPos(16.5, 80, 8.5);
            player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.SLIME_BALL));
            var frog = spawn(EntityTypes.FROG, 8.5, 80, 8.5, seed * 123L);
            for (int t = 1; t <= 300; t++) {
                tick();
                if (t % 5 == 0) dump.printf("tempt %d %d %s %.4f%n", seed, t, MobProbe.vector(frog.position()), frog.distanceTo(player));
            }
            player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
        }
    }

    static void frogJump() {
        biome("minecraft:swamp");
        for (String course : List.of("pads", "leaves", "ledges", "trapdoors")) {
            frogArena("stone");
            player.setPos(8.5, 93, 8.5);
            for (int x = -12; x <= 28; x += 4) for (int z = -12; z <= 28; z += 4) {
                if (x == 8 && z == 8) continue;
                command(switch (course) {
                    case "pads" -> "fill " + (x - 1) + " 79 " + (z - 1) + " " + (x + 1) + " 79 " + (z + 1) + " water";
                    case "leaves" -> "setblock " + x + " 79 " + z + " clay";
                    default -> "setblock " + x + " 80 " + z + " stone";
                });
                command(switch (course) {
                    case "pads" -> "setblock " + x + " 80 " + z + " lily_pad";
                    case "leaves" -> "setblock " + x + " 80 " + z + " big_dripleaf";
                    case "ledges" -> "setblock " + x + " 81 " + z + ((x + z) % 8 == 0 ? " stone" : " air");
                    default -> "setblock " + x + " 80 " + z + " oak_trapdoor[half=top]";
                });
            }
            for (int seed = 0; seed < 24; seed++) {
                settle(5000 + seed);
                var frog = spawn(EntityTypes.FROG, 8.5, 80, 8.5, seed * 123L);
                boolean flying = false;
                String last = "";
                for (int t = 1; t <= 800; t++) {
                    tick();
                    var now = frog.getPose().toString();
                    var heard = java.util.Arrays.stream(sounds().split(";")).filter(e -> e.contains("long_jump") || e.contains("event"))
                        .collect(java.util.stream.Collectors.joining(";"));
                    if (now.equals("LONG_JUMPING")) flying = true;
                    if (flying || !now.equals(last) || !heard.isEmpty() || t % 40 == 0)
                        dump.printf("jump %s %d %d %s %s %b %s %.2f %s %s%n", course, seed, t, MobProbe.vector(frog.position()),
                            MobProbe.vector(frog.getDeltaMovement()), frog.onGround(), now, frog.getYRot(), cooldown(frog), heard);
                    if (flying && frog.onGround() && !now.equals("LONG_JUMPING")) flying = false;
                    last = now;
                }
            }
        }
    }

    static final TreeMap<String, String> LEAPS = new TreeMap<>(java.util.Map.ofEntries(
        java.util.Map.entry("bare", ""), java.util.Map.entry("stone", "3 0 0 stone"),
        java.util.Map.entry("pillar", "3 0 0 stone;3 1 0 stone"), java.util.Map.entry("pillar3", "3 0 0 stone;3 1 0 stone;3 2 0 stone"),
        java.util.Map.entry("pillar-close", "2 0 0 stone;2 1 0 stone"),
        java.util.Map.entry("pad", "3 -1 0 water;3 0 0 lily_pad"), java.util.Map.entry("leaf", "3 -1 0 clay;3 0 0 big_dripleaf"),
        java.util.Map.entry("puddle", "3 -1 0 water"), java.util.Map.entry("puddle-near", "1 -1 0 water"),
        java.util.Map.entry("puddle-corner", "4 -1 4 water"), java.util.Map.entry("dip", "3 -1 0 air"),
        java.util.Map.entry("hole", "3 -1 0 air;3 -2 0 air;3 -3 0 air"), java.util.Map.entry("cactus", "3 0 0 oak_fence"),
        java.util.Map.entry("ring", "-1 0 -1 stone;0 0 -1 stone;1 0 -1 stone;-1 0 0 stone;1 0 0 stone;-1 0 1 stone;0 0 1 stone;1 0 1 stone;"
            + "-1 1 -1 stone;0 1 -1 stone;1 1 -1 stone;-1 1 0 stone;1 1 0 stone;-1 1 1 stone;0 1 1 stone;1 1 1 stone")));

    /** One leap per frog, on 25 copies of a plot that differs from bare stone by a single feature. */
    static void frogLeaps() throws Exception {
        MobProbe.forceArea(world, 3);
        biome("minecraft:swamp");
        player.setPos(8.5, 100, 8.5);
        for (var course : LEAPS.entrySet()) {
            for (int x = -2; x <= 2; x++) for (int z = -2; z <= 2; z++) {
                int ox = x * 16 + 8, oz = z * 16 + 8;
                command("fill %d 76 %d %d 79 %d stone".formatted(ox - 8, oz - 8, ox + 7, oz + 7));
                command("fill %d 80 %d %d 90 %d air".formatted(ox - 8, oz - 8, ox + 7, oz + 7));
                for (String block : course.getValue().split(";")) if (!block.isEmpty()) {
                    var f = block.split(" ");
                    command("setblock %d %d %d %s".formatted(ox + Integer.parseInt(f[0]), 80 + Integer.parseInt(f[1]), oz + Integer.parseInt(f[2]), f[3]));
                }
            }
            for (int trial = 0; trial < 16; trial++) {
                for (var entity : world.getEntities((Entity) null, new AABB(-64, 60, -64, 80, 120, 80), e -> e != player)) entity.discard();
                world.getRandom().setSeed(trial);
                tick();
                var frogs = new ArrayList<Mob>();
                for (int i = 0; i < 25; i++) frogs.add(spawn(EntityTypes.FROG, (i % 5 - 2) * 16 + 8.5, 80, (i / 5 - 2) * 16 + 8.5, trial * 25L + i));
                for (int t = 0; t < 3; t++) tick();
                for (var frog : frogs) restCooldown(frog, 1);
                var waiting = new java.util.HashSet<>(frogs);
                for (int t = 1; t <= 45 && !waiting.isEmpty(); t++) {
                    var before = frogs.stream().map(Entity::position).toList();
                    tick();
                    for (int i = 0; i < 25; i++) {
                        var frog = frogs.get(i);
                        if (!waiting.contains(frog) || frog.getDeltaMovement().y < 0.2) continue;
                        waiting.remove(frog);
                        var plot = new Vec3((i % 5 - 2) * 16, 0, (i / 5 - 2) * 16);
                        dump.printf("leap %s %d %d %s %s%n", course.getKey(), trial, t, MobProbe.vector(before.get(i).subtract(plot)), MobProbe.vector(frog.getDeltaMovement()));
                    }
                }
                dump.printf("still %s %d%n", course.getKey(), waiting.size());
            }
        }
    }

    static void frogPool() {
        int interval = System.getenv("PROBE_FROG_STEPS") == null ? 10 : 1;
        biome("minecraft:swamp");
        frogArena("stone");
        player.setPos(8.5, 93, 8.5);
        command("fill -4 76 -4 20 79 20 water");
        for (int seed = 0; seed < 48; seed++) {
            settle(4000 + seed);
            var frog = spawn(EntityTypes.FROG, 8.5, 77.2, 8.5, seed * 123L);
            for (int t = 1; t <= 600; t++) {
                tick();
                if (t % interval == 0) {
                    var target = frog.getNavigation().getTargetPos();
                    var moving = target != null && !frog.getNavigation().isDone();
                    dump.printf("pool %d %d %s %b %b %s %.3f %.2f %.2f %s%n", seed, t, MobProbe.vector(frog.position()),
                        frog.isInWater(), frog.onGround(), moving ? target.getX() + "," + target.getY() + "," + target.getZ() : "-",
                        moving ? frog.getMoveControl().getSpeedModifier() : 0, frog.getXRot(), frog.getYRot(),
                        MobProbe.vector(frog.getDeltaMovement()));
                }
                client.events.clear();
            }
        }
    }

    static void frogEggs() throws Exception {
        frogArena("stone");
        command("fill 0 79 0 15 79 15 water");
        settle(1);
        for (int i = 0; i < 1024; i++) {
            var at = new BlockPos(i % 16, 80, i / 16 % 16);
            world.setBlock(at, Blocks.FROGSPAWN.defaultBlockState(), 3);
            var ticks = world.getChunkAt(at).getTicksForSerialization(world.getGameTime()).blocks();
            for (var tick : ticks) if (tick.pos().equals(at)) dump.printf("clock %d %d %s%n", i, tick.delay(), tick.priority());
            world.setBlock(at, Blocks.AIR.defaultBlockState(), 3);
            world.getBlockTicks().clearArea(new net.minecraft.world.level.levelgen.structure.BoundingBox(at));
        }
        var at = new BlockPos(8, 80, 8);
        player.setPos(8.5, 84, 8.5);
        for (int i = 0; i < 256; i++) {
            settle(i);
            world.setBlock(at, Blocks.FROGSPAWN.defaultBlockState(), 3);
            client.drain();
            world.getBlockState(at).tick(world, at, world.getRandom());
            dump.printf("hatch %d %s %s", i, world.getBlockState(at), sounds());
            for (var baby : world.getEntitiesOfClass(Mob.class, new AABB(at).inflate(2), m -> m.getType() == EntityTypes.TADPOLE))
                dump.printf(" | %s %.3f %b", MobProbe.vector(baby.position()), baby.getYRot(), baby.isPersistenceRequired());
            dump.println();
        }
        // A tick with no water left underneath.
        for (String under : List.of("stone", "ice", "lava")) {
            settle(1);
            world.setBlock(at, Blocks.FROGSPAWN.defaultBlockState(), 3);
            command("setblock 8 79 8 " + under);
            world.getBlockState(at).tick(world, at, world.getRandom());
            dump.printf("dry-hatch %s %s %d%n", under, world.getBlockState(at),
                world.getEntitiesOfClass(Mob.class, new AABB(at).inflate(2), m -> m.getType() == EntityTypes.TADPOLE).size());
        }
        command("fill 0 79 0 15 79 15 water");
        command("fill 0 80 0 15 80 15 air");
        for (String biome : List.of("plains", "swamp", "mangrove_swamp", "snowy_plains", "desert", "warm_ocean", "taiga")) {
            biome("minecraft:" + biome);
            settle(1);
            var tadpole = spawn(EntityTypes.TADPOLE, 8.5, 79.2, 8.5, 5);
            var data = MobProbe.saveMob(world, tadpole);
            data.putInt("Age", 23998);
            data.putString("CustomName", "Pip");
            data.putFloat("Health", 2);
            tadpole.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), data));
            client.drain();
            for (int t = 1; t <= 4; t++) {
                tick();
                for (var mob : world.getEntitiesOfClass(Mob.class, new AABB(at).inflate(4)))
                    dump.printf("grow %s %d %s %s %s%n", biome, t, name(mob), sounds(), MobProbe.saveMob(world, mob));
            }
        }
        for (int age : new int[]{0, 1000, 12345, 23000, 23990}) {
            settle(1);
            var tadpole = spawn(EntityTypes.TADPOLE, 8.5, 79.2, 8.5, 5);
            var data = MobProbe.saveMob(world, tadpole);
            data.putInt("Age", age);
            tadpole.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), data));
            player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.SLIME_BALL, 3));
            client.drain();
            for (int i = 0; i < 2; i++) {
                var result = tadpole.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
                dump.printf("feed %d %d %s %d %b %s %s%n", age, i, result, player.getMainHandItem().getCount(), tadpole.isRemoved(),
                    MobProbe.saveMob(world, tadpole).get("Age"), client.drain());
            }
        }
    }

    static void merge(Mob mob, String nbt) throws Exception {
        var data = MobProbe.saveMob(world, mob);
        data.merge(net.minecraft.nbt.TagParser.parseCompoundFully(nbt));
        mob.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), data));
    }

    static void turtles() throws Exception {
        biome("minecraft:beach");
        frogArena("stone");
        player.setPos(8.5, 93, 8.5);
        for (int seed = 0; seed < 32; seed++) {
            settle(6000 + seed);
            var turtle = spawn(EntityTypes.TURTLE, 8.5, 80, 8.5, seed * 123L);
            merge(turtle, "{home_pos:[I;8,80,8]}");
            for (int t = 1; t <= 800; t++) {
                tick();
                if (t % 20 == 0) dump.printf("land %d %d %s %b%n", seed, t, MobProbe.vector(turtle.position()), turtle.onGround());
                sounds();
            }
        }
        for (int seed = 0; seed < 16; seed++) {
            settle(6100 + seed);
            var turtle = spawn(EntityTypes.TURTLE, 8.5, 80, 8.5, seed * 123L);
            tick();
            turtle.hurtServer(world, turtle.damageSources().playerAttack(player), 1);
            turtle.setDeltaMovement(Vec3.ZERO);
            for (int t = 1; t <= 200; t++) {
                tick();
                if (t % 10 == 0) dump.printf("panic %d %d %s%n", seed, t, MobProbe.vector(turtle.position()));
            }
        }
        for (int seed = 0; seed < 8; seed++) {
            settle(6200 + seed);
            player.setPos(18.5, 80, 8.5);
            player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.SEAGRASS));
            var turtle = spawn(EntityTypes.TURTLE, 8.5, 80, 8.5, seed * 123L);
            for (int t = 1; t <= 400; t++) {
                tick();
                if (t % 10 == 0) dump.printf("tempt %d %d %s%n", seed, t, MobProbe.vector(turtle.position()));
            }
            player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
            player.setPos(8.5, 93, 8.5);
        }
        // A baby one tick from adulthood, on land and with drops switched off.
        for (boolean drops : new boolean[]{true, false}) {
            world.getGameRules().set(GameRules.MOB_DROPS, drops, world.getServer());
            settle(6300);
            var turtle = spawn(EntityTypes.TURTLE, 8.5, 80, 8.5, 9);
            merge(turtle, "{Age:-3}");
            for (int t = 1; t <= 5; t++) {
                tick();
                dump.printf("grow %b %d %s %s%n", drops, t, MobProbe.saveMob(world, turtle).get("Age"), sounds());
            }
            for (var item : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, MobProbe.PLOT))
                dump.printf("scute %b %s %s %s%n", drops, item.getItem(), MobProbe.vector(item.position()), MobProbe.vector(item.getDeltaMovement()));
        }
        world.getGameRules().set(GameRules.MOB_DROPS, true, world.getServer());
        command("fill -14 79 -14 -4 79 29 sand");
        command("fill 4 77 -14 29 79 29 water");
        for (int seed = 0; seed < 24; seed++) {
            settle(6400 + seed);
            var turtle = spawn(EntityTypes.TURTLE, 16.5, 78, 8.5, seed * 123L);
            merge(turtle, "{home_pos:[I;-8,80,8]}");
            for (int t = 1; t <= 800; t++) {
                tick();
                if (t % 20 == 0) dump.printf("swim %d %d %s %b%n", seed, t, MobProbe.vector(turtle.position()), turtle.isInWater());
                sounds();
            }
        }
        // Courtship on the sand, then the walk home and the digging.
        for (int seed = 0; seed < 24; seed++) {
            settle(6500 + seed);
            player.setPos(8.5, 93, 8.5);
            var a = spawn(EntityTypes.TURTLE, -6.5, 80, 8.5, seed * 123L);
            var b = spawn(EntityTypes.TURTLE, -2.5, 80, 8.5, seed * 321L);
            merge(a, "{home_pos:[I;-8,80,8]}");
            merge(b, "{home_pos:[I;-8,80,-6]}");
            tick();
            feed(a, Items.SEAGRASS);
            feed(b, Items.SEAGRASS);
            dump.printf("fed %d %s%n", seed, sounds());
            String last = "";
            for (int t = 1; t <= 1600; t++) {
                tick();
                var now = pose(a) + "|" + pose(b);
                var heard = java.util.Arrays.stream(sounds().split(";")).filter(e -> !e.contains("step") && !e.contains("ambient") && !e.contains("shamble"))
                    .collect(java.util.stream.Collectors.joining(";"));
                int orbs = world.getEntitiesOfClass(net.minecraft.world.entity.ExperienceOrb.class, MobProbe.PLOT.inflate(40)).size();
                if (!now.equals(last) || !heard.isEmpty() || t % 40 == 0)
                    dump.printf("breed %d %d %s %s %s orbs=%d %s%n", seed, t, now, MobProbe.vector(a.position()), MobProbe.vector(b.position()), orbs, heard);
                last = now;
                boolean laid = false;
                for (var at : BlockPos.betweenClosed(-14, 79, -14, 0, 82, 29)) if (world.getBlockState(at).is(Blocks.TURTLE_EGG)) {
                    dump.printf("laid %d %d %d,%d,%d %s %s %s%n", seed, t, at.getX(), at.getY(), at.getZ(), world.getBlockState(at),
                        MobProbe.saveMob(world, a).get("Age"), MobProbe.saveMob(world, b).get("Age"));
                    world.setBlock(at.immutable(), Blocks.AIR.defaultBlockState(), 2);
                    laid = true;
                }
                if (laid) break;
            }
        }
        // Carrying eggs from out at sea.
        for (int seed = 0; seed < 24; seed++) {
            settle(6600 + seed);
            var turtle = spawn(EntityTypes.TURTLE, 22.5, 78, 8.5, seed * 123L);
            merge(turtle, "{home_pos:[I;-8,80,8],has_egg:1b}");
            for (int t = 1; t <= 1600; t++) {
                tick();
                var heard = sounds();
                if (t % 20 == 0 || heard.contains("lay_egg")) dump.printf("home %d %d %s %s %s%n", seed, t, MobProbe.vector(turtle.position()), pose(turtle), heard);
                if (heard.contains("lay_egg")) break;
            }
        }
        command("fill -14 80 -14 0 80 29 air");
    }

    static String bound(Mob mob) {
        var at = mob.getNavigation().getTargetPos();
        return at == null || mob.getNavigation().isDone() ? "-" : at.getX() + "," + at.getY() + "," + at.getZ();
    }

    /** One line whenever the turtle changes its mind, and one every {@code every} ticks. */
    static void follow(String label, int seed, Mob turtle, int ticks, int every) throws Exception {
        String last = "";
        for (int t = 1; t <= ticks; t++) {
            tick();
            var heard = sounds();
            var laying = fields(turtle).contains(" 19=true");
            var now = bound(turtle) + laying;
            if (!now.equals(last) || t % every == 0 || heard.contains("lay_egg"))
                dump.printf("%s %d %d %s %s %b %b %s%n", label, seed, t, MobProbe.vector(turtle.position()), bound(turtle), laying,
                    turtle.isInWater(), heard.contains("lay_egg") ? "lay" : "-");
            last = now;
            if (heard.contains("lay_egg")) break;
        }
    }

    /** Seeds in a row give nearly the same first few rolls, so spread them out. */
    static long mix(long seed) {
        seed = (seed + 1) * 0x9E3779B97F4A7C15L;
        seed = (seed ^ seed >>> 30) * 0xBF58476D1CE4E5B9L;
        return seed ^ seed >>> 27;
    }

    static void turtleHome() throws Exception {
        biome("minecraft:beach");
        frogArena("stone");
        command("fill -14 79 -14 29 79 29 sand");
        player.setPos(8.5, 93, 8.5);
        for (int seed = 0; seed < 200; seed++) {
            command("fill -14 80 -14 29 80 29 air");
            settle(mix(seed * 31L + 7));
            var turtle = spawn(EntityTypes.TURTLE, 8.5, 80, 8.5, mix(seed));
            merge(turtle, "{home_pos:[I;8,80,8],has_egg:1b}");
            follow("lay", seed, turtle, 3000, seed < 40 ? 1 : 20);
            for (var at : BlockPos.betweenClosed(-14, 80, -14, 29, 80, 29)) if (world.getBlockState(at).is(Blocks.TURTLE_EGG))
                dump.printf("clutch %d %d,%d,%d %s%n", seed, at.getX(), at.getY(), at.getZ(), world.getBlockState(at));
        }
        // A strip of sand beside the home: how far away it still digs.
        for (int gap : new int[]{4, 8, 9, 10, 12}) for (int seed = 0; seed < 3; seed++) {
            command("fill -14 80 -14 29 80 29 air");
            command("fill -14 79 -14 29 79 29 stone");
            command("fill " + (8 + gap) + " 79 -14 " + (8 + gap) + " 79 29 sand");
            settle(7050 + seed);
            var turtle = spawn(EntityTypes.TURTLE, 8.5, 80, 8.5, seed * 123L);
            merge(turtle, "{home_pos:[I;8,80,8],has_egg:1b}");
            follow("strip" + gap, seed, turtle, 1500, 100);
        }
        command("fill -14 80 -14 29 80 29 air");
        // The last two start further west, to find how far it looks for water.
        for (int gap : new int[]{4, 12, 20, 23, 26}) for (int seed = 0; seed < 6; seed++) {
            command("fill -14 79 -14 29 79 29 sand");
            int from = gap > 20 ? 0 : 8;
            command("fill " + (from + gap) + " 77 -14 29 79 29 water");
            settle(7100 + seed);
            var turtle = spawn(EntityTypes.TURTLE, from + 0.5, 80, 8.5, seed * 123L);
            merge(turtle, "{home_pos:[I;" + from + ",80,8]" + (seed % 2 == 0 ? "" : ",Age:-24000") + "}");
            follow("water" + gap + (seed % 2 == 0 ? "" : "baby"), seed, turtle, 800, 40);
        }
        command("fill -14 77 -14 29 79 29 water");
        for (int away : new int[]{20, 62, 66, 100, 1000}) for (int seed = 0; seed < 12; seed++) {
            settle(7200 + seed);
            var turtle = spawn(EntityTypes.TURTLE, 8.5, 78, 8.5, seed * 123L);
            merge(turtle, "{home_pos:[I;" + (8 + away) + ",80,8]" + (seed % 4 == 3 ? ",has_egg:1b" : "") + "}");
            follow("far" + away + (seed % 4 == 3 ? "egg" : ""), seed, turtle, 1000, 40);
        }
        // Loaded on the last tick of childhood.
        for (int age : new int[]{-1, -2, 0}) {
            settle(6310);
            var turtle = spawn(EntityTypes.TURTLE, 8.5, 80, 8.5, 9);
            merge(turtle, "{Age:" + age + "}");
            for (int t = 1; t <= 4; t++) {
                tick();
                dump.printf("loaded %d %d %s %s%n", age, t, MobProbe.saveMob(world, turtle).get("Age"),
                    world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, MobProbe.PLOT).stream().map(i -> i.getItem().toString().replace(' ', '_')).toList());
            }
        }
        // A baby one tick from adulthood.
        for (boolean drops : new boolean[]{true, false}) {
            world.getGameRules().set(GameRules.MOB_DROPS, drops, world.getServer());
            settle(6300);
            var turtle = spawn(EntityTypes.TURTLE, 8.5, 80, 8.5, 9);
            turtle.setAge(-3);
            for (int t = 1; t <= 5; t++) {
                tick();
                dump.printf("grow %b %d %s %s%n", drops, t, MobProbe.saveMob(world, turtle).get("Age"), sounds());
            }
            for (var e : world.getAllEntities()) if (e != player && e != turtle)
                dump.printf("scute %b %s %s %s%n", drops, e, MobProbe.vector(e.position()), MobProbe.vector(e.getDeltaMovement()));
        }
        world.getGameRules().set(GameRules.MOB_DROPS, true, world.getServer());
    }

    /** Fills a sea three blocks deep, 160 blocks across, over a stone floor. */
    static void sea() {
        for (int x = -5; x <= 6; x++) for (int z = -5; z <= 6; z++) world.setChunkForced(x, z, true);
        for (int i = 0; i < 40; i++) tick();
        for (int x = -72; x < 88; x += 16) for (int z = -72; z < 88; z += 80) {
            command("fill " + x + " 75 " + z + " " + (x + 15) + " 76 " + (z + 79) + " stone");
            command("fill " + x + " 77 " + z + " " + (x + 15) + " 79 " + (z + 79) + " water");
            command("fill " + x + " 80 " + z + " " + (x + 15) + " 90 " + (z + 79) + " air");
        }
        for (var wall : List.of("-73 76 -72 -73 82 87", "88 76 -72 88 82 87", "-72 76 -73 87 82 -73", "-72 76 88 87 82 88"))
            command("fill " + wall + " glass");
    }

    static void turtleSea() throws Exception {
        biome("minecraft:beach");
        sea();
        player.setPos(8.5, 110, 8.5);
        for (int away : new int[]{0, 58, 70, 5000}) for (int seed = 0; seed < 12; seed++) {
            settle(7400 + seed);
            for (var entity : world.getEntities((Entity) null, new AABB(-100, 60, -100, 100, 120, 100), e -> e != player)) entity.discard();
            var turtle = spawn(EntityTypes.TURTLE, 8.5, 78, 8.5, seed * 123L);
            merge(turtle, "{home_pos:[I;" + (8 + away) + ",80,8]}");
            follow("sea" + away, seed, turtle, 1000, 100);
        }
        for (int seed = 0; seed < 8; seed++) {
            settle(7450 + seed);
            var turtle = spawn(EntityTypes.TURTLE, 8.5, 78, 8.5, seed * 123L);
            merge(turtle, "{home_pos:[I;60,80,8],has_egg:1b}");
            follow("seaegg", seed, turtle, 1000, 100);
        }
    }

    /** Holds a turtle in place and lists each hop it plans, to see when it turns for home. */
    static void turtleHoming() throws Exception {
        biome("minecraft:beach");
        sea();
        player.setPos(8.5, 110, 8.5);
        for (int away : new int[]{60, 63, 64, 65, 66, 70, 200}) for (boolean young : new boolean[]{false, true}) {
            if (young && away != 200) continue;
            settle(7500 + away);
            var turtles = new ArrayList<Mob>();
            // Eight blocks apart, so they don't jostle. Hops are given from the turtle.
            int count = away == 200 && !young ? 400 : 24;
            for (int i = 0; i < count; i++) {
                int x = 7 * (i % 20) - 60, z = 7 * (i / 20) - 60;
                var turtle = spawn(EntityTypes.TURTLE, x + 0.5, 78, z + 0.5, mix(i));
                merge(turtle, "{home_pos:[I;" + (x + away) + ",78," + z + "]" + (young ? ",Age:-24000" : "") + "}");
                turtles.add(turtle);
            }
            for (int t = 1; t <= 6000; t++) {
                tick();
                if (t % 60 == 59) for (int i = 0; i < count; i++) {
                    var turtle = turtles.get(i);
                    int x = 7 * (i % 20) - 60, z = 7 * (i / 20) - 60;
                    var at = turtle.getNavigation().getTargetPos();
                    boolean idle = at == null || turtle.getNavigation().isDone();
                    dump.printf("homing %d %b %d %d %s%n", away, young, i, t, idle ? "-" : at.getX() - x + "," + (at.getY() - 78) + "," + (at.getZ() - z));
                    turtle.getNavigation().stop();
                    turtle.setPos(x + 0.5, 78, z + 0.5);
                    turtle.setDeltaMovement(Vec3.ZERO);
                }
                client.events.clear();
            }
        }
    }

    /** Leaps, boats, toys and grudges, with a player close by. */
    static void dolphinPlay() throws Exception {
        biome("minecraft:ocean");
        deepSea();
        world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
        player.setPos(8.5, 96, 8.5);
        for (int seed = 0; seed < 40; seed++) {
            settle(8050 + seed);
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 77, 8.5, seed * 123L);
            for (int t = 1; t <= 500; t++) {
                tick();
                var heard = heard();
                if (dolphin.getY() > 79.5 || heard.contains("jump")) dump.printf("leap %d %d %s %s %.3f %.3f %b %s%n", seed, t, MobProbe.vector(dolphin.position()),
                    MobProbe.vector(dolphin.getDeltaMovement()), dolphin.getXRot(), dolphin.getYRot(), dolphin.isInWater(), heard);
            }
        }
        for (int seed = 0; seed < 10; seed++) {
            settle(8400 + seed);
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 76, 8.5, seed * 123L);
            var boat = EntityTypes.OAK_BOAT.create(world, EntitySpawnReason.COMMAND);
            boat.setPos(11.5, 79.6, 8.5);
            world.addFreshEntity(boat);
            player.setPos(11.5, 80, 8.5);
            boolean rides = player.startRiding(boat, true, false);
            for (int t = 1; t <= 300; t++) {
                double a = t * 0.02;
                boat.setPos(8.5 + 3 * Math.cos(a), 79.6, 8.5 + 3 * Math.sin(a));
                if (seed < 8) {
                    player.connection.handlePlayerInput(new net.minecraft.network.protocol.game.ServerboundPlayerInputPacket(
                        new net.minecraft.world.entity.player.Input(true, false, false, false, false, false, false)));
                    player.zza = 1;
                }
                tick();
                if (t % 10 == 0) dump.printf("boat %b %d %d %s %.3f %b %.2f%n", seed < 8, seed, t, MobProbe.vector(dolphin.position()), Math.sqrt(dolphin.distanceToSqr(boat)), rides && player.getVehicle() == boat, player.zza);
                heard();
            }
            player.stopRiding();
            player.zza = 0;
            player.setPos(8.5, 96, 8.5);
        }
        for (int seed = 0; seed < 12; seed++) {
            settle(8500 + seed);
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 77, 8.5, seed * 123L);
            var toy = new net.minecraft.world.entity.item.ItemEntity(world, 13.5, 77, 8.5, new ItemStack(Items.STICK, 3));
            toy.setPickUpDelay(0);
            world.addFreshEntity(toy);
            String last = "";
            for (int t = 1; t <= 400; t++) {
                tick();
                var items = world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, new AABB(-72, 60, -72, 88, 100, 88));
                var now = dolphin.getMainHandItem() + "|" + items.stream().map(i -> i.getItem().toString()).collect(java.util.stream.Collectors.joining(","));
                var heard = sounds();
                if (t % 20 == 0 || !now.equals(last) || heard.contains("play")) dump.printf("toy %d %d %s %.2f %s %s %s%n", seed, t, MobProbe.vector(dolphin.position()), dolphin.getYRot(), now.replace(' ', '_'),
                    items.isEmpty() ? "-" : MobProbe.vector(items.get(0).position()) + "~" + MobProbe.vector(items.get(0).getDeltaMovement()) + "~" + items.get(0).hasPickUpDelay(), heard);
                last = now;
            }
        }
        for (int seed = 0; seed < 6; seed++) {
            settle(8700 + seed);
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 77, 8.5, seed * 123L);
            var friend = spawn(EntityTypes.DOLPHIN, 5.5, 77, 8.5, seed * 321L);
            player.setPos(11.5, 77, 8.5);
            player.setHealth(20);
            tick();
            dolphin.hurtServer(world, dolphin.damageSources().playerAttack(player), 1);
            dump.printf("grudge %d %s %s %s%n", seed, dolphin.getLastHurtByMob() == player, player.gameMode(), world.getDifficulty());
            float before = player.getHealth();
            for (int t = 1; t <= 200; t++) {
                tick();
                player.doTick();
                var heard = heard();
                if (player.getHealth() != before || t % 20 == 0) dump.printf("struck %d %d %.3f %.3f %.1f %b,%b %s%n", seed, t, Math.sqrt(dolphin.distanceToSqr(player)),
                    Math.sqrt(friend.distanceToSqr(player)), player.getHealth(), dolphin.getTarget() == player, friend.getTarget() == player, heard);
                before = player.getHealth();
                player.setPos(11.5, 77, 8.5);
            }
            player.setHealth(20);
            player.setPos(8.5, 96, 8.5);
        }
    }

    static String shell(Mob mob) throws Exception {
        var nbt = MobProbe.saveMob(world, mob);
        return "owner=" + nbt.contains("Owner") + ",sitting=" + nbt.get("Sitting") + ",equipment=" + nbt.get("equipment") + ",persistent=" + nbt.get("PersistenceRequired")
            + ",health=" + mob.getHealth() + ",armor=" + mob.getArmorValue() + ",age=" + nbt.get("Age") + ",love=" + nbt.get("InLove");
    }

    /** A swimmer who strikes a dolphin beside another, then how often they leap when left alone. */
    static void dolphinGrudge() throws Exception {
        biome("minecraft:ocean");
        deepSea();
        world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
        for (int t = 0; t < 80; t++) { tick(); player.doTick(); }
        for (int seed = 0; seed < 12; seed++) {
            settle(8800 + seed);
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 74, 8.5, seed * 123L);
            var friend = spawn(EntityTypes.DOLPHIN, 5.5, 74, 8.5, seed * 321L);
            player.setPos(11.5, 74, 8.5);
            tick();
            dolphin.hurtServer(world, dolphin.damageSources().playerAttack(player), 1);
            for (int t = 1; t <= 200; t++) {
                player.setHealth(20);
                player.setAirSupply(300);
                tick();
                player.doTick();
                float health = player.getHealth();
                if (health < 20 || t % 10 == 0) dump.printf("struck %d %d %.3f %.3f %.1f %b,%b%n", seed, t, dolphin.distanceTo(player),
                    friend.distanceTo(player), health, dolphin.getTarget() == player, friend.getTarget() == player);
                player.setPos(11.5, 74, 8.5);
            }
            player.setPos(8.5, 96, 8.5);
        }
        for (int seed = 0; seed < 30; seed++) {
            settle(8900 + seed);
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 78.5, 8.5, seed * 123L);
            int near = 0, leaps = 0;
            for (int t = 1; t <= 500; t++) {
                if (dolphin.isInWater() && dolphin.getY() >= 79) near++;
                double rise = dolphin.getDeltaMovement().y;
                tick();
                if (dolphin.getDeltaMovement().y > rise + 0.4) {
                    leaps++;
                    dump.printf("launch %d %d %s %s %.3f %.3f%n", seed, t, MobProbe.vector(dolphin.position()), MobProbe.vector(dolphin.getDeltaMovement()), dolphin.getYRot(), dolphin.getXRot());
                }
            }
            dump.printf("leaps %d %d %d%n", seed, near, leaps);
        }
    }

    /** Who a struck dolphin is after, what ends it, and who gets its grace meanwhile. */
    static void dolphinAnger() throws Exception {
        biome("minecraft:ocean");
        deepSea();
        world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
        for (int t = 0; t < 80; t++) { tick(); player.doTick(); }
        // How long a grudge lasts varies most near a bystander, too much for a dozen to settle its mean.
        for (String how : List.of("still", "swim", "pod-swim", "pod-still", "bystander", "far20", "creative", "peaceful")) for (int seed = 0; seed < (how.equals("bystander") ? 96 : how.endsWith("still") ? 48 : 12); seed++) {
            settle(8950 + seed);
            var other = new Listener().join(world, "Bystander");
            other.setNoGravity(true);
            other.setPos(8.5, 96, 8.5);
            world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
            player.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);
            player.setPos(14.5, 74, 8.5);
            for (int i = 0; i < 70; i++) { other.doTick(); tick(); }
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 74, 8.5, seed * 123L);
            var friend = how.startsWith("pod") ? spawn(EntityTypes.DOLPHIN, 5.5, 74, 8.5, seed * 321L) : null;
            tick();
            dolphin.hurtServer(world, dolphin.damageSources().playerAttack(player), 1);
            String last = "";
            int angry = 0, mine = 0, later = 0, calm = 0, theirs = 0, bites = 0, bitten = 0;
            for (int t = 1; t <= 400; t++) {
                double x = 14.5, z = 8.5;
                if (how.endsWith("swim")) { x = dolphin.getX() + 6 * Math.sin(t * 0.03); z = dolphin.getZ() + 6 * Math.cos(t * 0.03); }
                if (how.startsWith("far") && t > 40) x = dolphin.getX() + Integer.parseInt(how.substring(3));
                if (how.equals("creative") && t == 40) player.setGameMode(net.minecraft.world.level.GameType.CREATIVE);
                if (how.equals("peaceful") && t == 40) world.getServer().setDifficulty(net.minecraft.world.Difficulty.PEACEFUL, true);
                boolean swims = how.endsWith("swim");
                player.setPos(x, swims ? dolphin.getY() : 74, z);
                player.setSwimming(swims);
                if (how.equals("bystander")) other.setPos(dolphin.getX() + 5 * Math.sin(t * 0.03), dolphin.getY(), dolphin.getZ() + 5 * Math.cos(t * 0.03));
                other.setSwimming(how.equals("bystander"));
                for (var p : List.of(player, other)) { p.removeAllEffects(); p.setHealth(20); p.setAirSupply(300); }
                boolean cross = dolphin.getTarget() == player;
                tick();
                boolean grace = player.hasEffect(net.minecraft.world.effect.MobEffects.DOLPHINS_GRACE);
                if (cross) { angry++; if (grace) mine++; } else { calm++; if (grace) later++; }
                if (other.hasEffect(net.minecraft.world.effect.MobEffects.DOLPHINS_GRACE)) theirs++;
                if (player.getHealth() < 20) bites++;
                if (other.getHealth() < 20) bitten++;
                player.doTick();
                other.doTick();
                var now = (dolphin.getTarget() == null ? "none" : dolphin.getTarget() == player ? "attacker" : "other")
                    + " " + (friend == null ? "-" : friend.getTarget() == null ? "none" : friend.getTarget() == player ? "attacker" : "other");
                if (!now.equals(last) || t % 80 == 0) dump.printf("anger %s %d %d %s %.2f %.2f%n", how, seed, t, now, dolphin.distanceTo(player), friend == null ? 0. : friend.distanceTo(player));
                last = now;
            }
            dump.printf("angered %s %d angry=%d grace=%d calm=%d grace=%d bystander=%d bites=%d,%d%n", how, seed, angry, mine, calm, later, theirs, bites, bitten);
            other.connection.onDisconnect(new net.minecraft.network.DisconnectionDetails(net.minecraft.network.chat.Component.empty()));
        }
        world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
        // A toy already held, with and without a mind to throw it.
        for (boolean still : new boolean[]{true, false}) {
            settle(8990);
            player.setPos(8.5, 96, 8.5);
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 74, 8.5, 5);
            merge(dolphin, "{NoAI:" + (still ? 1 : 0) + "b,equipment:{mainhand:{id:\"minecraft:stick\",count:2}},drop_chances:{mainhand:2.0f}}");
            for (int t = 1; t <= 100; t++) {
                tick();
                var nbt = MobProbe.saveMob(world, dolphin);
                if (t < 4 || t == 100) dump.printf("held %b %d %s %s %s%n", still, t, dolphin.getMainHandItem().toString().replace(' ', '_'), nbt.get("equipment"), nbt.get("drop_chances"));
            }
        }
    }

    /** What Peaceful, dry land, daylight and a saddle do to a zombie nautilus. */
    static void undeadShells() throws Exception {
        biome("minecraft:ocean");
        deepSea();
        command("fill 0 90 0 20 90 20 stone");
        command("fill 40 90 0 60 90 20 stone");
        command("fill 40 95 0 60 95 20 stone");
        player.setPos(8.5, 100, 30.5);
        command("time set 6000");
        for (int i = 0; i < 20; i++) tick();
        var kinds = List.of(EntityTypes.ZOMBIE_NAUTILUS, EntityTypes.NAUTILUS);
        for (var type : kinds) for (String how : List.of("wild", "tame", "saddled", "ridden")) {
            world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
            settle(9700);
            var shell = shellOf(type, 8.5, 74, how, 5);
            if (how.equals("ridden")) { player.setPos(9.5, 74, 8.5); player.startRiding(shell, true, false); }
            tick();
            world.getServer().setDifficulty(net.minecraft.world.Difficulty.PEACEFUL, true);
            for (int t = 1; t <= 100; t++) tick();
            dump.printf("peaceful %s %s %b%n", name(shell), how, !shell.isRemoved());
            player.stopRiding();
            player.setPos(8.5, 100, 30.5);
        }
        world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
        for (String how : List.of("wild", "tame", "saddled", "armoured", "helmet", "roofed", "night", "wet", "noai", "alive")) for (int seed = 0; seed < 6; seed++) {
            command("time set " + (how.equals("night") ? 18000 : 6000));
            settle(9720 + seed);
            var shell = shellOf(how.equals("alive") ? EntityTypes.NAUTILUS : EntityTypes.ZOMBIE_NAUTILUS, how.equals("roofed") ? 50.5 : 10.5, how.equals("wet") ? 79 : 91, how, seed);
            if (how.equals("noai")) shell.setNoAi(true);
            int lit = -1;
            for (int t = 1; t <= 400 && shell.isAlive(); t++) {
                tick();
                if (lit < 0 && shell.isOnFire()) lit = t;
                if (t % 20 == 0 || t > 295 && t < 345) dump.printf("deck %s %d %d %d %.1f %d %b%n", how, seed, t, shell.getAirSupply(), shell.getHealth(), shell.getRemainingFireTicks(), shell.isOnFire());
            }
            dump.printf("lit %s %d %d %b %s%n", how, seed, lit, shell.isAlive(), shell.getItemBySlot(net.minecraft.world.entity.EquipmentSlot.BODY).toString().replace(' ', '_'));
        }
        command("time set 18000");
        // Wild swimmers can cross the whole pool. Twelve runs give a noisy mean
        // even with a saddle, which only limits travel after taming.
        for (var type : kinds) for (String how : List.of("wild", "tame", "saddled", "wild-saddled")) for (int seed = 0; seed < (how.startsWith("wild") ? 64 : 12); seed++) {
            settle(9740 + seed);
            var shell = shellOf(type, 8.5, 74, how, seed);
            player.setPos(8.5, 100, 8.5);
            double far = 0, farAcross = 0, travelled = 0;
            var last = shell.position();
            for (int t = 1; t <= 1200; t++) {
                tick();
                double x = shell.getX() - 8.5, y = shell.getY() - 74, z = shell.getZ() - 8.5;
                far = Math.max(far, Math.sqrt(x * x + y * y + z * z));
                farAcross = Math.max(farAcross, Math.hypot(x, z));
                travelled += shell.position().distanceTo(last);
                last = shell.position();
                if (t % 40 == 0) dump.printf("moor-at %s %s %d %d %s%n", name(shell), how, seed, t, MobProbe.vector(shell.position()));
            }
            dump.printf("moor %s %s %d %.3f %.3f %.3f%n", name(shell), how, seed, far, farAcross, travelled);
        }
        moorings();
    }

    /** Where the mooring lies after a move, a saddle, a ride or a lost saddle. */
    static void moorings() throws Exception {
        for (var type : List.of(EntityTypes.ZOMBIE_NAUTILUS, EntityTypes.NAUTILUS)) for (String how : List.of("tame-moved", "saddled-moved", "saddle-after", "ridden-over", "unsaddled")) for (int seed = 0; seed < 6; seed++) {
            settle(9780 + seed);
            var shell = shellOf(type, -30.5, 74, how.startsWith("tame") || how.equals("saddle-after") ? "tame" : "saddled", seed);
            for (int t = 1; t <= 10; t++) tick();
            player.setPos(8.5, 100, 8.5);
            if (how.equals("ridden-over")) {
                player.setPos(-29.5, 74, 8.5);
                player.startRiding(shell, true, false);
                for (int t = 1; t <= 10; t++) tick();
            }
            shell.setPos(8.5, 74, 8.5);
            if (how.equals("ridden-over")) for (int t = 1; t <= 10; t++) tick();
            player.stopRiding();
            player.setPos(8.5, 100, 8.5);
            if (how.equals("saddle-after")) shell.setItemSlot(net.minecraft.world.entity.EquipmentSlot.SADDLE, new ItemStack(Items.SADDLE));
            if (how.equals("unsaddled")) shell.setItemSlot(net.minecraft.world.entity.EquipmentSlot.SADDLE, ItemStack.EMPTY);
            for (int t = 1; t <= 1200; t++) {
                tick();
                if (t % 100 == 0) dump.printf("mooring %s %s %d %d %s%n", name(shell), how, seed, t, MobProbe.vector(shell.position()));
            }
        }
    }

    static net.minecraft.world.entity.TamableAnimal shellOf(EntityType<? extends Mob> type, double x, double y, String how, long seed) {
        var shell = (net.minecraft.world.entity.TamableAnimal) spawn(type, x, y, 8.5, seed * 123L);
        if (!how.startsWith("wild")) shell.tame(player);
        if (List.of("saddled", "wild-saddled", "ridden").contains(how)) shell.setItemSlot(net.minecraft.world.entity.EquipmentSlot.SADDLE, new ItemStack(Items.SADDLE));
        if (how.equals("armoured")) shell.setItemSlot(net.minecraft.world.entity.EquipmentSlot.BODY, new ItemStack(Items.IRON_NAUTILUS_ARMOR));
        if (how.equals("helmet")) shell.setItemSlot(net.minecraft.world.entity.EquipmentSlot.HEAD, new ItemStack(Items.IRON_HELMET));
        return shell;
    }

    /** Who eats what at which age, and whose spawn egg makes a baby. */
    static void feeding() throws Exception {
        biome("minecraft:ocean");
        deepSea();
        world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
        player.setPos(9.5, 74, 8.5);
        for (var type : List.of(EntityTypes.NAUTILUS, EntityTypes.ZOMBIE_NAUTILUS)) for (boolean tame : new boolean[]{false, true}) for (int age : new int[]{-24000, -100, 0})
            for (var item : List.of(Items.PUFFERFISH, Items.PUFFERFISH_BUCKET, Items.COD, Items.SADDLE, Items.IRON_NAUTILUS_ARMOR)) {
                settle(9850);
                var shell = shellOf(type, 8.5, 74, tame ? "tame" : "wild", 5);
                shell.setAge(age);
                for (int go = 1; go <= (item == Items.PUFFERFISH ? 12 : 2); go++) offer(shell, item, (tame ? "tame " : "wild ") + age + " " + go, "");
            }
        for (String state : List.of("{has_egg:1b}", "{has_egg:0b}", "{has_egg:1b,Age:-24000}", "{has_egg:1b,Age:6000}")) {
            settle(9860);
            var turtle = spawn(EntityTypes.TURTLE, 8.5, 74, 8.5, 5);
            merge(turtle, state);
            offer(turtle, Items.SEAGRASS, state, " egg=" + MobProbe.saveMob(world, turtle).get("has_egg"));
        }
        for (String state : List.of("{Brain:{memories:{\"minecraft:is_pregnant\":{value:{}}}}}", "{}")) {
            settle(9870);
            var frog = spawn(EntityTypes.FROG, 8.5, 74, 8.5, 5);
            merge(frog, state);
            offer(frog, Items.SLIME_BALL, state.length() > 2 ? "pregnant" : "plain", "");
        }
        // Growing up from the last tick before it.
        for (var type : List.<EntityType<? extends Mob>>of(EntityTypes.TADPOLE, EntityTypes.TURTLE, EntityTypes.DOLPHIN, EntityTypes.NAUTILUS)) for (int left : new int[]{2, 1, 0}) {
            settle(9880);
            var mob = spawn(type, 8.5, 74, 8.5, 5);
            merge(mob, "{Age:" + (type == EntityTypes.TADPOLE ? 24000 - left : -left) + "}");
            for (int t = 1; t <= 3; t++) {
                tick();
                var now = world.getEntities((Entity) null, new AABB(-72, 60, -72, 88, 100, 88), e -> e != player);
                dump.printf("grow %s %d %d %s%n", name(mob), left, t, now.stream().map(e -> name(e) + (e instanceof Mob m && m.isBaby() ? "-young" : "")
                    + (e instanceof net.minecraft.world.entity.item.ItemEntity i ? "-" + i.getItem().getItem() : "")).toList().toString().replace(" ", ""));
            }
        }
        for (var type : BuiltInRegistries.ENTITY_TYPE) {
            var egg = BuiltInRegistries.ITEM.getOptional(Identifier.parse("minecraft:" + BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath() + "_spawn_egg"));
            if (egg.isEmpty()) continue;
            settle(9890);
            if (!(type.create(world, EntitySpawnReason.COMMAND) instanceof Mob mob)) continue;
            mob.setPos(8.5, 90, 8.5);
            // A llama without a strength can't hold its own pack.
            mob.finalizeSpawn(world, world.getCurrentDifficultyAt(mob.blockPosition()), EntitySpawnReason.COMMAND, null);
            mob.setNoAi(true);
            mob.setBaby(false);
            if (!world.addFreshEntity(mob)) continue;
            player.setPos(9.5, 90, 8.5);
            player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(egg.get(), 3));
            net.minecraft.world.InteractionResult result;
            try {
                result = mob.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
            } catch (IllegalArgumentException refused) {
                dump.printf("egg %s refused%n", name(mob));
                continue;
            }
            var young = world.getEntities((Entity) null, new AABB(-72, 60, -72, 88, 120, 88), e -> e != player && e != mob && e.getType() == type);
            dump.printf("egg %s %s %d %s%n", name(mob), result.getClass().getSimpleName(), player.getMainHandItem().getCount(),
                young.stream().map(e -> e instanceof Mob m && m.isBaby() ? "young" : "adult").toList());
            player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
        }
    }

    static void offer(Mob mob, net.minecraft.world.item.Item item, String label, String more) {
        player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(item, item == Items.PUFFERFISH_BUCKET ? 1 : 4));
        client.events.clear();
        var result = mob.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
        var nbt = MobProbe.saveMob(world, mob);
        dump.printf("offer %s %s %s %s %s age=%s love=%s owner=%b persistent=%s equipment=%s%s %s riding=%b%n", name(mob), label.replace(' ', '/'), BuiltInRegistries.ITEM.getKey(item).getPath(), result.getClass().getSimpleName(),
            player.getMainHandItem().toString().replace(' ', '_'), nbt.get("Age"), nbt.get("InLove"), nbt.contains("Owner"), nbt.get("PersistenceRequired"), nbt.get("equipment"), more, client.events.toString().replace(' ', '_'), player.isPassenger());
        player.stopRiding();
        player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
    }

    static EmbeddedChannel wire;

    // Exercise the normal server connection and player tick with a packet
    // client on the same thread. The client reports each step of its boat.
    static ServerPlayer joinDriver() {
        var server = world.getServer();
        var profile = new com.mojang.authlib.GameProfile(java.util.UUID.randomUUID(), "Driver");
        var driver = new ServerPlayer(server, world, profile, net.minecraft.server.level.ClientInformation.createDefault());
        // On a busy host a course can outlast the connection timeout.
        var link = new Connection(PacketFlow.SERVERBOUND) {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet, io.netty.channel.ChannelFutureListener listener, boolean flush) {
                if (packet instanceof net.minecraft.network.protocol.common.ClientboundKeepAlivePacket ping) {
                    wire.writeInbound(new net.minecraft.network.protocol.common.ServerboundKeepAlivePacket(ping.getId()));
                } else super.send(packet, listener, flush);
            }
        };
        wire = new EmbeddedChannel(new io.netty.channel.ChannelInitializer<io.netty.channel.Channel>() {
            protected void initChannel(io.netty.channel.Channel channel) {
                Connection.configureInMemoryPipeline(channel.pipeline(), PacketFlow.SERVERBOUND);
                link.configurePacketHandler(channel.pipeline());
            }
        });
        link.setupOutboundProtocol(GameProtocols.CLIENTBOUND_TEMPLATE.bind(RegistryFriendlyByteBuf.decorator(world.registryAccess())));
        server.getPlayerList().placeNewPlayer(link, driver, net.minecraft.server.network.CommonListenerCookie.createInitial(profile, false));
        driver.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);
        wire.writeInbound(new ServerboundPlayerLoadedPacket());
        return driver;
    }

    static void driverTick() throws Exception {
        StandProbe.MinecraftClock.advance(world);
        wire.writeInbound(ServerboundClientTickEndPacket.INSTANCE);
        tick();
        player.connection.tick();
        wire.runPendingTasks();
        while (wire.readOutbound() != null) {}
        if (!wire.isActive()) throw new IllegalStateException("driver disconnected");
    }

    static void boats() throws Exception {
        biome("minecraft:ocean");
        deepSea();
        for (String mode : List.of("row", "coast", "far", "stop", "slow", "wait", "idle", "leave", "near", "reverse", "fast")) {
            for (int seed = 0; seed < 48; seed++) {
                settle(27000 + seed);
                var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 78, 8.5, seed * 123L);
                var boat = EntityTypes.OAK_BOAT.create(world, EntitySpawnReason.COMMAND);
                double start = mode.equals("far") ? 14.5 : mode.equals("near") ? 13.5 : 10.5;
                boat.setPos(start, 79.6, 8.5);
                boat.setYRot(-90);
                world.addFreshEntity(boat);
                player.setPos(start, 80, 8.5);
                player.setYRot(-90);
                player.startRiding(boat, true, false);
                StandProbe.accept(player);
                player.connection.tick();
                for (int t = 1; t <= 120; t++) {
                    boolean row = !mode.equals("coast") && !mode.equals("idle") && !(mode.equals("stop") && t > 60)
                        && !(mode.equals("wait") && t <= 40);
                    if (mode.equals("leave") && t == 61) player.stopRiding();
                    boolean aboard = !mode.equals("leave") || t <= 60;
                    double speed = mode.equals("slow") ? 0.1 : mode.equals("fast") ? 0.4 : mode.equals("idle") ? 0 : 0.2;
                    double x = start + speed * Math.max(0, t - (mode.equals("wait") ? 40 : 0));
                    if (mode.equals("stop") && t > 60) x = start + 12;
                    if (mode.equals("reverse")) x = start - speed * t;
                    if (aboard) {
                        wire.writeInbound(new ServerboundPlayerInputPacket(
                            new net.minecraft.world.entity.player.Input(row, false, false, false, false, false, false)));
                        wire.writeInbound(new ServerboundPaddleBoatPacket(row, row));
                        wire.writeInbound(new ServerboundMoveVehiclePacket(net.minecraft.core.PositionAndRotation.of(
                            new Vec3(x, 79.6, 8.5), -90, 0), false));
                    }
                    driverTick();
                    if (aboard && player.getVehicle() != boat)
                        throw new IllegalStateException("lost driver " + mode + " " + seed + " " + t);
                    if (t % 10 == 0) dump.printf("boat %s %d %d %s %.2f %b %.2f%n", mode, seed, t, MobProbe.vector(dolphin.position()), dolphin.distanceTo(boat), player.getVehicle() == boat, boat.getX());
                }
                player.stopRiding();
                player.setPos(8.5, 96, 8.5);
            }
        }
    }

    static void hunt() throws Exception {
        biome("minecraft:ocean");
        deepSea();
        player.setPos(8.5, 96, 8.5);
        for (String mode : List.of("wild", "tame", "young", "undead", "undead_inflated", "inflated", "near", "peaceful", "cod")) {
            world.getServer().setDifficulty(mode.equals("peaceful") ? net.minecraft.world.Difficulty.PEACEFUL : net.minecraft.world.Difficulty.NORMAL, true);
            for (int seed = 0; seed < 48; seed++) {
                settle(22000 + seed);
                var shell = mode.startsWith("undead") ? spawn(EntityTypes.ZOMBIE_NAUTILUS, 8.5, 74, 8.5, seed * 123L)
                    : spawn(EntityTypes.NAUTILUS, 8.5, 74, 8.5, seed * 123L);
                if (mode.equals("tame")) shell.tame(player);
                if (mode.equals("young")) shell.setAge(-5000);
                double x = mode.equals("near") ? 10.5 : 14.5;
                var prey = mode.equals("cod") ? spawn(EntityTypes.COD, x, 74, 8.5, seed)
                    : spawn(EntityTypes.PUFFERFISH, x, 74, 8.5, seed);
                if (mode.endsWith("inflated")) ((net.minecraft.world.entity.animal.fish.Pufferfish) prey).setPuffState(2);
                if (!shell.hasLineOfSight(prey)) throw new IllegalStateException("prey out of sight");
                double travel = 0;
                int dash = 0, hit = 0, target = 0;
                for (int t = 1; t <= 600; t++) {
                    travel += shell.getDeltaMovement().length();
                    StandProbe.MinecraftClock.advance(world);
                    tick();
                    player.connection.tick();
                    StandProbe.accept(player);
                    if (sounds().contains("dash") && dash == 0) dash = t;
                    if (shell.getTarget() == prey && target == 0) target = t;
                    if (prey.getHealth() < prey.getMaxHealth()) { hit = t; break; }
                }
                dump.printf("hunt %s %d %d %d %.1f %.1f %d %.2f%n", mode, seed, dash, hit, prey.getHealth(), shell.getHealth(), target, travel);
            }
        }
    }

    static void nautiluses() throws Exception {
        biome("minecraft:ocean");
        deepSea();
        world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
        player.setPos(8.5, 96, 8.5);
        for (int seed = 0; seed < 16; seed++) {
            settle(9000 + seed);
            var nautilus = spawn(EntityTypes.NAUTILUS, 8.5, 74, 8.5, seed * 123L);
            for (int t = 1; t <= 600; t++) {
                tick();
                var heard = sounds();
                if (t % 10 == 0 || heard.contains("dash")) dump.printf("idle %d %d %s %d %s%n", seed, t, MobProbe.vector(nautilus.position()), nautilus.getAirSupply(), heard);
            }
        }
        // How many fish it takes, and what one does afterwards.
        int[] tries = new int[12];
        for (int seed = 0; seed < 200; seed++) {
            settle(9100 + seed);
            var nautilus = (net.minecraft.world.entity.TamableAnimal) spawn(EntityTypes.NAUTILUS, 8.5, 74, 8.5, seed * 123L);
            player.setPos(9.5, 74, 8.5);
            int fed = 0;
            while (!nautilus.isTame() && fed < 60) {
                player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(seed == 1 ? Items.PUFFERFISH_BUCKET : Items.PUFFERFISH, seed == 1 ? 1 : 3));
                var result = nautilus.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
                fed++;
                if (seed < 3) dump.printf("tame %d %d %s %s %s %s %s%n", seed, fed, result.getClass().getSimpleName(), player.getMainHandItem().toString().replace(' ', '_'), shell(nautilus), sounds(),
                    client.events.toString().replace(' ', '_'));
                client.events.clear();
            }
            tries[Math.min(fed, 11)]++;
            if (seed >= 3) continue;
            for (var item : List.of(Items.COD, Items.KELP, Items.PUFFERFISH, Items.AIR)) for (float health : new float[]{15, 5}) {
                nautilus.setHealth(health);
                player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(item, 4));
                var result = nautilus.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
                dump.printf("fed %d %s %.0f %s %d %s %s riding=%b%n", seed, BuiltInRegistries.ITEM.getKey(item).getPath(), health, result.getClass().getSimpleName(), player.getMainHandItem().getCount(), shell(nautilus), sounds(), player.isPassenger());
                player.stopRiding();
            }
            for (var item : List.of(Items.SADDLE, Items.COPPER_NAUTILUS_ARMOR, Items.IRON_NAUTILUS_ARMOR, Items.DIAMOND_NAUTILUS_ARMOR, Items.SHEARS, Items.SHEARS, Items.AIR)) {
                player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(item));
                if (item == Items.SHEARS) player.setShiftKeyDown(true);
                var result = nautilus.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
                var heard = sounds();
                tick();
                player.setShiftKeyDown(false);
                dump.printf("gear %d %s %s %s %s %s %s riding=%b effects=%s%n", seed, BuiltInRegistries.ITEM.getKey(item).getPath(), result.getClass().getSimpleName(), player.getMainHandItem(), shell(nautilus), heard, sounds(), player.isPassenger(),
                    player.getActiveEffects().toString().replace(' ', '_'));
                player.stopRiding();
            }
            player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
            player.removeAllEffects();
        }
        dump.printf("tries %s%n", java.util.Arrays.toString(tries).replace(" ", ""));
        // A pair, one owner.
        for (int seed = 0; seed < 8; seed++) {
            settle(9400 + seed);
            var a = (net.minecraft.world.entity.TamableAnimal) spawn(EntityTypes.NAUTILUS, 6.5, 74, 8.5, seed * 123L);
            var b = (net.minecraft.world.entity.TamableAnimal) spawn(EntityTypes.NAUTILUS, 9.5, 74, 8.5, seed * 321L);
            if (seed < 6) { a.tame(player); b.tame(player); }
            a.setHealth(15); b.setHealth(15);
            tick();
            feed(a, Items.COD);
            feed(b, Items.COD);
            dump.printf("court %d %s | %s%n", seed, shell(a), shell(b));
            for (int t = 1; t <= 400; t++) {
                tick();
                var young = world.getEntitiesOfClass(net.minecraft.world.entity.animal.nautilus.Nautilus.class, new AABB(-72, 60, -72, 88, 100, 88), m -> m.isBaby());
                if (!young.isEmpty()) { dump.printf("young %d %d %s%n", seed, t, shell(young.get(0))); break; }
            }
        }
        // Fights: a pufferfish close by, and a player who hits it.
        for (int seed = 0; seed < 8; seed++) {
            settle(9500 + seed);
            var nautilus = spawn(EntityTypes.NAUTILUS, 8.5, 74, 8.5, seed * 123L);
            var prey = spawn(EntityTypes.PUFFERFISH, 13.5, 74, 8.5, seed * 321L);
            for (int t = 1; t <= 400 && prey.isAlive(); t++) {
                float health = prey.getHealth();
                tick();
                var heard = sounds();
                if (t % 20 == 0 || prey.getHealth() != health || heard.contains("dash")) dump.printf("hunt %d %d %s %s %.3f %.1f %s%n", seed, t, MobProbe.vector(nautilus.position()), MobProbe.vector(nautilus.getDeltaMovement()),
                    nautilus.distanceTo(prey), prey.getHealth(), heard);
            }
        }
        for (int seed = 0; seed < 8; seed++) {
            settle(9600 + seed);
            var nautilus = (net.minecraft.world.entity.TamableAnimal) spawn(EntityTypes.NAUTILUS, 8.5, 74, 8.5, seed * 123L);
            if (seed >= 6) nautilus.tame(player);
            player.setPos(12.5, 74, 8.5);
            player.setHealth(20);
            tick();
            nautilus.hurtServer(world, nautilus.damageSources().playerAttack(player), 1);
            for (int t = 1; t <= 300; t++) {
                float health = player.getHealth();
                // Drowning would swallow some of the hits.
                player.setAirSupply(player.getMaxAirSupply());
                tick();
                player.doTick();
                var heard = sounds();
                if (t % 20 == 0 || player.getHealth() != health || heard.contains("dash")) dump.printf("fight %d %d %s %s %.3f %.1f %s%n", seed, t, MobProbe.vector(nautilus.position()), MobProbe.vector(nautilus.getDeltaMovement()),
                    nautilus.distanceTo(player), player.getHealth(), heard);
                player.setHealth(20);
                player.setPos(12.5, 74, 8.5);
            }
            player.setPos(8.5, 96, 8.5);
        }
        // Following fish, following its owner, and out of the water.
        for (String how : List.of("tempt", "owner", "saddled")) for (int seed = 0; seed < 4; seed++) {
            settle(9700 + seed);
            var nautilus = (net.minecraft.world.entity.TamableAnimal) spawn(EntityTypes.NAUTILUS, 8.5, 74, 8.5, seed * 123L);
            if (!how.equals("tempt")) nautilus.tame(player);
            if (how.equals("saddled")) nautilus.setItemSlot(net.minecraft.world.entity.EquipmentSlot.SADDLE, new ItemStack(Items.SADDLE));
            else if (how.equals("tempt")) player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.COD));
            player.setPos(17.5, 74, 8.5);
            for (int t = 1; t <= 300; t++) {
                tick();
                if (t % 10 == 0) dump.printf("%s %d %d %s %.3f%n", how, seed, t, MobProbe.vector(nautilus.position()), nautilus.distanceTo(player));
            }
            player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
        }
        player.setPos(8.5, 96, 8.5);
        command("fill 0 90 0 20 90 20 stone");
        for (int seed = 0; seed < 3; seed++) {
            settle(9800 + seed);
            var nautilus = spawn(EntityTypes.NAUTILUS, 10.5, 91, 10.5, seed * 123L);
            for (int t = 1; t <= 400; t++) {
                tick();
                if (t % 5 == 0 || t < 30) dump.printf("deck %d %d %s %s %d %.1f %b %s%n", seed, t, MobProbe.vector(nautilus.position()), MobProbe.vector(nautilus.getDeltaMovement()),
                    nautilus.getAirSupply(), nautilus.getHealth(), nautilus.onGround(), sounds());
            }
        }
    }

    /** The coats, and what fish, gear and a rider do to the undead ones. */
    static void zombieNautiluses() throws Exception {
        deepSea();
        world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
        dump.printf("serializer %d%n", net.minecraft.network.syncher.EntityDataSerializers.getSerializedId(
            net.minecraft.network.syncher.EntityDataSerializers.ZOMBIE_NAUTILUS_VARIANT));
        for (String biome : List.of("minecraft:ocean", "minecraft:frozen_ocean", "minecraft:lukewarm_ocean", "minecraft:warm_ocean", "minecraft:river")) {
            biome(biome);
            for (var reason : List.of(EntitySpawnReason.NATURAL, EntitySpawnReason.COMMAND)) {
                var mob = (Mob) EntityTypes.ZOMBIE_NAUTILUS.create(world, reason);
                mob.setPos(8.5, 74, 8.5);
                mob.finalizeSpawn(world, world.getCurrentDifficultyAt(mob.blockPosition()), reason, null);
                dump.printf("coat %s %s %s%n", biome, reason, MobProbe.saveMob(world, mob).getStringOr("variant", "-"));
            }
        }
        biome("minecraft:ocean");
        MobProbe.steered = true;
        int[] tries = new int[12];
        for (int seed = 0; seed < 60; seed++) {
            settle(9950 + seed);
            var nautilus = (net.minecraft.world.entity.animal.nautilus.AbstractNautilus) spawn(EntityTypes.ZOMBIE_NAUTILUS, 8.5, 74, 8.5, seed * 123L);
            player.setPos(9.5, 74, 8.5);
            int fed = 0;
            while (!nautilus.isTame() && fed < 60) {
                player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.PUFFERFISH, 3));
                nautilus.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
                fed++;
            }
            tries[Math.min(fed, 11)]++;
            if (seed >= 2) continue;
            for (var item : List.of(Items.COD, Items.SADDLE, Items.IRON_NAUTILUS_ARMOR, Items.AIR)) {
                nautilus.setHealth(item == Items.COD ? 5 : 15);
                player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(item, item == Items.AIR ? 0 : 1));
                var result = nautilus.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
                dump.printf("undead %d %s %s %s %s riding=%b%n", seed, BuiltInRegistries.ITEM.getKey(item).getPath(), result.getClass().getSimpleName(), shell(nautilus), sounds(), player.isPassenger());
            }
            player.setYRot(-90);
            player.setXRot(0);
            for (int t = 1; t <= 60; t++) {
                player.zza = 1;
                player.setYRot(-90);
                if (t == 40) nautilus.onPlayerJump(100);
                tick();
                if (t % 5 == 0 || t > 38 && t < 48) dump.printf("ride undead%d %d %s %s %b %s%n", seed, t, MobProbe.vector(nautilus.position()), MobProbe.vector(nautilus.getDeltaMovement()), nautilus.isDashing(), sounds());
            }
            player.zza = 0;
            player.stopRiding();
        }
        dump.printf("tries %s%n", java.util.Arrays.toString(tries).replace(" ", ""));
    }

    /** Held keys on a saddled nautilus, tick by tick. */
    static void nautilusRides() throws Exception {
        biome("minecraft:ocean");
        deepSea();
        MobProbe.steered = true;
        command("fill 30 80 -20 60 80 20 stone");
        for (String how : List.of("forward", "back", "left", "up", "down", "idle", "dash", "dash-half", "dash-idle", "dash-down", "deck", "deck-dash", "breach")) {
            settle(9900);
            boolean dry = how.startsWith("deck");
            var nautilus = (net.minecraft.world.entity.animal.nautilus.AbstractNautilus) spawn(EntityTypes.NAUTILUS, dry ? 40.5 : 8.5, dry ? 81 : how.equals("breach") ? 78 : 74, 8.5, 5);
            nautilus.tame(player);
            nautilus.setItemSlot(net.minecraft.world.entity.EquipmentSlot.SADDLE, new ItemStack(Items.SADDLE));
            player.setAirSupply(200);
            player.setPos(nautilus.getX() + 1, nautilus.getY(), 8.5);
            tick();
            nautilus.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
            player.setYRot(-90);
            float pitch = how.equals("up") || how.equals("breach") ? -45 : how.contains("down") ? 45 : 0;
            player.setXRot(pitch);
            for (int t = 1; t <= 120; t++) {
                player.zza = how.contains("idle") ? 0 : how.equals("back") ? -1 : how.equals("left") ? 0 : 1;
                player.xxa = how.equals("left") ? 1 : 0;
                player.setYRot(-90);
                player.setXRot(pitch);
                if (how.startsWith("dash") || how.equals("deck-dash")) if (t == 30 || t == 40 || t == 90) nautilus.onPlayerJump(how.equals("dash-half") ? 30 : 100);
                tick();
                dump.printf("ride %s %d %s %s %.3f %.3f %b %s air=%d %s %s%n", how, t, MobProbe.vector(nautilus.position()), MobProbe.vector(nautilus.getDeltaMovement()),
                    nautilus.getYRot(), nautilus.getXRot(), nautilus.isDashing(), nautilus.isInWater(), player.getAirSupply(), MobProbe.vector(player.position()), sounds());
                if (t % 20 == 0) dump.printf("breath %s %d %s%n", how, t, player.getActiveEffects().toString().replace(' ', '_'));
            }
            player.zza = 0;
            player.xxa = 0;
            player.stopRiding();
            for (int t = 1; t <= 60; t++) { tick(); if (t % 10 == 0) dump.printf("after %s %d %s%n", how, t, player.getActiveEffects().toString().replace(' ', '_')); }
            player.removeAllEffects();
        }
    }

    /** Leads to a wreck: where the nearest one is, and how far the dolphin gets. Needs MOB_PROBE_BIOME=minecraft:ocean. */
    static void dolphinTreasure() throws Exception {
        deepSea();
        // A second sea around the wreck south of the first.
        for (int x = 0; x <= 7; x++) for (int z = 5; z <= 14; z++) world.setChunkForced(x, z, true);
        for (int i = 0; i < 40; i++) tick();
        command("fill 7 76 88 80 82 88 water");
        for (int x = 8; x < 96; x += 16) for (int z = 88; z < 216; z += 32) {
            command("fill " + x + " 66 " + z + " " + (x + 15) + " 66 " + (z + 31) + " stone");
            command("fill " + x + " 67 " + z + " " + (x + 15) + " 79 " + (z + 31) + " water");
        }
        for (var wall : List.of("7 66 88 7 82 216", "104 66 88 104 82 216", "7 66 216 104 82 216")) command("fill " + wall + " glass");
        var tag = net.minecraft.tags.StructureTags.DOLPHIN_LOCATED;
        for (int[] from : new int[][]{{48, 100}, {30, 60}, {48, 200}}) for (int seed = 0; seed < (from[1] == 100 ? 32 : 6); seed++) {
            settle(8800 + seed);
            for (var entity : world.getEntities((Entity) null, new AABB(-100, -70, -100, 216, 140, 316), e -> e != player)) entity.discard();
            var dolphin = spawn(EntityTypes.DOLPHIN, from[0] + 0.5, 74, from[1] + 0.5, seed * 123L);
            player.setPos(from[0] + 0.5, 96, from[1] + 0.5);
            dump.printf("wreck %d,%d %d %s%n", from[0], from[1], seed, world.findNearestMapStructure(tag, dolphin.blockPosition(), 50, false));
            tick();
            feed(dolphin, Items.COD);
            boolean led = true;
            for (int t = 1; t <= 900 && led; t++) {
                tick();
                player.setPos(dolphin.getX(), 96, dolphin.getZ());
                led = MobProbe.saveMob(world, dolphin).toString().contains("GotFish:1b");
                if (t % 10 == 0 || !led) dump.printf("guide %d,%d %d %d %s %s %b%n", from[0], from[1], seed, t, MobProbe.vector(dolphin.position()), bound(dolphin), led);
            }
        }
    }

    /** Zombies on a full clutch, and the sound of laying one. */
    static void turtleRaid() throws Exception {
        frogArena("stone");
        command("fill -14 79 -14 29 79 29 sand");
        player.setPos(8.5, 90, 8.5);
        command("time set 18000");
        world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
        var at = new BlockPos(8, 80, 8);
        var eggs = net.minecraft.world.level.block.state.properties.BlockStateProperties.EGGS;
        for (int seed = 0; seed < 8; seed++) {
            settle(8900 + seed);
            world.setBlock(at, Blocks.TURTLE_EGG.defaultBlockState().setValue(eggs, 4), 2);
            var zombie = spawn(EntityTypes.ZOMBIE, 14.5, 80, 8.5, seed * 123L);
            zombie.setBaby(false);
            var last = world.getBlockState(at);
            for (int t = 1; t <= 500 && !last.isAir(); t++) {
                tick();
                var now = world.getBlockState(at);
                if (now != last) dump.printf("clutch-raid %d %d %s %s%n", seed, t, now, sounds());
                else sounds();
                last = now;
            }
        }
        world.setBlock(at, Blocks.AIR.defaultBlockState(), 2);
        for (int seed = 0; seed < 4; seed++) {
            settle(8950 + seed);
            var turtle = spawn(EntityTypes.TURTLE, 8.5, 80, 8.5, seed * 123L);
            merge(turtle, "{home_pos:[I;8,80,8],has_egg:1b}");
            for (int t = 1; t <= 700; t++) {
                tick();
                var heard = sounds();
                if (heard.contains("lay")) { dump.printf("laid %d %d %s%n", seed, t, heard); break; }
            }
            command("fill -14 80 -14 29 80 29 air");
        }
        // How far a zombie hunts a baby turtle, and whether water hides it.
        command("fill 4 80 6 10 80 10 water");
        for (boolean wet : new boolean[]{true, false}) {
            settle(8960);
            var hunter = spawn(EntityTypes.ZOMBIE, -2.5, 80, 8.5, 5);
            var baby = spawn(EntityTypes.TURTLE, wet ? 7.5 : 2.5, 80, 8.5, 6);
            merge(baby, "{Age:-24000,home_pos:[I;8,80,8]}");
            baby.setNoAi(true);
            int hunted = -1;
            for (int t = 1; t <= 200 && hunted < 0; t++) { tick(); if (hunter.getTarget() == baby) hunted = t; }
            dump.printf("hunt-wet %b %b %d%n", wet, baby.isInWater(), hunted);
        }
        command("fill 4 80 6 10 80 10 air");
        for (var type : List.<EntityType<? extends Mob>>of(EntityTypes.ZOMBIE, EntityTypes.SKELETON)) for (int away : new int[]{5, 9, 12, 20, 30}) {
            settle(8970 + away);
            var hunter = spawn(type, -10.5, 80, 8.5, 5);
            var baby = spawn(EntityTypes.TURTLE, -10.5 + away, 80, 8.5, 6);
            merge(baby, "{Age:-24000,home_pos:[I;8,80,8]}");
            baby.setNoAi(true);
            int hunted = -1;
            for (int t = 1; t <= 400 && hunted < 0; t++) { tick(); if (hunter.getTarget() == baby) hunted = t; }
            dump.printf("hunt %s %d %d%n", name(hunter), away, hunted);
        }
    }

    static void deepSea() {
        sea();
        for (int x = -72; x < 88; x += 16) for (int z = -72; z < 88; z += 40) {
            command("fill " + x + " 66 " + z + " " + (x + 15) + " 66 " + (z + 39) + " stone");
            command("fill " + x + " 67 " + z + " " + (x + 15) + " 78 " + (z + 39) + " water");
        }
    }

    static String heard() {
        return java.util.Arrays.stream(sounds().split(";")).filter(e -> e.contains("dolphin") || e.startsWith("event"))
            .filter(e -> !e.contains("ambient")).collect(java.util.stream.Collectors.joining(";"));
    }

    static String grace() {
        var effect = player.getEffect(net.minecraft.world.effect.MobEffects.DOLPHINS_GRACE);
        return effect == null ? "-" : effect.getDuration() + "/" + effect.getAmplifier() + "/" + effect.isAmbient() + "/" + effect.isVisible();
    }

    static void dolphins() throws Exception {
        biome("minecraft:ocean");
        deepSea();
        // Close enough to keep it strolling, too far to be company.
        player.setPos(8.5, 96, 8.5);
        var moist = "Moistness";
        for (int seed = 0; seed < 128; seed++) {
            settle(18000 + seed);
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 74, 8.5, seed * 123L);
            for (int t = 1; t <= 600; t++) {
                tick();
                var heard = heard();
                if (t % 10 == 0 || !heard.isEmpty()) dump.printf("idle %d %d %s %b %d %s%n", seed, t, MobProbe.vector(dolphin.position()), dolphin.isInWater(), dolphin.getAirSupply(), heard);
            }
        }
        // Every tick of a few leaps out of the water.
        for (int seed = 0; seed < 12; seed++) {
            settle(8050 + seed);
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 78.5, 8.5, seed * 123L);
            for (int t = 1; t <= 400; t++) {
                tick();
                var heard = heard();
                if (dolphin.getY() > 79.2 || heard.contains("jump")) dump.printf("leap %d %d %s %s %.3f %s%n", seed, t, MobProbe.vector(dolphin.position()),
                    MobProbe.vector(dolphin.getDeltaMovement()), dolphin.getXRot(), heard);
            }
        }
        // Short of breath at the bottom.
        for (int air : new int[]{4800, 200, 139, 100, 20}) for (int seed = 0; seed < 4; seed++) {
            settle(8100 + seed);
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 68, 8.5, seed * 123L);
            dolphin.setAirSupply(air);
            for (int t = 1; t <= 200; t++) {
                tick();
                if (t % 5 == 0) dump.printf("breath %d %d %d %s %d %.1f%n", air, seed, t, MobProbe.vector(dolphin.position()), dolphin.getAirSupply(), dolphin.getHealth());
            }
        }
        // On a dry deck, a wet one and in the rain.
        command("fill 0 90 0 20 90 20 stone");
        for (String how : List.of("dry", "rain")) for (int seed = 0; seed < 4; seed++) {
            command("weather " + (how.equals("rain") ? "rain" : "clear"));
            for (int i = 0; i < 120; i++) tick();
            settle(8200 + seed);
            var dolphin = spawn(EntityTypes.DOLPHIN, 10.5, 91, 10.5, seed * 123L);
            merge(dolphin, "{Moistness:" + (seed == 0 ? 2400 : 30) + "}");
            for (int t = 1; t <= 100; t++) {
                tick();
                dump.printf("deck %s %d %d %s %s %s %d %.1f %b %s%n", how, seed, t, MobProbe.vector(dolphin.position()), MobProbe.vector(dolphin.getDeltaMovement()),
                    MobProbe.saveMob(world, dolphin).get(moist), dolphin.getAirSupply(), dolphin.getHealth(), dolphin.onGround(), heard());
            }
        }
        command("weather clear");
        for (int i = 0; i < 120; i++) tick();
        command("fill 0 90 0 20 90 20 air");
    }

    static void dolphinCompany() throws Exception {
        biome("minecraft:ocean");
        deepSea();
        world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
        // A swimmer passing by.
        for (String how : List.of("swim", "swim-far", "wade", "still")) for (int seed = 0; seed < (how.equals("swim") ? 128 : 8); seed++) {
            settle(8300 + seed);
            player.removeAllEffects();
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 74, 8.5, seed * 123L);
            double from = how.equals("swim-far") ? 23.5 : 14.5;
            for (int t = 1; t <= 400; t++) {
                double x = how.equals("still") ? from : from + 6 * Math.sin(t * 0.03);
                double z = how.equals("still") ? 8.5 : 8.5 + 6 * Math.cos(t * 0.03);
                var old = player.position();
                player.setPos(x, 74, z);
                player.setKnownMovement(player.position().subtract(old));
                player.setDeltaMovement(player.position().subtract(old));
                player.setSwimming(how.startsWith("swim"));
                tick();
                var heard = heard();
                var grace = grace();
                if (t % 10 == 0 || !heard.isEmpty() || grace.startsWith("100/")) dump.printf("%s %d %d %s %.3f %s %s%n", how, seed, t, MobProbe.vector(dolphin.position()),
                    Math.sqrt(dolphin.distanceToSqr(player)), grace, heard);
                player.removeAllEffects();
            }
            player.setSwimming(false);
            player.setPos(8.5, 130, 8.5);
        }
        // Behind a boat, rowed or adrift.
        for (String how : List.of("rowed", "adrift")) for (int seed = 0; seed < 8; seed++) {
            settle(8400 + seed);
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 76, 8.5, seed * 123L);
            var boat = EntityTypes.OAK_BOAT.create(world, EntitySpawnReason.COMMAND);
            boat.setPos(12.5, 79.6, 8.5);
            world.addFreshEntity(boat);
            if (how.equals("rowed")) player.startRiding(boat, true, false);
            for (int t = 1; t <= 300; t++) {
                boat.setPos(12.5 + t * 0.2 * (how.equals("rowed") ? 1 : 0), 79.6, 8.5);
                if (how.equals("rowed")) {
                    boat.setDeltaMovement(0.2, 0, 0);
                    player.setLastClientInput(new net.minecraft.world.entity.player.Input(true, false, false, false, false, false, false));
                    player.zza = 1;
                }
                tick();
                if (t % 10 == 0) dump.printf("%s %d %d %s %.3f%n", how, seed, t, MobProbe.vector(dolphin.position()), Math.sqrt(dolphin.distanceToSqr(boat)));
                heard();
            }
            player.stopRiding();
            player.setPos(8.5, 130, 8.5);
        }
        // Toys: an item thrown into the water nearby.
        for (int seed = 0; seed < 12; seed++) {
            settle(8500 + seed);
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 74, 8.5, seed * 123L);
            var toy = new net.minecraft.world.entity.item.ItemEntity(world, 13.5, 74, 8.5, new ItemStack(Items.STICK, 3));
            toy.setPickUpDelay(0);
            world.addFreshEntity(toy);
            String last = "";
            for (int t = 1; t <= 500; t++) {
                tick();
                var items = world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, new AABB(-72, 60, -72, 88, 100, 88));
                var now = dolphin.getMainHandItem() + "|" + items.stream().map(i -> i.getItem().toString()).collect(java.util.stream.Collectors.joining(","));
                var heard = heard();
                if (t % 20 == 0 || !now.equals(last) || !heard.isEmpty()) dump.printf("toy %d %d %s %s %s %s%n", seed, t, MobProbe.vector(dolphin.position()), now.replace(' ', '_'),
                    items.isEmpty() ? "-" : MobProbe.vector(items.get(0).position()) + "~" + MobProbe.vector(items.get(0).getDeltaMovement()) + "~" + items.get(0).hasPickUpDelay(), heard);
                last = now;
            }
        }
        // Fed a fish, with no structure anywhere to lead to.
        for (var item : List.of(Items.COD, Items.SALMON, Items.TROPICAL_FISH, Items.PUFFERFISH, Items.COOKED_COD, Items.KELP)) for (int age : new int[]{0, -24000}) {
            settle(8600);
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 74, 8.5, 5);
            dolphin.setAge(age);
            player.setPos(9.5, 74, 8.5);
            player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(item, 4));
            var result = dolphin.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
            var nbt = MobProbe.saveMob(world, dolphin);
            dump.printf("feed %s %d %s %d fish=%s age=%s persistent=%s %s%n", BuiltInRegistries.ITEM.getKey(item).getPath(), age, result.toString().replace(' ', '_'), player.getMainHandItem().getCount(),
                nbt.get("GotFish"), nbt.get("Age"), nbt.get("PersistenceRequired"), sounds());
            player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
            for (int t = 1; t <= 100; t++) {
                tick();
                var heard = heard();
                if (!heard.isEmpty()) dump.printf("fed %s %d %d %s %s%n", BuiltInRegistries.ITEM.getKey(item).getPath(), age, t, MobProbe.saveMob(world, dolphin).get("GotFish"), heard);
            }
            player.setPos(8.5, 130, 8.5);
        }
        // Struck by the swimmer, with a friend close by.
        for (int seed = 0; seed < 6; seed++) {
            settle(8700 + seed);
            var dolphin = spawn(EntityTypes.DOLPHIN, 8.5, 74, 8.5, seed * 123L);
            var friend = spawn(EntityTypes.DOLPHIN, 5.5, 74, 8.5, seed * 321L);
            player.setPos(12.5, 74, 8.5);
            player.setHealth(20);
            tick();
            dolphin.hurtServer(world, dolphin.damageSources().playerAttack(player), 1);
            float before = player.getHealth();
            for (int t = 1; t <= 200; t++) {
                tick();
                var heard = heard();
                if (player.getHealth() != before || t % 20 == 0 || !heard.isEmpty()) dump.printf("struck %d %d %.3f %.3f %.1f %s%n", seed, t, Math.sqrt(dolphin.distanceToSqr(player)),
                    Math.sqrt(friend.distanceToSqr(player)), player.getHealth(), heard);
                before = player.getHealth();
            }
            player.setHealth(20);
            player.setPos(8.5, 130, 8.5);
        }
    }

    static void turtleEggs() throws Exception {
        frogArena("stone");
        command("fill -14 79 -14 29 79 29 sand");
        player.setPos(8.5, 90, 8.5);
        var at = new BlockPos(8, 80, 8);
        var egg = Blocks.TURTLE_EGG;
        var hatch = net.minecraft.world.level.block.state.properties.BlockStateProperties.HATCH;
        var eggs = net.minecraft.world.level.block.state.properties.BlockStateProperties.EGGS;
        for (int time : new int[]{0, 6000, 12000, 18000, 20000, 21000, 21061, 21062, 21100, 21500, 21904, 21905, 21950, 22000, 23000, 23999}) {
            command("time set " + time);
            settle(time);
            int cracked = 0, trials = time >= 21062 && time < 21905 ? 200 : 20000;
            for (int i = 0; i < trials; i++) {
                world.setBlock(at, egg.defaultBlockState(), 2);
                world.getBlockState(at).randomTick(world, at, world.getRandom());
                if (world.getBlockState(at).getValue(hatch) > 0) cracked++;
            }
            dump.printf("clock %d %d %d%n", time, trials, cracked);
            client.drain();
        }
        command("time set 21500");
        for (String under : List.of("sand", "red_sand", "suspicious_sand", "stone", "grass_block")) {
            command("setblock 8 79 8 " + under);
            settle(1);
            world.setBlock(at, egg.defaultBlockState(), 2);
            for (int i = 0; i < 40; i++) world.getBlockState(at).randomTick(world, at, world.getRandom());
            dump.printf("under %s %s%n", under, world.getBlockState(at));
        }
        command("setblock 8 79 8 sand");
        for (int count = 1; count <= 4; count++) {
            settle(count);
            world.setBlock(at, egg.defaultBlockState().setValue(eggs, count), 3);
            client.drain();
            for (int stage = 0; stage < 3; stage++) {
                world.getBlockState(at).randomTick(world, at, world.getRandom());
                dump.printf("hatch %d %d %s %s%n", count, stage, world.getBlockState(at), String.join(";", client.events));
                client.events.clear();
            }
            for (var baby : world.getEntitiesOfClass(Mob.class, new AABB(at).inflate(2)))
                dump.printf("baby %d %s %.3f %s%n", count, MobProbe.vector(baby.position()), baby.getYRot(), MobProbe.saveMob(world, baby));
        }
        // Feet on the eggs: walking over them and landing on them.
        for (boolean grief : new boolean[]{true, false}) {
            world.getGameRules().set(GameRules.MOB_GRIEFING, grief, world.getServer());
            for (var type : List.<EntityType<? extends Mob>>of(EntityTypes.ZOMBIE, EntityTypes.PIG, EntityTypes.TURTLE, EntityTypes.BAT, EntityTypes.HUSK, EntityTypes.DROWNED, EntityTypes.ZOMBIFIED_PIGLIN)) {
                settle(7);
                var mob = spawn(type, 8.5, 80.4375, 8.5, 1);
                mob.setNoAi(true);
                int stepped = 0, landed = 0, trials = 4000;
                for (int i = 0; i < trials; i++) {
                    world.setBlock(at, egg.defaultBlockState().setValue(eggs, 3), 2);
                    egg.stepOn(world, at, world.getBlockState(at), mob);
                    if (!world.getBlockState(at).equals(egg.defaultBlockState().setValue(eggs, 3))) stepped++;
                    world.setBlock(at, egg.defaultBlockState().setValue(eggs, 3), 2);
                    egg.fallOn(world, world.getBlockState(at), at, mob, 0.5);
                    if (!world.getBlockState(at).equals(egg.defaultBlockState().setValue(eggs, 3))) landed++;
                }
                dump.printf("trample %b %s %d %d %d%n", grief, name(mob), trials, stepped, landed);
                client.drain();
            }
            int stepped = 0, landed = 0, sneaked = 0;
            for (int i = 0; i < 4000; i++) {
                for (int kind = 0; kind < 3; kind++) {
                    world.setBlock(at, egg.defaultBlockState().setValue(eggs, 3), 2);
                    player.setShiftKeyDown(kind == 2);
                    if (kind == 1) egg.fallOn(world, world.getBlockState(at), at, player, 0.5);
                    else egg.stepOn(world, at, world.getBlockState(at), player);
                    if (!world.getBlockState(at).equals(egg.defaultBlockState().setValue(eggs, 3))) {
                        if (kind == 0) stepped++; else if (kind == 1) landed++; else sneaked++;
                    }
                }
            }
            player.setShiftKeyDown(false);
            dump.printf("trample %b player 4000 %d %d sneaking %d%n", grief, stepped, landed, sneaked);
            client.drain();
        }
        world.getGameRules().set(GameRules.MOB_GRIEFING, true, world.getServer());
        settle(3);
        var pig = spawn(EntityTypes.PIG, 8.5, 81, 8.5, 1);
        for (int i = 0; i < 200; i++) {
            world.setBlock(at, egg.defaultBlockState().setValue(eggs, 2), 2);
            client.drain();
            egg.fallOn(world, world.getBlockState(at), at, pig, 0.5);
            if (!world.getBlockState(at).equals(egg.defaultBlockState().setValue(eggs, 2))) {
                dump.printf("break %s %s%n", world.getBlockState(at), String.join(";", client.events));
                break;
            }
        }
        // Zombies walk to the eggs of their own accord.
        command("time set 18000");
        world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
        for (boolean grief : new boolean[]{true, false}) {
            world.getGameRules().set(GameRules.MOB_GRIEFING, grief, world.getServer());
            for (int seed = 0; seed < 12; seed++) {
                settle(8000 + seed);
                world.setBlock(at, egg.defaultBlockState(), 2);
                var zombie = spawn(EntityTypes.ZOMBIE, 14.5, 80, 8.5, seed * 123L);
                zombie.setBaby(false);
                int gone = -1;
                for (int t = 1; t <= 600 && gone < 0; t++) {
                    tick();
                    var heard = sounds();
                    if (t % 20 == 0 || heard.contains("egg")) dump.printf("raid %b %d %d %s %s%n", grief, seed, t, MobProbe.vector(zombie.position()), heard);
                    if (!world.getBlockState(at).is(egg)) gone = t;
                }
                dump.printf("raided %b %d %d%n", grief, seed, gone);
            }
        }
    }
}
