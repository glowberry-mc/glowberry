import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.Random;
import java.util.UUID;
import java.util.function.Consumer;
import java.util.function.Predicate;
import net.minecraft.SharedConstants;
import net.minecraft.commands.arguments.blocks.BlockStateParser;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.nbt.TagParser;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.ClientGamePacketListener;
import net.minecraft.resources.Identifier;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerEntity;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityProcessor;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.UpdateInterval;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.HopperBlock;
import net.minecraft.world.level.block.entity.HopperBlockEntity;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;

/** Records what moving water and lava do to everything that can drift. */
public final class StreamProbe {
    /** The layer the fluids stand in. Scenes cross the chunk edge at x 16. */
    static final int Y = 100;
    static final BlockPos LOW = new BlockPos(8, Y - 3, 2), HIGH = new BlockPos(24, Y + 6, 14);
    static final double MID = 8.5;
    static ServerLevel world;
    static PrintWriter out;
    static int scenes;
    /** Puts an armour stand wherever a recording has a pig, and leaves out the rest. */
    static boolean stands;

    public static void main(String[] args) {
        try {
            var server = open("streams");
            // Each part can be recorded by a server of its own.
            String part = args.length > 0 ? args[0] : "all";
            boolean all = part.equals("all");
            try (var file = new PrintWriter("streams.txt")) {
                out = file;
                if (all || !part.equals("nether")) {
                    world = server.overworld();
                    load();
                }
                if (all || part.equals("cells")) {
                    flows();
                    contacts();
                    unloaded();
                }
                if (all || part.equals("water")) water("water", true);
                if (all || part.equals("lava")) water("lava", false);
                if (all || part.equals("mobs")) {
                    types();
                    control();
                    builds();
                }
                if (part.equals("control")) control();
                if (all || part.equals("floors")) floors();
                if (all || part.equals("dives")) dives();
                if (all || part.equals("idle")) idle();
                if (all || part.equals("bounces")) bounces();
                if (all || part.equals("carts")) carts();
                if (all || part.equals("bubbles")) bubbles();
                if (all || part.equals("resting")) resting();
                if (all || part.equals("stands")) {
                    stands = true;
                    contacts();
                    water("water", true);
                    water("lava", false);
                    floors();
                    stands = false;
                }
                if (all || part.equals("nether")) {
                    world = server.getLevel(Level.NETHER);
                    load();
                    contacts();
                    water("lava", false);
                }
                if (file.checkError()) throw new IllegalStateException("Writing streams.txt");
            }
            server.close();
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    /** A server with nothing going on in it. */
    static GameTestServer open(String name) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess(name);
        var packs = ServerPacksSource.createPackRepository(storage);
        var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
        var initialise = GameTestServer.class.getDeclaredMethod("initServer");
        initialise.setAccessible(true);
        initialise.invoke(server);
        var rules = server.overworld().getGameRules();
        rules.set(GameRules.RANDOM_TICK_SPEED, 0, server);
        rules.set(GameRules.SPAWN_MOBS, false, server);
        rules.set(GameRules.ENTITY_DROPS, false, server);
        return server;
    }

    static void load() throws Exception {
        var server = world.getServer();
        var chunks = new ArrayList<ChunkPos>();
        for (int x = -1; x <= 2; x++) for (int z = -1; z <= 1; z++) {
            world.setChunkForced(x, z, true);
            chunks.add(new ChunkPos(x, z));
        }
        var tasks = GameTestServer.class.getDeclaredMethod("waitUntilNextTick");
        tasks.setAccessible(true);
        var poll = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        var clock = net.minecraft.server.MinecraftServer.class.getDeclaredField("tickCount");
        clock.setAccessible(true);
        long deadline = System.nanoTime() + 90_000_000_000L;
        while (!chunks.stream().allMatch(world::areEntitiesActuallyLoadedAndTicking)) {
            tasks.invoke(server);
            clock.setInt(server, clock.getInt(server) + 1);
            for (int i = 0; i < 256 && (boolean) poll.invoke(server); i++) {}
            for (int i = 0; i < 64 && world.getChunkSource().pollTask(); i++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Chunks never started ticking");
        }
    }

    static BlockState state(String name) {
        try {
            return BlockStateParser.parseForBlock(BuiltInRegistries.BLOCK, name, false).blockState();
        } catch (Exception failure) {
            throw new IllegalStateException(name, failure);
        }
    }

    static void set(int x, int y, int z, BlockState state) {
        world.setBlock(new BlockPos(x, y, z), state, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
    }

    static void set(int x, int y, int z, String name) { set(x, y, z, state(name)); }

    /** Clears the stage, lays a stone floor and lists what the scene puts on it. */
    static void scene(String name, Runnable build) {
        for (var e : world.getEntities((Entity) null, new AABB(-16, 0, -16, 48, 320, 32))) e.discard();
        for (var pos : BlockPos.betweenClosed(LOW, HIGH)) {
            world.setBlock(pos, (pos.getY() == Y - 1 ? Blocks.STONE : Blocks.AIR).defaultBlockState(),
                Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
        }
        build.run();
        out.printf("scene %s %s%n", name, world.dimension().identifier().getPath());
        scenes++;
        dump();
    }

    static final java.util.Map<BlockPos, BlockState> stage = new java.util.HashMap<>();

    static void dump() {
        stage.clear();
        for (var pos : BlockPos.betweenClosed(LOW, HIGH)) {
            var state = world.getBlockState(pos);
            stage.put(pos.immutable(), state);
            if (!state.isAir()) out.printf("block %d %d %d %d%n", pos.getX(), pos.getY(), pos.getZ(), Block.getId(state));
        }
    }

    /** A straight channel along x at z 8, between stone walls. */
    static void channel(Consumer<Integer> cell) {
        for (int x = 9; x <= 23; x++) {
            set(x, Y, 7, "stone");
            set(x, Y, 9, "stone");
            cell.accept(x);
        }
    }

    /** An open strip along x, wide enough for a boat or an iron golem. */
    static void pad(java.util.function.BiConsumer<Integer, Integer> cell) {
        for (int x = 9; x <= 23; x++) for (int z = 5; z <= 11; z++) cell.accept(x, z);
    }

    static String level(String fluid, int level) { return fluid + "[level=" + level + "]"; }

    /** Water falls one level a block. Overworld lava skips every other one. */
    static String run(String fluid, int distance) {
        int level = fluid.equals("lava") && world.dimension() == Level.OVERWORLD ? distance * 2 : distance;
        return level > 7 ? "air" : level(fluid, level);
    }

    // ---- entities ----

    static Entity spawn(String kind, double x, double y, double z, String nbt) {
        try {
            var tag = TagParser.parseCompoundFully(nbt);
            tag.putString("id", "minecraft:" + kind);
            var e = kind.equals("fishing_bobber") ? bobber()
                : EntityType.loadEntityRecursive(type(kind), tag, world, EntitySpawnReason.COMMAND, EntityProcessor.NOP);
            if (e == null) throw new IllegalStateException("No entity from " + kind + nbt);
            e.getSelfAndPassengers().forEach(StreamProbe::still);
            e.snapTo(x, y, z, e.getYRot(), e.getXRot());
            e.setOldPosAndRot();
            e.getSelfAndPassengers().forEach(r -> { if (r.isPassenger()) r.getVehicle().positionRider(r); });
            return e;
        } catch (Exception failure) {
            throw new IllegalStateException(kind + nbt, failure);
        }
    }

    /** A mob with nothing it wants to do still falls, floats and drifts. */
    static void still(Entity e) {
        e.getRandom().setSeed(7);
        if (e instanceof Mob mob && !minded) {
            mob.removeAllGoals(goal -> true);
            mob.getBrain().removeAllBehaviors();
            mob.setPersistenceRequired();
        }
    }

    static void paddles(Mob mob) {
        try {
            var goals = Mob.class.getDeclaredField("goalSelector");
            goals.setAccessible(true);
            ((net.minecraft.world.entity.ai.goal.GoalSelector) goals.get(mob)).addGoal(0, new net.minecraft.world.entity.ai.goal.FloatGoal(mob));
        } catch (ReflectiveOperationException failure) {
            throw new IllegalStateException(failure);
        }
    }

    static EntityType<?> type(String kind) {
        return BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(kind));
    }

    /** Whether mobs keep their own goals. */
    static boolean minded;

    static ServerPlayer angler;

    static Entity bobber() {
        if (angler == null || angler.level() != world) {
            var profile = new GameProfile(UUID.randomUUID(), "Angler");
            angler = new ServerPlayer(world.getServer(), world, profile, ClientInformation.createDefault());
            angler.connection = new ServerGamePacketListenerImpl(world.getServer(), new Connection(PacketFlow.SERVERBOUND),
                    angler, CommonListenerCookie.createInitial(profile, false)) {
                @Override public void send(Packet<?> packet) {}
            };
            angler.setItemInHand(net.minecraft.world.InteractionHand.MAIN_HAND,
                new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.FISHING_ROD));
        }
        angler.setPos(16, Y + 1, 3);
        var hook = new net.minecraft.world.entity.projectile.FishingHook(angler, world, 0, 0);
        hook.setDeltaMovement(Vec3.ZERO);
        return hook;
    }

    static final class Viewer implements ServerEntity.Synchronizer {
        final List<String> seen = new ArrayList<>();
        public void sendToTrackingPlayers(Packet<? super ClientGamePacketListener> packet) {
            switch (packet) {
                case net.minecraft.network.protocol.game.ClientboundSetEntityMotionPacket p -> {
                    var v = p.movement();
                    seen.add("motion:" + v.x + "," + v.y + "," + v.z);
                }
                case net.minecraft.network.protocol.game.ClientboundMoveEntityPacket p ->
                    seen.add("move:" + packet.getClass().getSimpleName());
                case net.minecraft.network.protocol.game.ClientboundEntityPositionSyncPacket p -> seen.add("sync");
                case net.minecraft.network.protocol.game.ClientboundSetEntityDataPacket p -> {}
                default -> seen.add(packet.getClass().getSimpleName());
            }
        }
        public void sendToTrackingPlayersAndSelf(Packet<? super ClientGamePacketListener> packet) {
            sendToTrackingPlayers(packet);
        }
        public void sendToTrackingPlayersFiltered(Packet<? super ClientGamePacketListener> packet, Predicate<ServerPlayer> filter) {
            sendToTrackingPlayers(packet);
        }
    }

    static String at(Entity e) {
        var v = e.getDeltaMovement();
        return e.getX() + " " + e.getY() + " " + e.getZ() + " " + v.x + " " + v.y + " " + v.z + " " + e.onGround()
            + " " + e.fallDistance;
    }

    static void ride(String kind, double x, double y, double z, String nbt, int ticks) {
        ride(kind, x, y, z, nbt, ticks, e -> {});
    }

    /** One entity alone in the scene, with everything a viewer would be told about it. */
    static void ride(String kind, double x, double y, double z, String nbt, int ticks, Consumer<Entity> each) {
        if (stands) {
            if (!kind.equals("pig")) return;
            kind = "armor_stand";
            nbt = nbt.replace("Age:-24000", "Small:1b");
        }
        var e = spawn(kind, x, y, z, nbt);
        out.printf("ride %s %d %s %s %s %s%n", kind, e.getId() % 4, x, y, z, nbt);
        var type = e.getType();
        var viewer = new Viewer();
        var tracker = new ServerEntity(world, e, UpdateInterval.periodic(type.updateInterval()), type.trackDeltas(), viewer);
        tracker.sendChanges();
        viewer.seen.clear();
        for (int t = 1; t <= ticks && !e.isRemoved(); t++) {
            each.accept(e);
            world.tickNonPassenger(e);
            tracker.sendChanges();
            out.printf("tick %d %s %b%s%n", t, at(e), e.isRemoved(),
                viewer.seen.isEmpty() ? "" : " " + String.join("|", viewer.seen));
            viewer.seen.clear();
        }
        e.getPassengers().forEach(Entity::discard);
        e.discard();
        // A falling block may have landed in the scene.
        if (kind.equals("falling_block")) stage.forEach((pos, state) -> world.setBlock(pos, state, Block.UPDATE_SKIP_ALL_SIDEEFFECTS));
    }

    static final String ITEM = "{Item:{id:'minecraft:netherite_ingot',count:1}}";
    static final String SAFE = "Invulnerable:1b";
    static final List<String> FLOATERS = List.of("item", "experience_orb");

    // ---- recordings ----

    /** The direction of every kind of cell, from random surroundings. */
    static void flows() {
        var random = new Random(302);
        for (String fluid : List.of("water", "lava")) {
            var palette = new ArrayList<BlockState>();
            for (int i = 0; i < 16; i++) palette.add(state(level(fluid, i)));
            for (String name : List.of("air", "air", "air", "stone", "stone", "ice", "packed_ice", "blue_ice", "frosted_ice", "glass",
                    "oak_slab[type=bottom,waterlogged=true]", "oak_slab[type=bottom]", "oak_slab[type=top]", "oak_leaves", "torch",
                    "oak_stairs[facing=west,waterlogged=true]", "oak_stairs[facing=east,half=top]", "oak_fence", "oak_door",
                    "kelp", "seagrass", "bubble_column", "ladder", "powder_snow", "snow[layers=8]", "snow[layers=2]", "soul_sand",
                    "honey_block", "slime_block", "cobweb", "sugar_cane", "oak_sign", "piston[extended=true,facing=up]", "chest",
                    "white_carpet", "oak_trapdoor[half=bottom]", "farmland", "dirt_path", "barrier", "light[waterlogged=true]", "hopper",
                    "fire", "nether_portal", "end_portal", "structure_void", fluid.equals("water") ? "lava" : "water",
                    fluid.equals("water") ? "lava[level=2]" : "water[level=2]"))
                palette.add(state(name));
            var centres = new ArrayList<BlockState>(palette.stream().filter(s -> !s.getFluidState().isEmpty()).toList());
            for (int i = 0; i < 20000; i++) {
                var at = new BlockPos(12, Y + 1, 8);
                var line = new StringBuilder("flow");
                for (int y = -1; y <= 1; y++) for (int z = -1; z <= 1; z++) for (int x = -1; x <= 1; x++) {
                    boolean centre = x == 0 && y == 0 && z == 0;
                    // Half of the scenes hold little but fluid and air.
                    int size = i % 2 == 0 ? 20 : palette.size();
                    var state = centre ? centres.get(random.nextInt(i % 2 == 0 ? 16 : centres.size())) : palette.get(random.nextInt(size));
                    world.setBlock(at.offset(x, y, z), state, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                    line.append(' ').append(Block.getId(world.getBlockState(at.offset(x, y, z))));
                }
                var flow = world.getFluidState(at).getFlow(world, at);
                out.printf("%s %s %s %s%n", line, flow.x, flow.y, flow.z);
            }
        }
        // Which blocks a falling stream clings to.
        scene("walls", () -> {});
        var at = new BlockPos(12, Y + 1, 8);
        for (var wall : Block.BLOCK_STATE_REGISTRY) {
            world.setBlock(at, state("water[level=8]"), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
            world.setBlock(at.east(), wall, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
            var flow = world.getFluidState(at).getFlow(world, at);
            out.printf("wall %d %s %s %s%n", Block.getId(wall), flow.x, flow.y, flow.z);
        }
        // Which blocks a stream spills through towards water a block down.
        for (var dam : Block.BLOCK_STATE_REGISTRY) {
            world.setBlock(at, state("water[level=2]"), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
            world.setBlock(at.east(), dam, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
            world.setBlock(at.east().below(), state("water"), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
            var flow = world.getFluidState(at).getFlow(world, at);
            out.printf("dam %d %s %s %s%n", Block.getId(dam), flow.x, flow.y, flow.z);
        }
        world.setBlock(at.east().below(), state("stone"), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
        world.setBlock(at.east(), state("air"), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
    }

    /** One tick from rest at random places in random water, to separate the push from the rest. */
    static void contacts() {
        var random = new Random(288);
        List<String> kinds = List.of("item", "experience_orb", "pig", "slime", "zombie", "ravager", "tnt", "falling_block", "minecart",
            "arrow", "snowball", "oak_boat", "chicken");
        for (int i = 0; i < 400; i++) {
            boolean mixed = i % 4 == 3;
            boolean lava = i % 2 == 1;
            boolean filled = i % 5 < 3;
            scene("contact" + i, () -> {
                for (int x = 13; x <= 18; x++) for (int z = 5; z <= 11; z++) for (int y = Y; y <= Y + 3; y++) {
                    int roll = random.nextInt(24);
                    boolean hot = mixed ? random.nextBoolean() : lava;
                    String fluid = hot ? "lava" : "water";
                    set(x, y, z, roll < 16 && (filled || roll % 2 == 0) ? level(fluid, roll) : roll == 16 && !hot
                        ? "oak_slab[type=bottom,waterlogged=true]" : "air");
                }
            });
            for (String kind : kinds) {
                if (lava && !mixed && kind.equals("oak_boat")) continue;
                String nbt = nbt(kind, kind.equals("slime") ? "Size:" + random.nextInt(4) : "");
                double x = 15 + random.nextDouble() * 2, y = Y + random.nextInt(9) / 4.0 + random.nextInt(2) * random.nextDouble() / 4,
                    z = 7.2 + random.nextDouble() * 1.6;
                ride(kind, x, y, z, nbt, 2);
            }
        }
    }

    static String nbt(String kind, String more) {
        String extra = switch (kind) {
            case "item" -> "Item:{id:'minecraft:netherite_ingot',count:1}";
            case "tnt" -> "fuse:200s";
            case "falling_block" -> "BlockState:{id:'minecraft:sand'},Time:1";
            case "slime", "magma_cube" -> more.isEmpty() ? "Size:1" : more;
            default -> more;
        };
        return "{" + SAFE + (extra.isEmpty() ? "" : "," + extra) + "}";
    }

    static void cast(String fluid, double x, double y, double z, int ticks) {
        for (String kind : FLOATERS) ride(kind, x, y, z, nbt(kind, ""), ticks);
        for (String kind : List.of("tnt", "falling_block", "minecart")) ride(kind, x, y, z, nbt(kind, ""), ticks);
        // Clear of the floor, which would catch a shot.
        for (String kind : List.of("arrow", "trident", "snowball", "ender_pearl", "fishing_bobber"))
            ride(kind, x, y + 0.3, z, nbt(kind, ""), ticks);
        if (fluid.equals("water")) ride("oak_boat", x, y, z, nbt("oak_boat", ""), ticks);
        for (String mob : List.of("pig", "zombie", "chicken", "ravager", "iron_golem", "silverfish")) ride(mob, x, y, z, nbt(mob, ""), ticks);
        ride("pig", x, y, z, nbt("pig", "Age:-24000"), ticks);
        ride("zombie", x, y, z, nbt("zombie", "IsBaby:1b"), ticks);
        for (int size : new int[]{0, 3}) ride("slime", x, y, z, nbt("slime", "Size:" + size), ticks);
    }

    /** The same shapes for either fluid. */
    static void water(String fluid, boolean wet) {
        String f = fluid + "_";
        scene(f + "straight", () -> channel(x -> { if (x >= 11) set(x, Y, 8, run(fluid, x - 11)); }));
        cast(fluid, 12.5, Y, MID, 80);
        for (String kind : List.of("item", "pig", "tnt")) for (double y : new double[]{0.05, 0.3, 0.5, 0.75, 0.88, 1.5})
            ride(kind, 12.5, Y + y, 8.3, nbt(kind, ""), 40);
        ride("pig", 12.5, Y, MID, "{" + SAFE + ",NoGravity:1b}", 40);
        ride("pig", 12.5, Y, MID, "{" + SAFE + ",NoAI:1b}", 40);
        ride("item", 12.5, Y + 0.3, MID, "{" + SAFE + ",NoGravity:1b,Item:{id:'minecraft:netherite_ingot',count:1}}", 40);
        ride("arrow", 12.5, Y + 0.3, MID, "{" + SAFE + ",Motion:[0.6d,0.1d,0.05d]}", 40);
        ride("trident", 12.5, Y + 0.3, MID, "{" + SAFE + ",Motion:[0.6d,0.1d,0.05d]}", 40);
        ride("snowball", 12.5, Y + 0.3, MID, "{" + SAFE + ",Motion:[0.6d,0.1d,0.05d]}", 40);
        ride("ender_pearl", 12.5, Y + 0.3, MID, "{" + SAFE + ",Motion:[0.6d,0.1d,0.05d]}", 40);
        // Riders and mounts.
        ride("pig", 12.5, Y, MID, "{" + SAFE + ",Passengers:[{id:'minecraft:zombie',Invulnerable:1b}]}", 40);
        ride("chicken", 12.5, Y, MID, "{" + SAFE + ",Passengers:[{id:'minecraft:zombie',Invulnerable:1b,IsBaby:1b}]}", 40);
        ride("minecart", 12.5, Y, MID, "{" + SAFE + ",Passengers:[{id:'minecraft:pig',Invulnerable:1b}]}", 40);

        scene(f + "back", () -> channel(x -> { if (x <= 21) set(x, Y, 8, run(fluid, 21 - x)); }));
        cast(fluid, 20.5, Y, MID, 30);
        scene(f + "pool", () -> channel(x -> set(x, Y, 8, level(fluid, 0))));
        cast(fluid, 15.8, Y, MID, 30);
        scene(f + "deep", () -> {
            for (int y = Y; y <= Y + 2; y++) for (int x = 9; x <= 23; x++) {
                set(x, y, 7, "stone");
                set(x, y, 9, "stone");
                set(x, y, 8, y == Y + 2 ? run(fluid, Math.max(0, x - 13) / 2) : level(fluid, 8));
            }
        });
        cast(fluid, 14.5, Y + 0.5, MID, 40);
        // An open spread on a floor, with diagonals.
        scene(f + "spread", () -> {
            for (int x = 9; x <= 23; x++) for (int z = 2; z <= 14; z++)
                set(x, Y, z, run(fluid, Math.abs(x - 16) + Math.abs(z - 8)));
        });
        for (double[] at : new double[][]{{17.5, 9.5}, {16, 9.5}, {15.2, 6.7}, {16.5, 8.5}}) {
            for (String kind : List.of("item", "experience_orb", "pig", "zombie", "ravager", "tnt", "minecart"))
                ride(kind, at[0], Y, at[1], nbt(kind, ""), 60);
        }
        scene(f + "corner", () -> {
            for (int x = 9; x <= 23; x++) for (int z = 5; z <= 14; z++) set(x, Y, z, "stone");
            for (int i = 0; i <= 3; i++) set(13 + i, Y, 8, run(fluid, i));
            for (int i = 1; i <= 4; i++) set(16, Y, 8 + i, run(fluid, 3 + i));
        });
        for (String kind : List.of("item", "experience_orb", "pig", "silverfish", "tnt")) ride(kind, 13.5, Y, MID, nbt(kind, ""), 90);
        scene(f + "fall", () -> {
            for (int y = Y; y <= Y + 5; y++) set(12, y, 8, "stone");
            for (int y = Y; y <= Y + 5; y++) set(13, y, 8, level(fluid, y == Y + 5 ? 0 : 8));
            for (int x = 14; x <= 20; x++) set(x, Y, 8, run(fluid, x - 13));
            for (int x = 13; x <= 20; x++) { set(x, Y, 7, "stone"); set(x, Y, 9, "stone"); }
        });
        for (String kind : List.of("item", "experience_orb", "pig", "zombie", "tnt", "falling_block", "minecart", "arrow", "ravager")) {
            ride(kind, 13.5, Y + 4.2, MID, nbt(kind, ""), 60);
            ride(kind, 14.1, Y + 3.2, MID, nbt(kind, ""), 40);
        }
        scene(f + "column", () -> {
            for (int y = Y - 1; y <= Y + 5; y++) set(16, y, 8, level(fluid, y == Y + 5 ? 0 : 8));
        });
        for (String kind : List.of("item", "experience_orb", "pig", "tnt")) ride(kind, 16.4, Y + 4, MID, nbt(kind, ""), 40);
        scene(f + "meeting", () -> channel(x -> set(x, Y, 8, run(fluid, Math.min(x - 9, 23 - x)))));
        for (String kind : List.of("item", "experience_orb", "pig", "zombie", "tnt")) {
            ride(kind, 14.5, Y, MID, nbt(kind, ""), 60);
            ride(kind, 15.7, Y, MID, nbt(kind, ""), 40);
        }
        scene(f + "sources", () -> channel(x -> set(x, Y, 8, x % 4 == 1 ? level(fluid, 0) : run(fluid, x % 4 == 3 ? 2 : 1))));
        for (String kind : List.of("item", "pig", "zombie", "tnt")) for (double x : new double[]{13.2, 14, 14.5, 15.9})
            ride(kind, x, Y, MID, nbt(kind, ""), 40);
        scene(f + "wide", () -> {
            for (int x = 9; x <= 23; x++) for (int z = 2; z <= 14; z++) set(x, Y, z, x >= 12 ? run(fluid, x - 12) : "stone");
        });
        for (String kind : List.of("item", "pig", "ravager", "slime", "iron_golem", "minecart")) for (double z : new double[]{8.5, 9})
            ride(kind, 13.3, Y, z, nbt(kind, kind.equals("slime") ? "Size:3" : ""), 40);
        // Only an edge of the body reaches the stream.
        scene(f + "sliver", () -> {
            for (int x = 9; x <= 23; x++) for (int y = Y; y <= Y; y++) set(x, y, 8, x >= 11 ? run(fluid, x - 11) : "air");
        });
        for (String kind : List.of("item", "experience_orb", "pig", "zombie", "tnt", "minecart", "arrow", "falling_block")) {
            double half = spawn(kind, 0, 300, 0, nbt(kind, "")).getBbWidth() / 2.0;
            for (double by : new double[]{-0.002, 0.0005, 0.0015, 0.01, 0.1, 0.4}) ride(kind, 12.5, Y, 9 + half - by, nbt(kind, ""), 20);
        }
        for (String name : List.of("ice", "packed_ice", "blue_ice", "slime_block", "soul_sand", "honey_block", "magma_block")) {
            scene(f + "on_" + name, () -> channel(x -> { set(x, Y - 1, 8, name); if (x >= 11) set(x, Y, 8, run(fluid, x - 11)); }));
            for (String kind : List.of("item", "experience_orb", "pig", "zombie", "tnt", "minecart")) ride(kind, 12.5, Y, MID, nbt(kind, ""), 60);
        }
        scene(f + "rails", () -> channel(x -> set(x, Y, 8, wet
            ? "rail[shape=east_west,waterlogged=true]" : "rail[shape=east_west]")));
        ride("minecart", 12.5, Y + 0.0625, MID, nbt("minecart", ""), 40);
        scene(f + "rails_flow", () -> channel(x -> {
            set(x, Y, 8, "rail[shape=east_west]");
            set(x, Y + 1, 7, "stone");
            set(x, Y + 1, 9, "stone");
            if (x >= 11) set(x, Y + 1, 8, run(fluid, x - 11));
        }));
        ride("minecart", 12.5, Y + 0.0625, MID, nbt("minecart", ""), 40);
        // The last wet rail spills into a stream.
        if (wet) {
            scene(f + "rails_end", () -> channel(x -> set(x, Y, 8, x <= 14 ? "rail[shape=east_west,waterlogged=true]" : run(fluid, x - 14))));
            for (double x : new double[]{13.2, 14.3}) ride("minecart", x, Y + 0.0625, MID, nbt("minecart", ""), 40);
        }
        if (!wet) return;
        scene("slabs", () -> channel(x -> set(x, Y, 8, switch (x % 5) {
            case 0 -> "oak_slab[type=bottom,waterlogged=true]";
            case 1, 4 -> "water[level=1]";
            case 2 -> "oak_stairs[facing=east,waterlogged=true]";
            default -> "water[level=2]";
        })));
        for (String kind : List.of("item", "experience_orb", "pig", "tnt")) for (double x : new double[]{13.3, 14.5, 15.5, 16.4})
            ride(kind, x, Y + 0.5, MID, nbt(kind, ""), 40);
        scene("plants", () -> channel(x -> set(x, Y, 8, x % 3 == 0 ? "kelp" : x % 3 == 1 ? "seagrass" : "water[level=2]")));
        for (String kind : List.of("item", "pig")) for (double x : new double[]{13.3, 14.5, 15.5}) ride(kind, x, Y, MID, nbt(kind, ""), 40);
    }

    /** Every type in a stream and in still water, for the first few ticks. */
    static void types() {
        for (String shape : List.of("stream", "still")) for (String fluid : List.of("water", "lava")) {
            scene("types_" + fluid + "_" + shape, () -> {
                for (int x = 9; x <= 23; x++) for (int z = 2; z <= 14; z++) for (int y = Y; y <= Y + 4; y++)
                    set(x, y, z, shape.equals("still") ? level(fluid, 0) : y == Y + 4 ? level(fluid, (x + 1) % 8 == 0 ? 0 : (x + 1) % 8)
                        : level(fluid, (x + 1) % 8 == 0 ? 0 : (x + 1) % 8));
            });
            for (var type : BuiltInRegistries.ENTITY_TYPE) {
                String kind = BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
                if (List.of("player", "ender_dragon", "fishing_bobber", "leash_knot", "item_frame", "glow_item_frame", "painting",
                    "lightning_bolt").contains(kind)) continue;
                try {
                    ride(kind, 11.5, Y + 0.5, MID, nbt(kind, ""), 4);
                } catch (Exception failure) {
                    System.err.println("Skipped " + kind + ": " + failure);
                }
            }
        }
    }

    static void control() {
        // Told where to go, a mob pushes against the stream or along with it.
        for (String fluid : List.of("water", "lava")) for (String shape : List.of("straight", "pool", "dry", "falls")) {
            scene("control_" + fluid + "_" + shape, () -> channel(x -> {
                for (int y = Y; y <= Y + 2; y++) {
                    set(x, y, 7, "stone");
                    set(x, y, 9, "stone");
                    if (shape.equals("falls")) set(x, y, 8, y == Y + 2 ? run(fluid, Math.max(0, x - 11) / 2) : level(fluid, 8));
                }
                if (shape.equals("pool")) set(x, Y, 8, level(fluid, 0));
                if (shape.equals("straight") && x >= 11) set(x, Y, 8, run(fluid, x - 11));
            }));
            for (String kind : List.of("pig", "zombie", "chicken", "villager", "skeleton", "cow", "iron_golem", "wolf", "enderman", "spider"))
                for (double goal : new double[]{9.5, 22.5}) for (double speed : new double[]{1, 1.25}) {
                    out.printf("walk %s %s%n", goal, speed);
                    ride(kind, 14.5, Y, MID, nbt(kind, ""), 40, e -> ((Mob) e).getMoveControl().setWantedPosition(goal, Y, MID, speed));
                }
            for (String kind : List.of("pig", "zombie", "chicken", "cow", "iron_golem")) {
                out.println("jump");
                ride(kind, 14.5, Y, MID, nbt(kind, ""), 60, e -> ((Mob) e).getJumpControl().jump());
            }
        }
        // Swimming into a bank a block high.
        for (String fluid : List.of("water", "lava")) {
            scene("bank_" + fluid, () -> channel(x -> {
                set(x, Y, 8, x >= 16 ? "stone" : level(fluid, 0));
                set(x, Y, 7, "stone");
                set(x, Y, 9, "stone");
            }));
            for (boolean jump : new boolean[]{true, false}) for (String kind : List.of("pig", "zombie", "chicken", "cow", "iron_golem")) {
                out.printf("swim 20.5 1.0 %b%n", jump);
                ride(kind, 14.5, Y, MID, nbt(kind, ""), 80, e -> {
                    ((Mob) e).getMoveControl().setWantedPosition(20.5, Y, MID, 1);
                    if (jump) ((Mob) e).getJumpControl().jump();
                });
            }
        }
        // Drifting into one, without a stroke of its own.
        for (String fluid : List.of("water", "lava")) {
            scene("drift_bank_" + fluid, () -> channel(x -> {
                set(x, Y, 8, x >= 16 ? "stone" : level(fluid, 0));
                set(x, Y, 7, "stone");
                set(x, Y, 9, "stone");
            }));
            for (String kind : List.of("pig", "chicken", "zombie")) for (double y : new double[]{0.2, 0.45, 0.7}) for (double z : new double[]{8.3, 8.5})
                ride(kind, 15.2, Y + y, z, "{" + SAFE + ",Motion:[0.2d,0d,0d]}", 8);
        }
        // Left to itself, a mob paddles up once it is deep enough.
        minded = true;
        for (String fluid : List.of("water", "lava")) for (int depth = 0; depth <= 7; depth++) {
            String cell = level(fluid, depth);
            scene("paddle_" + fluid + "_" + depth, () -> {
                for (int x = 9; x <= 23; x++) for (int z = 2; z <= 14; z++) set(x, Y, z, x == 9 || x == 23 || z == 2 || z == 14 ? "stone" : cell);
            });
            for (String kind : List.of("pig", "chicken", "silverfish", "villager", "zombie", "skeleton", "iron_golem", "enderman", "spider"))
                ride(kind, 16.5, Y, MID, nbt(kind, ""), 40);
        }
        minded = false;
        scene("slow_falling", () -> channel(x -> { for (int y = Y; y <= Y + 2; y++) set(x, y, 8, level("water", 0)); }));
        for (double up : new double[]{0, 0.2}) for (double y : new double[]{Y, Y + 1.5})
            ride("pig", 14.5, y, MID, "{" + SAFE + ",Motion:[0d," + up + "d,0d],active_effects:[{id:'minecraft:slow_falling',duration:9999}]}", 20);
        // Into a river four wide. The path is the mob's own, and so is the
        // paddling, so each kind goes several times.
        scene("river", () -> {
            for (int x = 9; x <= 23; x++) for (int z = 2; z <= 14; z++) {
                boolean river = x >= 14 && x <= 17;
                set(x, Y, z, river && z < 10 ? run("water", z - 2) : "stone");
            }
        });
        for (String kind : List.of("pig", "cow", "chicken")) for (int seed = 0; seed < 12; seed++) {
            var e = (Mob) spawn(kind, 11.5, Y + 1, 4.5, nbt(kind, ""));
            e.getRandom().setSeed(seed);
            e.setOnGround(true);
            paddles(e);
            world.addFreshEntity(e);
            for (int tick = 0; tick < 100; tick++) {
                if (e.getNavigation().isDone()) e.getNavigation().moveTo(21.5, Y + 1, 4.5, 1);
                world.tickNonPassenger(e);
            }
            out.printf("cross %s %s %s%n", kind, e.getX(), e.getZ());
            e.discard();
        }
        // A sleeper stays in bed.
        scene("bed", () -> channel(x -> set(x, Y, 8, x == 14 ? "red_bed[facing=east,part=foot,occupied=true]"
            : x == 15 ? "red_bed[facing=east,part=head,occupied=true]" : run("water", Math.abs(x - 11)))));
        ride("villager", 15.5, Y + 0.6875, MID, "{" + SAFE + ",sleeping_pos:[I;15," + Y + ",8]}", 20);
    }

    /** Throws bodies past, through and into scattered water, to see what breaks a fall. */
    static void dives() {
        // Past the water, down through it and through its side.
        scene("dive_ends", () -> set(15, Y + 4, 8, "water"));
        for (String kind : List.of("pig", "armor_stand")) {
            ride(kind, 12.5, Y + 4, MID, "{Motion:[3.0d,-3.0d,0.0d]}", 1);
            ride(kind, 15.5, Y + 5.5, MID, "{Motion:[0.0d,-4.0d,0.0d]}", 1);
            ride(kind, 13.5, Y + 5, MID, "{Motion:[4.0d,-1.0d,0.0d]}", 1);
        }
        var random = new Random(308);
        var cells = List.of("water", "water", "water[level=3]", "water[level=7]", "water[level=8]", "oak_slab[type=bottom,waterlogged=true]",
            "oak_slab[type=top,waterlogged=true]", "kelp", "seagrass", "lava", "oak_slab[type=bottom]", "stone", "stone");
        for (int i = 0; i < 80; i++) {
            // One block of water in the open, then a scatter with things to bump into.
            boolean alone = i < 40;
            scene("dive" + i, () -> {
                if (alone) { set(16, Y + 3, 8, cells.get(random.nextInt(9))); return; }
                for (int x = 10; x <= 22; x++) for (int z = 4; z <= 12; z++) for (int y = Y; y <= Y + 4; y++)
                    if (random.nextInt(12) == 0) set(x, y, z, cells.get(random.nextInt(cells.size())));
            });
            for (int j = 0; j < 40; j++) {
                String kind = List.of("pig", "armor_stand", "minecart", "silverfish", "ravager").get(j % 5);
                double speed = List.of(0.3, 0.9, 1.6, 3.0).get(j / 5 % 4);
                double[] v = new double[3];
                for (int axis = 0; axis < 3; axis++) v[axis] = (random.nextDouble() * 2 - 1) * speed;
                // Mostly downwards.
                if (random.nextInt(5) != 0) v[1] = -Math.abs(v[1]);
                // Half a move, more or less, from the water, so many pass close by.
                double[] at = {16.5, Y + 3.3, 8.5};
                for (int axis = 0; axis < 3; axis++) at[axis] += (random.nextDouble() - 0.5) * 1.4 - v[axis] * random.nextDouble();
                at[1] = Math.max(at[1], Y);
                String more = "Motion:[" + v[0] + "d," + v[1] + "d," + v[2] + "d]" + (j % 2 == 0 ? ",fall_distance:4.0d" : "");
                // A cart spawns dry, so its first tick says little.
                ride(kind, at[0], at[1], at[2], nbt(kind, more), kind.equals("minecart") ? 2 : 1);
            }
        }
    }

    /** Mobs without AI, some of which get it back halfway. */
    static void idle() {
        for (String fluid : List.of("water", "lava", "dry")) for (String shape : List.of("straight", "pool", "fall")) {
            if (fluid.equals("dry") && !shape.equals("pool")) continue;
            scene("idle_" + fluid + "_" + shape, () -> channel(x -> {
                if (fluid.equals("dry")) return;
                if (shape.equals("fall")) for (int y = Y; y <= Y + 3; y++) set(x, y, 8, level(fluid, y == Y + 3 ? x % 8 : 8));
                else if (shape.equals("pool")) set(x, Y, 8, level(fluid, 0));
                else if (x >= 11) set(x, Y, 8, run(fluid, x - 11));
            }));
            for (String kind : List.of("pig", "zombie", "chicken", "cod", "iron_golem", "villager", "ghast", "slime", "bee", "squid", "strider"))
                for (String motion : List.of("0d,0d,0d", "0.3d,0.1d,0.002d", "-0.2d,-0.4d,0.05d")) for (int wakes : new int[]{99, 12}) {
                    // What flies or swims has its own way of moving once it wakes.
                    if (wakes == 12 && !List.of("pig", "zombie", "chicken", "iron_golem", "villager").contains(kind)) continue;
                    out.printf("wakes %d%n", wakes);
                    String nbt = nbt(kind, "");
                    var tick = new int[1];
                    ride(kind, 12.5, Y + 0.2, MID, nbt.substring(0, nbt.length() - 1) + ",NoAI:1b,Motion:[" + motion + "]}", 24,
                        e -> { if (++tick[0] == wakes) ((Mob) e).setNoAi(false); });
                }
        }
    }

    /** Falling and sliding on slime, and past the sides of honey. */
    static void bounces() {
        var kinds = List.of("item", "experience_orb", "tnt", "falling_block", "minecart", "oak_boat", "pig", "zombie", "iron_golem", "chicken", "armor_stand", "slime");
        for (String floor : List.of("slime_block", "red_bed")) {
            scene("bounce_" + floor, () -> pad((x, z) -> set(x, Y - 1, z, floor)));
            for (String kind : kinds) for (double y : new double[]{0, 0.05, 0.4, 1.3, 3}) for (double speed : new double[]{0, 0.2})
                ride(kind, 11.5, Y + y, MID, moving(kind, speed, 0), 50);
        }
        for (String fluid : List.of("water", "lava")) {
            scene("bounce_" + fluid, () -> pad((x, z) -> { set(x, Y - 1, z, "slime_block"); set(x, Y, z, level(fluid, 0)); }));
            for (String kind : kinds) for (double y : new double[]{0, 0.3, 1.5}) ride(kind, 11.5, Y + y, MID, moving(kind, 0.2, -0.3), 40);
        }
        scene("slime_walk", () -> pad((x, z) -> set(x, Y - 1, z, "slime_block")));
        for (String kind : List.of("pig", "zombie", "chicken", "villager", "iron_golem")) for (double speed : new double[]{1, 1.25}) {
            out.printf("walk %s %s%n", 22.5, speed);
            ride(kind, 11.5, Y, MID, nbt(kind, ""), 60, e -> ((Mob) e).getMoveControl().setWantedPosition(22.5, Y, MID, speed));
        }
        scene("honey_wall", () -> { for (int y = Y; y <= Y + 5; y++) for (int z = 2; z <= 14; z++) set(16, y, z, "honey_block"); });
        for (String kind : kinds) {
            double half = spawn(kind, 0, 300, 0, nbt(kind, "")).getBbWidth() / 2.0;
            // The block is a sixteenth narrower than the space it takes.
            for (double gap : new double[]{0, 0.03, 0.07}) for (String motion : List.of("0.1d,0d,0.05d", "0d,-0.3d,0d", "0.2d,0.2d,0d")) {
                String nbt = nbt(kind, "");
                ride(kind, 16.0625 - half - gap, Y + 4, MID, nbt.substring(0, nbt.length() - 1) + ",Motion:[" + motion + "]}", 40);
            }
        }
        // Water with honey on top.
        scene("honey_roof", () -> pad((x, z) -> { set(x, Y, z, level("water", 0)); set(x, Y + 1, z, "honey_block"); }));
        for (String kind : kinds) for (double y : new double[]{0, 0.3}) ride(kind, 11.5, Y + y, MID, moving(kind, 0.1, 0), 20);
    }

    /** Carts thrown in and out of scattered water and lava. */
    static void carts() {
        var random = new Random(303);
        var cells = List.of("water", "water[level=3]", "water[level=8]", "oak_slab[type=bottom,waterlogged=true]", "lava", "lava[level=2]", "lava[level=8]", "stone", "stone");
        for (int i = 0; i < 40; i++) {
            scene("carts" + i, () -> {
                for (int x = 10; x <= 22; x++) for (int z = 4; z <= 12; z++) for (int y = Y; y <= Y + 4; y++)
                    if (random.nextInt(7) == 0) set(x, y, z, cells.get(random.nextInt(cells.size())));
            });
            for (int j = 0; j < 30; j++) {
                double speed = List.of(0.1, 0.4, 1.0).get(j % 3);
                String more = "Motion:[" + (random.nextDouble() * 2 - 1) * speed + "d," + (random.nextDouble() * 2 - 1.5) * speed + "d,"
                    + (random.nextDouble() * 2 - 1) * speed + "d]" + (j % 2 == 0 ? ",fall_distance:4.0d" : "");
                ride("minecart", 13 + random.nextDouble() * 6, Y + random.nextDouble() * 4, 6 + random.nextDouble() * 5, nbt("minecart", more), 16);
            }
        }
    }

    /** Bodies thrown past and through bubble columns. */
    static void bubbles() {
        var random = new Random(304);
        for (int i = 0; i < 60; i++) {
            boolean alone = i < 30;
            scene("bubbles" + i, () -> {
                for (int x = 13; x <= 19; x++) for (int z = 5; z <= 11; z++) {
                    if (alone ? x != 16 || z != 8 : random.nextInt(5) != 0) continue;
                    String cell = "bubble_column[drag=" + random.nextBoolean() + "]";
                    for (int y = Y, top = Y + random.nextInt(5); y <= top; y++) set(x, y, z, cell);
                }
            });
            for (int j = 0; j < 48; j++) {
                String kind = List.of("pig", "armor_stand", "item", "tnt", "minecart", "experience_orb", "silverfish", "falling_block").get(j % 8);
                double speed = List.of(0.0, 0.1, 0.4, 0.9, 1.6, 2.5).get(j / 8 % 6);
                double[] v = new double[3], at = {16.5, Y + 2.5, 8.5};
                for (int axis = 0; axis < 3; axis++) {
                    v[axis] = (random.nextDouble() * 2 - 1) * speed;
                    at[axis] += (random.nextDouble() - 0.5) * 1.6 - v[axis] * random.nextDouble();
                }
                at[1] = Math.max(at[1], Y);
                ride(kind, at[0], at[1], at[2], nbt(kind, "Motion:[" + v[0] + "d," + v[1] + "d," + v[2] + "d]")
                    .replaceFirst("(count:1}|fuse:200s|Time:1)}$", "$1,Motion:[" + v[0] + "d," + v[1] + "d," + v[2] + "d]}"), kind.equals("minecart") ? 2 : 1);
            }
        }
    }

    /** What is sent about items and TNT with nothing much happening to them. */
    static void resting() {
        for (String cell : List.of("air", "water", "water[level=2]", "lava", "oak_slab[type=bottom,waterlogged=true]")) {
            scene("resting_" + cell, () -> channel(x -> set(x, Y, 8, cell)));
            for (String kind : List.of("item", "tnt")) for (double y : new double[]{0, 0.5, 1.1, 2.5}) ride(kind, 15.5, Y + y, MID, nbt(kind, ""), 130);
        }
    }

    static String moving(String kind, double x, double y) {
        String nbt = nbt(kind, "");
        return nbt.substring(0, nbt.length() - 1) + ",Motion:[" + x + "d," + y + "d,0d]}";
    }

    /** What is under a body sets how it slides, in and out of a fluid. */
    static void floors() {
        for (String floor : List.of("soul_sand", "honey_block", "packed_ice")) for (String fluid : List.of("dry", "water", "lava")) {
            scene("floor_" + floor + "_" + fluid, () -> channel(x -> {
                set(x, Y - 1, 8, floor);
                if (!fluid.equals("dry")) for (int y = Y; y <= Y + 1; y++) set(x, y, 8, level(fluid, 0));
            }));
            for (String kind : List.of("item", "experience_orb", "tnt", "pig", "minecart")) for (double y : new double[]{0, 0.3, 0.55, 0.9, 1.2})
                ride(kind, 11.5, Y + y, MID, moving(kind, 0.3, 0.2), 24);
        }
        // A wet block that isn't water itself.
        scene("floor_soul_sand_rail", () -> channel(x -> { set(x, Y - 1, 8, "soul_sand"); set(x, Y, 8, "rail[shape=east_west,waterlogged=true]"); }));
        for (String kind : List.of("item", "tnt", "pig")) for (double y : new double[]{0, 0.3}) ride(kind, 11.5, Y + y, MID, moving(kind, 0.3, 0), 24);
        // Centres over a gap with an edge still on the ice, and a rim that holds only some.
        for (String gap : List.of("air", "hopper", "soul_sand", "stone")) {
            scene("rim_" + gap, () -> { for (int x = 9; x <= 23; x++) for (int z = 7; z <= 9; z++) set(x, Y - 1, z, x % 3 == 0 ? gap : "packed_ice"); });
            for (String kind : List.of("item", "experience_orb", "tnt", "pig")) for (double z : new double[]{8.5, 8.05}) for (double speed : new double[]{0.05, 0.11, 0.3})
                ride(kind, 10.5, Y, z, moving(kind, speed, 0), 60);
        }
    }

    // ---- builds, on the level's own clock ----

    record Drop(int tick, String kind, double x, double y, double z, String nbt) {}

    static void build(String name, Runnable blocks, int settle, int ticks, List<Drop> drops, String... sources) {
        for (int i = 0; i < 200; i++) world.tick(() -> true);
        scene(name, blocks);
        for (var source : sources) {
            var part = source.split(" ");
            var pos = new BlockPos(Integer.parseInt(part[0]), Integer.parseInt(part[1]), Integer.parseInt(part[2]));
            out.printf("place %s%n", source);
            world.setBlockAndUpdate(pos, state(part[3]));
        }
        for (int i = 0; i < settle; i++) world.tick(() -> true);
        out.printf("settle %d%n", settle);
        dump();
        var live = new ArrayList<Entity>();
        for (var drop : drops) out.printf("drop %d %s %s %s %s %s%n", drop.tick, drop.kind, drop.x, drop.y, drop.z, drop.nbt);
        for (int t = 1; t <= ticks; t++) {
            for (var drop : drops) if (drop.tick == t) {
                var e = spawn(drop.kind, drop.x, drop.y, drop.z, drop.nbt);
                e.setId(4000 + 4 * live.size());
                world.addFreshEntity(e);
                live.add(e);
            }
            world.tick(() -> true);
            for (int i = 0; i < live.size(); i++) {
                var e = live.get(i);
                if (!e.isRemoved()) out.printf("live %d %d %s%n", t, i, at(e));
            }
            for (var pos : BlockPos.betweenClosed(LOW, HIGH)) if (world.getBlockEntity(pos) instanceof HopperBlockEntity hopper) {
                int count = 0;
                for (int i = 0; i < hopper.getContainerSize(); i++) count += hopper.getItem(i).getCount();
                if (count > 0) out.printf("hopper %d %d %d %d %d%n", t, pos.getX(), pos.getY(), pos.getZ(), count);
            }
        }
        for (var e : live) e.discard();
    }

    static String stack(String id) { return "{Item:{id:'minecraft:" + id + "',count:1}}"; }

    static void builds() {
        var three = new ArrayList<Drop>();
        for (int i = 0; i < 4; i++) three.add(new Drop(1 + i * 7, "item", 11.4 + i * 0.1, Y + 1.2, 8.5, stack(List.of("dirt", "stone", "sand", "clay").get(i))));
        build("stream_hopper", () -> channel(x -> {
            if (x <= 10 || x > 19) set(x, Y, 8, "stone");
            if (x == 19) set(x, Y - 1, 8, "hopper");
        }), 60, 160, three, "11 " + Y + " 8 water");
        // A trench over eight hoppers with a lip that pulls what it can on the way past.
        build("sorter", () -> channel(x -> {
            if (x <= 10) set(x, Y, 8, "stone");
            if (x >= 13 && x <= 17) set(x, Y - 1, 8, x % 2 == 1 ? "hopper[enabled=false]" : "hopper");
        }), 60, 160, three, "11 " + Y + " 8 water");
        build("ice_stream", () -> channel(x -> {
            set(x, Y - 1, 8, "packed_ice");
            if (x <= 10 || x > 19) set(x, Y, 8, "stone");
            if (x == 19) set(x, Y - 1, 8, "hopper");
        }), 60, 160, three, "11 " + Y + " 8 water");
        // The stream carries items to a soul sand lift.
        build("lift", () -> {
            channel(x -> { if (x <= 10 || x > 19) set(x, Y, 8, "stone"); });
            for (int y = Y + 1; y <= Y + 5; y++) for (int x = 17; x <= 19; x++) for (int z = 7; z <= 9; z++)
                if (x != 18 || z != 8) set(x, y, z, "glass");
            set(17, Y + 1, 8, "glass");
            set(18, Y - 1, 8, "soul_sand");
            set(19, Y, 8, "glass");
            for (int y = Y; y <= Y + 4; y++) set(18, y, 8, "bubble_column[drag=false]");
        }, 60, 160, three, "11 " + Y + " 8 water");
        // Water released across a platform sweeps what stands on it over the edge.
        var herd = new ArrayList<Drop>();
        var where = new double[][]{{12.5, 7.5}, {14.3, 9.4}, {13.6, 6.2}, {16.2, 8.5}};
        var who = List.of("pig", "zombie", "chicken", "cow");
        for (int i = 0; i < 4; i++) herd.add(new Drop(1, who.get(i), where[i][0], Y, where[i][1], "{" + SAFE + "}"));
        build("flush", () -> {
            for (int x = 9; x <= 24; x++) for (int z = 4; z <= 12; z++) {
                if (z == 4 || z == 12 || x == 9) { set(x, Y, z, "stone"); set(x, Y + 1, z, "stone"); }
                if (x >= 19) set(x, Y - 1, z, "air");
            }
        }, 0, 200, herd, "10 " + Y + " 5 water", "10 " + Y + " 7 water", "10 " + Y + " 9 water", "10 " + Y + " 11 water");
    }

    /** A chunk on its own, with nothing loaded beyond its edge. */
    static void unloaded() throws Exception {
        var chunk = world.getChunk(40, 40);
        for (var pos : BlockPos.betweenClosed(640, Y - 1, 640, 655, Y + 3, 655))
            world.setBlock(pos, pos.getY() == Y - 1 ? state("stone") : pos.getY() == Y ? state(level("water", 1 + pos.getX() % 7)) : state("air"),
                Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
        for (double x : new double[]{652.5, 654, 654.05, 654.5, 654.6, 654.85, 654.9, 655.5, 655.8, 655.95}) for (String kind : List.of("item", "pig", "ravager")) {
            boolean before = world.hasChunk(41, 40);
            var e = spawn(kind, x, Y, 648.5, nbt(kind, ""));
            world.tickNonPassenger(e);
            System.out.println("unloaded " + kind + " " + x + " " + before + " " + at(e) + " " + world.hasChunk(41, 40));
            out.printf("edge %s %s %b %s%n", kind, x, before, at(e));
            e.discard();
        }
    }
}
