import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;
import java.util.List;
import java.util.Optional;
import java.util.UUID;
import java.util.concurrent.TimeUnit;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.Difficulty;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.LightningBolt;
import net.minecraft.world.entity.animal.equine.SkeletonHorse;
import net.minecraft.world.entity.item.PrimedTnt;
import net.minecraft.world.entity.projectile.hurtingprojectile.SmallFireball;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.BaseFireBlock;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.entity.DispenserBlockEntity;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.levelgen.structure.BoundingBox;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;
import net.minecraft.world.ticks.ScheduledTick;

/** Seed just the block phase, leaving unrelated random consumers out of the experiment. */
public final class FireProbe {
    static final BlockPos P = new BlockPos(15, 180, 8);
    static final BoundingBox AREA = new BoundingBox(8, 176, 1, 22, 192, 15);
    static PrintWriter out;
    static ServerLevel world;
    static boolean recording;
    static boolean changed;
    static int tick;

    static String at(BlockPos p) {
        return p.getX() + " " + p.getY() + " " + p.getZ();
    }

    // Entry points for the recording agent.
    public static void set(Object chunk, Object position, Object state) {
        if (!recording) return;
        var pos = (BlockPos) position;
        if (AREA.isInside(pos) && ((LevelChunk) chunk).getBlockState(pos) != state) {
            out.println(tick + " set " + at(pos) + " " + Block.getId((BlockState) state));
            changed = true;
        }
    }

    public static void schedule(Object queue, Object entry) {
        if (!recording || queue != world.getBlockTicks()) return;
        var job = (ScheduledTick<?>) entry;
        var block = (Block) job.type();
        if (AREA.isInside(job.pos()) && !world.getBlockTicks().hasScheduledTick(job.pos(), block))
            out.println(tick + " queue " + at(job.pos()) + " " + BuiltInRegistries.BLOCK.getId(block)
                + " " + (job.triggerTick() - world.getGameTime()) + " " + job.priority().getValue());
    }

    static void put(BlockPos pos, BlockState state) {
        out.println("put " + at(pos) + " " + Block.getId(state));
        world.setBlock(pos, state, Block.UPDATE_KNOWN_SHAPE);
    }

    static void put(BlockPos pos, Block block) {
        put(pos, block.defaultBlockState());
    }

    static void light(BlockPos pos) {
        out.println("light " + at(pos));
        recording = true;
        world.setBlockAndUpdate(pos, BaseFireBlock.getState(world, pos));
        recording = false;
    }

    static ServerPlayer player() {
        var server = world.getServer();
        var player = new ServerPlayer(server, world, new GameProfile(UUID.randomUUID(), "probe"),
            ClientInformation.createDefault());
        player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND),
            player, CommonListenerCookie.createInitial(player.getGameProfile(), false)) {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet) {}
            @Override public boolean hasClientLoaded() { return true; }
        };
        player.setGameMode(GameType.SURVIVAL);
        player.setPos(12.5, 180.5, 8.5);
        world.addNewPlayer(player);
        return player;
    }

    static void ready(ServerLevel level) throws Exception {
        world = level;
        var server = world.getServer();
        for (int x = 0; x <= 1; x++) {
            world.setChunkForced(x, 0, true);
            world.getChunk(x, 0);
        }
        var wait = GameTestServer.class.getDeclaredMethod("waitUntilNextTick");
        wait.setAccessible(true);
        var chunks = world.getChunkSource();
        var poll = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        var count = net.minecraft.server.MinecraftServer.class.getDeclaredField("tickCount");
        count.setAccessible(true);
        long deadline = System.nanoTime() + 120_000_000_000L;
        while (!world.isPositionTickingWithEntitiesLoaded(0) || !world.isPositionTickingWithEntitiesLoaded(1)) {
            wait.invoke(server);
            count.setInt(server, count.getInt(server) + 1);
            for (int task = 0; task < 128 && (boolean) poll.invoke(server); task++) {}
            long clock = world.getGameTime();
            world.tick(() -> true);
            Thread.sleep(1);
            server.getWorldData().overworldData().setGameTime(clock);
            for (int task = 0; task < 128 && chunks.pollTask(); task++) {}
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Chunks not ready");
        }
    }

    static void plot(String name, Difficulty difficulty, boolean rain, String biome, int radius) {
        recording = false;
        var server = world.getServer();
        world.getBlockTicks().clearArea(AREA);
        world.getFluidTicks().clearArea(AREA);
        for (var p : BlockPos.betweenClosed(8, 176, 1, 22, 192, 15)) {
            if (!world.getBlockState(p).isAir()) world.setBlock(p, Blocks.AIR.defaultBlockState(), Block.UPDATE_KNOWN_SHAPE);
        }
        server.setDifficulty(difficulty, true);
        world.setRainLevel(rain ? 1 : 0);
        world.getGameRules().set(GameRules.FIRE_SPREAD_RADIUS_AROUND_PLAYER, radius, server);
        if (world == server.overworld()) {
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
                "fillbiome 4 172 0 27 195 15 minecraft:" + biome);
        }
        tick = 0;
        world.getRandom().setSeed(42);
        out.println("plot " + name + " " + world.dimension().identifier().getPath() + " "
            + world.getDifficulty().ordinal() + " " + rain + " " + biome + " " + radius);
    }

    // Sky visibility can otherwise reflect the previous plot while the
    // asynchronous light worker is still draining its queue.
    static void settleSky() throws Exception {
        var light = world.getChunkSource().getLightEngine();
        for (int x = 0; x <= 1; x++) {
            var done = light.waitForPendingTasks(x, 0);
            long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(30);
            while (!done.isDone()) {
                light.tryScheduleUpdate();
                if (System.nanoTime() >= deadline) throw new IllegalStateException("Light worker stalled");
                Thread.sleep(1);
            }
            done.join();
        }
    }

    static void advance(int ticks, boolean lava) throws Exception {
        advance(ticks, lava, null);
    }

    static void advance(int ticks, boolean lava, Entity projectileOrBolt) throws Exception {
        out.println((lava ? "lava " : "run ") + ticks);
        recording = true;
        var time = world.getServer().getWorldData().overworldData();
        for (tick = 1; tick <= ticks; tick++) {
            if (world.isRaining() && (changed || tick == 1)) settleSky();
            changed = false;
            time.setGameTime(time.getGameTime() + 1);
            world.getRandom().setSeed(42 + tick * 100003L);
            world.getBlockTicks().tick(world.getGameTime(), 65536, (p, block) -> {
                var state = world.getBlockState(p);
                if (AREA.isInside(p) && state.is(block)) state.tick(world, p, world.getRandom());
            });
            if (lava) {
                if (!world.getBlockState(P).is(Blocks.LAVA)) throw new IllegalStateException("Lava missing");
                world.getBlockState(P).randomTick(world, P, world.getRandom());
            }
            if (projectileOrBolt != null && !projectileOrBolt.isRemoved()) projectileOrBolt.tick();
            for (var entity : world.getEntitiesOfClass(PrimedTnt.class, new AABB(P).inflate(6))) {
                out.println(tick + " tnt " + at(entity.blockPosition()) + " " + entity.getFuse());
                entity.discard();
            }
        }
        recording = false;
        out.flush();
    }

    static void house() {
        for (int x = -2; x <= 2; x++) {
            for (int z = -2; z <= 2; z++) {
                put(P.offset(x, -1, z), Blocks.OAK_PLANKS);
                put(P.offset(x, 3, z), Blocks.OAK_PLANKS);
                if (Math.max(Math.abs(x), Math.abs(z)) == 2) {
                    for (int y = 0; y < 3; y++) put(P.offset(x, y, z), Blocks.OAK_PLANKS);
                }
            }
        }
        put(P.below(), Blocks.NETHERRACK);
        light(P);
    }

    static Block wool() {
        return BuiltInRegistries.BLOCK.getValue(net.minecraft.resources.Identifier.withDefaultNamespace("white_wool"));
    }

    static void fuels() {
        put(P.below(), Blocks.NETHERRACK);
        put(P.east(), wool());
        put(P.west(), Blocks.OAK_LEAVES.defaultBlockState().setValue(BlockStateProperties.PERSISTENT, true));
        put(P.north(), Blocks.TNT);
        put(P.south(), Blocks.OAK_SLAB.defaultBlockState().setValue(BlockStateProperties.WATERLOGGED, true));
        put(P.above(2), Blocks.OAK_LOG);
        put(P.above(5), wool());
        light(P);
    }

    static void lightning() throws Exception {
        for (int x = -1; x <= 1; x++) {
            for (int z = -1; z <= 1; z++) put(P.offset(x, -1, z), Blocks.OAK_PLANKS);
        }
        var bolt = new LightningBolt(EntityTypes.LIGHTNING_BOLT, world);
        bolt.setPos(Vec3.atBottomCenterOf(P));
        bolt.getRandom().setSeed(3);
        out.println("bolt 3");
        recording = true;
        bolt.tick();
        recording = false;
        advance(100, false, bolt);
    }

    // The launch has scatter even when the world's seed is reset. Measure
    // the distribution separately from the flight and impact of one shot.
    static void dispersion(BlockPos nozzle, BlockState state, DispenserBlockEntity box) {
        int samples = 4096;
        double y = 0, x2 = 0, y2 = 0;
        for (int n = 0; n < samples; n++) {
            box.setItem(0, new ItemStack(Items.FIRE_CHARGE, 2));
            state.tick(world, nozzle, world.getRandom());
            var shot = world.getEntitiesOfClass(SmallFireball.class, new AABB(nozzle).inflate(3)).getFirst();
            var v = shot.getDeltaMovement();
            y += v.y;
            x2 += v.x * v.x;
            y2 += (v.y + 1) * (v.y + 1);
            shot.discard();
        }
        out.println("scatter " + samples + " " + y / samples + " " + Math.sqrt(x2 / samples)
            + " " + Math.sqrt(y2 / samples));
    }

    static void plots(GameTestServer server) throws Exception {
        for (var key : List.of(Level.NETHER, Level.END, Level.OVERWORLD)) {
            ready(server.getLevel(key));
            plot("eternal", Difficulty.NORMAL, false, "plains", -1);
            var floors = List.of(Blocks.BEDROCK, Blocks.MAGMA_BLOCK, Blocks.NETHERRACK, Blocks.SOUL_SOIL, Blocks.STONE);
            for (int i = 0; i < floors.size(); i++) {
                var p = P.offset((i - 2) * 2, 0, 0);
                put(p.below(), floors.get(i));
                light(p);
            }
            advance(2000, false);
            if (world != server.overworld()) {
                var observer = player();
                for (int radius : new int[]{1, 128}) {
                    plot("radius", Difficulty.NORMAL, false, "plains", radius);
                    fuels();
                    advance(800, false);
                }
                world.removePlayerImmediately(observer, Entity.RemovalReason.DISCARDED);
            }
        }
        var player = player();
        plot("distance", Difficulty.NORMAL, false, "plains", 3);
        for (var mode : List.of(GameType.SURVIVAL, GameType.SPECTATOR, GameType.CREATIVE)) {
            player.setGameMode(mode);
            for (var offset : List.of(new Vec3(0, 0, 0), new Vec3(3, 0, 0), new Vec3(-3, 0, 0),
                    new Vec3(3.1, 0, 0), new Vec3(-3.1, 0, 0), new Vec3(0, 4, 0), new Vec3(2, 2, 2),
                    new Vec3(2.5, 0, 2.5), new Vec3(0, -4, 0), new Vec3(2.5, -0.5, -0.5),
                    new Vec3(2.49, -0.5, -0.5), new Vec3(-3.5, -0.5, -0.5))) {
                player.setPos(Vec3.atCenterOf(P).add(offset));
                out.println("player " + mode.getName() + " " + player.getX() + " " + player.getY() + " "
                    + player.getZ() + " " + world.canSpreadFireAround(P));
            }
        }
        player.setPos(12.5, 180.5, 8.5);
        player.setGameMode(GameType.SURVIVAL);
        for (int radius : new int[]{-1, 0, 1, 3, 4, 128}) {
            plot("radius", Difficulty.NORMAL, false, "plains", radius);
            fuels();
            advance(800, false);
        }
        for (var difficulty : Difficulty.values()) {
            plot("house", difficulty, false, "plains", 128);
            house();
            advance(900, false);
            plot("bolt", difficulty, false, "plains", 128);
            lightning();
        }
        plot("no_lightning_fire", Difficulty.HARD, false, "plains", 0);
        lightning();
        plot("shelter", Difficulty.NORMAL, true, "plains", 128);
        house();
        advance(900, false);
        for (var biome : List.of("plains", "jungle", "desert")) {
            for (boolean rain : new boolean[]{false, true}) {
                plot("climate", Difficulty.NORMAL, rain, biome, 128);
                fuels();
                put(P.west(4).below(), Blocks.OAK_PLANKS);
                light(P.west(4));
                advance(1600, false);
            }
        }
        for (int radius : new int[]{0, 1, 128}) {
            plot("lava", Difficulty.NORMAL, false, "plains", radius);
            for (int x = -2; x <= 2; x++) for (int z = -2; z <= 2; z++) {
                if (x != 0 || z != 0) put(P.offset(x,0,z), Blocks.OAK_PLANKS);
            }
            put(P.above(3), wool());
            put(P.offset(1,0,1), Blocks.OAK_SLAB.defaultBlockState().setValue(BlockStateProperties.WATERLOGGED, true));
            put(P, Blocks.LAVA);
            advance(100, true);
        }
        plot("charge", Difficulty.NORMAL, false, "plains", 128);
        put(P.below(), Blocks.OAK_PLANKS);
        var ball = new SmallFireball(world, 15.5, 182.5, 8.5, new Vec3(0,-1,0));
        out.println("charge");
        advance(120, false, ball);
        plot("dispenser", Difficulty.NORMAL, false, "plains", 128);
        put(P.below(), Blocks.OAK_PLANKS);
        var nozzle = P.above(2);
        var state = Blocks.DISPENSER.defaultBlockState().setValue(BlockStateProperties.FACING, Direction.DOWN);
        put(nozzle, state);
        var box = (DispenserBlockEntity) world.getBlockEntity(nozzle);
        dispersion(nozzle, state, box);
        world.getRandom().setSeed(42);
        box.setItem(0, new ItemStack(Items.FIRE_CHARGE, 2));
        state.tick(world, nozzle, world.getRandom());
        var fired = world.getEntitiesOfClass(SmallFireball.class, new AABB(nozzle).inflate(3)).getFirst();
        out.println("dispense " + box.getItem(0).getCount() + " " + fired.getX() + " " + fired.getY() + " " + fired.getZ());
        advance(120, false, fired);
        world.removePlayerImmediately(player, Entity.RemovalReason.DISCARDED);
        plot("save", Difficulty.NORMAL, false, "plains", -1);
        house();
        advance(120, false);
        server.saveEverything(true, true, true);
    }

    static void surface(String biome, boolean rain, int limit) throws Exception {
        plot("surface", Difficulty.NORMAL, rain, biome, 0);
        world.getGameRules().set(GameRules.MAX_SNOW_ACCUMULATION_HEIGHT, limit, world.getServer());
        out.println("limit " + limit);
        for (int x = -5; x <= 5; x++) put(P.east(x).below(), Blocks.GRASS_BLOCK);
        put(P.west(5), Blocks.SHORT_GRASS);
        put(P.west(4), Blocks.DANDELION);
        put(P.west(3), Blocks.FERN);
        put(P.west(2).below(), Blocks.WATER);
        put(P.west().below(), Blocks.WATER.defaultBlockState().setValue(BlockStateProperties.LEVEL, 1));
        put(P.east().above(2), Blocks.GLASS);
        put(P.east(2).below(), Blocks.ICE);
        put(P.east(3), Blocks.SNOW);
        put(P.east(5).below(), Blocks.WATER);
        put(P.east(5).south(), Blocks.GLOWSTONE);
        put(P.north(3).below(), Blocks.WATER);
        for (var d : Direction.Plane.HORIZONTAL) put(P.north(3).below().relative(d), Blocks.WATER);
        settleSky();
        out.println("columns");
        recording = true;
        for (tick = 1; tick <= 10; tick++) {
            world.getRandom().setSeed(42 + tick);
            for (int x = -5; x <= 5; x++) world.tickPrecipitation(P.east(x));
            world.tickPrecipitation(P.north(3));
        }
        recording = false;
        put(P, Blocks.ICE);
        put(P.west(5), Blocks.SNOW);
        put(P.south(), Blocks.GLOWSTONE);
        put(P.west(5).south(), Blocks.GLOWSTONE);
        settleSky();
        out.println("melt");
        recording = true;
        for (var pos : List.of(P, P.west(5))) world.getBlockState(pos).randomTick(world, pos, world.getRandom());
        recording = false;
    }

    static Block named(String id) {
        return BuiltInRegistries.BLOCK.getValue(net.minecraft.resources.Identifier.withDefaultNamespace(id));
    }

    static void targets() throws Exception {
        plot("targets", Difficulty.HARD, true, "plains", 0);
        var select = ServerLevel.class.getDeclaredMethod("findLightningTargetAround", BlockPos.class);
        select.setAccessible(true);
        for (int x = -4; x <= 4; x++) put(P.east(x).below(), Blocks.STONE);
        for (int pass = 0; pass < 5; pass++) {
            if (pass == 1) {
                for (int x : new int[]{-2, 2}) {
                    var cow = EntityTypes.COW.create(world, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
                    cow.setPos(Vec3.atBottomCenterOf(P.east(x)));
                    world.addFreshEntity(cow);
                    out.println("cow " + at(cow.blockPosition()));
                }
            }
            if (pass == 2) {
                put(P.east(4), named("lightning_rod"));
                put(P.west(3), named("waxed_lightning_rod"));
            }
            if (pass == 3) put(P.west(3).above(2), Blocks.STONE);
            if (pass == 4) put(P.east(4).above(), Blocks.TORCH);
            var poll = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("pollTask");
            poll.setAccessible(true);
            for (int tasks = 0; tasks < 256 && (boolean) poll.invoke(world.getServer()); tasks++) {}
            settleSky();
            for (int x = -4; x <= 4; x++) {
                int seed = 42 + x * 100003;
                world.getRandom().setSeed(seed);
                var hit = (BlockPos) select.invoke(world, P.east(x));
                out.println("target " + seed + " " + x + " " + at(hit));
            }
        }
        clearMobs();

        // Isolate each positive edge of the search box from competing targets.
        plot("edges", Difficulty.HARD, true, "plains", 0);
        for (int x : new int[]{1, -3}) put(P.east(x).below(), Blocks.STONE);
        var cow = EntityTypes.COW.create(world, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
        cow.setPos(Vec3.atBottomCenterOf(P.east(4)));
        world.addFreshEntity(cow);
        out.println("cow " + at(cow.blockPosition()));
        var spectator = player();
        spectator.setGameMode(GameType.SPECTATOR);
        spectator.setPos(Vec3.atBottomCenterOf(P.west(3).south(3)));
        out.println("spectator " + at(spectator.blockPosition()));
        settleSky();
        for (int x : new int[]{1, -3}) {
            world.getRandom().setSeed(42);
            out.println("target 42 " + x + " " + at((BlockPos) select.invoke(world, P.east(x))));
        }
        world.removePlayerImmediately(spectator, Entity.RemovalReason.DISCARDED);
        clearMobs();
    }

    static void clearMobs() {
        world.getEntitiesOfClass(net.minecraft.world.entity.Mob.class, new AABB(P).inflate(30)).forEach(Entity::discard);
    }

    static void bolt(boolean visual, Difficulty difficulty) throws Exception {
        plot("strike", difficulty, false, "plains", -1);
        put(P.below(2), Blocks.STONE);
        put(P.below(3), Blocks.REDSTONE_LAMP);
        put(P.below(), named("lightning_rod"));
        put(P.east().below(), Blocks.REDSTONE_LAMP);
        for (var type : List.of(EntityTypes.CREEPER, EntityTypes.PIG, EntityTypes.VILLAGER, EntityTypes.MOOSHROOM, EntityTypes.COW)) {
            var mob = type.create(world, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
            if (mob == null && difficulty == Difficulty.PEACEFUL) continue;
            mob.setPos(Vec3.atBottomCenterOf(P));
            world.addFreshEntity(mob);
        }
        var bolt = new LightningBolt(EntityTypes.LIGHTNING_BOLT, world);
        bolt.setVisualOnly(visual);
        bolt.setPos(Vec3.atBottomCenterOf(P));
        bolt.getRandom().setSeed(3);
        out.println("strike " + visual);
        recording = true;
        for (tick = 0; tick < 2; tick++) {
            bolt.tick();
            for (var mob : world.getEntitiesOfClass(net.minecraft.world.entity.Mob.class, new AABB(P).inflate(4))) {
                String detail = mob instanceof net.minecraft.world.entity.monster.Creeper c ? "" + c.isPowered()
                    : mob instanceof net.minecraft.world.entity.animal.cow.MushroomCow m ? m.getVariant().getSerializedName() : "-";
                out.println(tick + " mob " + BuiltInRegistries.ENTITY_TYPE.getKey(mob.getType()).getPath()
                    + " " + mob.getHealth() + " " + detail + " " + mob.getRemainingFireTicks());
            }
            out.println(tick + " hits " + bolt.getHitEntities().count() + " " + bolt.getBlocksSetOnFire());
        }
        recording = false;
        advance(14, false);
        clearMobs();
    }

    // Reset every snowy cell after a chunk pass. The changed-cell count
    // includes collisions between samples and excludes all unrelated ticks.
    static void sampling() throws Exception {
        plot("sampling", Difficulty.NORMAL, true, "snowy_plains", 0);
        var server = world.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
            "fillbiome 0 172 0 15 195 15 minecraft:snowy_plains");
        var chunk = world.getChunk(0, 0);
        var floor = BlockPos.betweenClosed(0, 179, 0, 15, 179, 15);
        for (var pos : floor) world.setBlock(pos, Blocks.STONE.defaultBlockState(), Block.UPDATE_KNOWN_SHAPE);
        settleSky();
        int trials = 2048;
        for (int speed : new int[]{0, 3, 48, 96}) {
            world.getRandom().setSeed(42);
            int snow = 0;
            for (int i = 0; i < trials; i++) {
                world.tickChunk(chunk, speed);
                for (var pos : floor) {
                    if (!world.getBlockState(pos.above()).is(Blocks.SNOW)) continue;
                    snow++;
                    world.setBlock(pos.above(), Blocks.AIR.defaultBlockState(), Block.UPDATE_KNOWN_SHAPE);
                }
            }
            out.println("sample " + trials + " " + speed + " " + snow);
        }
    }

    static void traps() throws Exception {
        plot("traps", Difficulty.HARD, true, "plains", 0);
        var server = world.getServer();
        var chunk = world.getChunk(0, 0);
        world.setThunderLevel(1);
        world.getGameRules().set(GameRules.SPAWN_MOBS, true, server);
        for (int x = 0; x < 16; x++) for (int z = 0; z < 16; z++)
            world.setBlock(new BlockPos(x, 179, z), Blocks.STONE.defaultBlockState(), Block.UPDATE_KNOWN_SHAPE);
        settleSky();
        var area = new AABB(P).inflate(40);
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
            "fillbiome 0 172 0 15 195 15 minecraft:plains");
        world.getRandom().setSeed(42);
        int samples = 120000000;
        for (int n = 0; n < samples; n++) world.tickThunder(chunk);
        var strikes = world.getEntitiesOfClass(LightningBolt.class, area);
        var horses = world.getEntitiesOfClass(SkeletonHorse.class, area);
        out.println("trials " + samples + " " + strikes.size() + " " + horses.size()
            + " " + world.getCurrentDifficultyAt(P).getEffectiveDifficulty());
        strikes.forEach(Entity::discard);
        clearMobs();
        var horse = new SkeletonHorse(EntityTypes.SKELETON_HORSE, world);
        horse.setPos(Vec3.atBottomCenterOf(P));
        horse.setTrap(true);
        world.addFreshEntity(horse);
        var visitor = player();
        visitor.setPos(Vec3.atBottomCenterOf(P.west(12)));
        for (int t = 0; t < 20; t++) {
            if (t == 10) visitor.setPos(Vec3.atBottomCenterOf(P.west(8)));
            horse.tick();
            out.println("trap " + t + " " + horse.isTrap() + " "
                + world.getEntitiesOfClass(SkeletonHorse.class, area).size()
                + " " + world.getEntitiesOfClass(net.minecraft.world.entity.monster.skeleton.Skeleton.class, area).stream()
                    .filter(Entity::isPassenger).count()
                + " " + world.getEntitiesOfClass(LightningBolt.class, area).size());
            if (t == 10) {
                for (var mount : world.getEntitiesOfClass(SkeletonHorse.class, area)) {
                    var rider = (net.minecraft.world.entity.LivingEntity) mount.getFirstPassenger();
                    out.println("rider " + (mount == horse) + " " + mount.getInvulnerableTime()
                        + " " + rider.getInvulnerableTime() + " " + rider.getMainHandItem().isEnchanted()
                        + " " + rider.getItemBySlot(EquipmentSlot.HEAD).isEnchanted());
                }
            }
        }
        world.removePlayerImmediately(visitor, Entity.RemovalReason.DISCARDED);
        clearMobs();

        // Each rider has its own random stream. Seed the provider separately
        // so every enchantment and level can be compared exactly.
        var provider = net.minecraft.resources.ResourceKey.create(net.minecraft.core.registries.Registries.ENCHANTMENT_PROVIDER,
            net.minecraft.resources.Identifier.withDefaultNamespace("mob_spawn_equipment"));
        for (int inhabited : new int[]{0, 725000, 3600000}) {
            chunk.setInhabitedTime(inhabited);
            var difficulty = world.getCurrentDifficultyAt(P);
            for (var item : List.of(Items.BOW, Items.IRON_HELMET)) {
                for (int seed = 0; seed < 32; seed++) {
                    var stack = new ItemStack(item);
                    net.minecraft.world.item.enchantment.EnchantmentHelper.enchantItemFromProvider(
                        stack, world.registryAccess(), provider, difficulty, net.minecraft.util.RandomSource.create(seed));
                    var rolls = stack.getEnchantments().entrySet().stream()
                        .map(e -> e.getKey().unwrapKey().orElseThrow().identifier() + "=" + e.getIntValue())
                        .sorted().toList();
                    out.println("gear " + seed + " " + difficulty.getSpecialMultiplier() + " "
                        + BuiltInRegistries.ITEM.getKey(item) + " " + String.join(" ", rolls));
                }
            }
        }
    }

    static boolean earned(ServerPlayer player, String id) {
        var key = net.minecraft.resources.Identifier.withDefaultNamespace("adventure/" + id);
        var entry = world.getServer().getAdvancements().get(key);
        return player.getAdvancements().getOrStartProgress(entry).isDone();
    }

    static void criteria(ServerPlayer player) throws Exception {
        plot("criteria", Difficulty.NORMAL, false, "plains", 0);
        var server = world.getServer();
        player.setPos(Vec3.atBottomCenterOf(P.west(12)));
        for (boolean direct : new boolean[]{false, true}) {
            var villager = EntityTypes.VILLAGER.create(world, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
            villager.setPos(Vec3.atBottomCenterOf(direct ? P : P.east(6)));
            world.addFreshEntity(villager);
            var bolt = new LightningBolt(EntityTypes.LIGHTNING_BOLT, world);
            bolt.setPos(Vec3.atBottomCenterOf(P));
            if (direct) bolt.setCause(player);
            for (int i = 0; !bolt.isRemoved() && i < 100; i++) bolt.tick();
            out.println("earned " + direct + " " + earned(player, "lightning_rod_with_villager_no_fire")
                + " " + earned(player, "very_very_frightening"));
            clearMobs();
        }
        put(P.below(), named("lightning_rod"));
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
            "summon lightning_bolt 17 180 8 {visual:1b}");
        for (var bolt : world.getEntitiesOfClass(LightningBolt.class, new AABB(P).inflate(6))) {
            bolt.tick();
            out.println("summoned " + at(bolt.blockPosition()) + " " + world.getBlockState(P.below()).getValue(BlockStateProperties.POWERED));
            bolt.discard();
        }
    }

    static void packets() throws Exception {
        out.println("plot weather overworld 2 false plains 0");
        var server = world.getServer();
        var recorder = new Connection(PacketFlow.SERVERBOUND) {
            @Override public <T extends net.minecraft.network.PacketListener> void setupInboundProtocol(
                net.minecraft.network.ProtocolInfo<T> protocol, T listener) {}
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                    io.netty.channel.ChannelFutureListener listener, boolean flush) {
                if (!(packet instanceof net.minecraft.network.protocol.game.ClientboundGameEventPacket event)) return;
                var type = event.getEvent();
                String name = type == event.START_RAINING ? "start" : type == event.STOP_RAINING ? "stop"
                    : type == event.RAIN_LEVEL_CHANGE ? "rain" : type == event.THUNDER_LEVEL_CHANGE ? "thunder" : null;
                if (name != null) out.println(tick + " " + name + " " + Float.floatToIntBits(event.getParam()));
            }
        };
        var profile = new GameProfile(new UUID(0, 80), "Storm");
        var player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
        world.setRainLevel(0);
        world.setThunderLevel(0);
        var weather = world.getWeatherData();
        weather.setClearWeatherTime(0);
        weather.setRaining(false);
        weather.setThundering(false);
        out.println("packets");
        server.getPlayerList().placeNewPlayer(recorder, player, CommonListenerCookie.createInitial(profile, false));
        player.connection.handleAcceptPlayerLoad(new net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket());
        var cycle = ServerLevel.class.getDeclaredMethod("advanceWeatherCycle");
        cycle.setAccessible(true);
        for (tick = 1; tick <= 240; tick++) {
            if (tick == 1 || tick == 135) {
                weather.setRaining(tick == 1);
                weather.setThundering(tick == 1);
                weather.setThunderTime(6000);
                weather.setRainTime(6000);
            }
            if (tick == 60 || tick == 70 || tick == 111 || tick == 120) {
                String dimension = tick == 60 ? "the_nether" : tick == 111 ? "the_end" : "overworld";
                server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
                    "execute in minecraft:" + dimension + " run teleport Storm 12 180 8");
                player.connection.handleAcceptPlayerLoad(new net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket());
                out.println(tick + " enter " + player.level().dimension().identifier().getPath());
            }
            cycle.invoke(world);
        }
        criteria(player);
        player.setPos(Vec3.atBottomCenterOf(P.west(40)));
    }

    static void copper() {
        for (int seed : new int[]{3, 42, 175, 544}) {
            plot("copper", Difficulty.PEACEFUL, false, "plains", -1);
            for (int x = -3; x <= 3; x++) for (int z = -3; z <= 3; z++) {
                var b = switch (x) {
                    case 1 -> "waxed_oxidized_copper";
                    case -1 -> "weathered_copper_chest";
                    case 2 -> "exposed_cut_copper";
                    default -> "oxidized_copper";
                };
                put(P.offset(x, -2, z), named(b));
            }
            if (seed != 3) put(P.below(), named("oxidized_lightning_rod"));
            var bolt = new LightningBolt(EntityTypes.LIGHTNING_BOLT, world);
            bolt.setVisualOnly(seed == 42);
            bolt.setPos(Vec3.atBottomCenterOf(seed == 3 ? P.below() : P));
            bolt.getRandom().setSeed(123);
            world.getRandom().setSeed(seed);
            out.println("clean " + seed);
            recording = true;
            bolt.tick();
            recording = false;
        }
    }

    static void weather(ServerLevel level) throws Exception {
        var cycle = ServerLevel.class.getDeclaredMethod("advanceWeatherCycle");
        cycle.setAccessible(true);
        var data = level.getWeatherData();
        data.setClearWeatherTime(0);
        level.getGameRules().set(GameRules.ADVANCE_WEATHER, true, level.getServer());
        for (boolean thunder : List.of(false, true)) {
            for (boolean active : List.of(false, true)) {
                int low = Integer.MAX_VALUE, high = 0;
                level.getRandom().setSeed(42);
                data.setRaining(active);
                data.setThundering(active);
                // Force just one timer to draw on each step.
                for (int i = 0; i < 3000000; i++) {
                    data.setRainTime(thunder ? 2 : 0);
                    data.setThunderTime(thunder ? 0 : 2);
                    cycle.invoke(level);
                    int ticks = thunder ? data.getThunderTime() : data.getRainTime();
                    low = Math.min(low, ticks);
                    high = Math.max(high, ticks);
                }
                out.printf("%s %b %d %d%n", thunder ? "thunder" : "rain", active, low, high);
            }
        }
    }

    static void storms(GameTestServer server) throws Exception {
        ready(server.overworld());
        for (int limit : new int[]{0, 1, 4, 8}) surface("snowy_plains", true, limit);
        surface("snowy_plains", false, 4);
        surface("plains", true, 4);
        surface("taiga", true, 4);
        targets();
        copper();
        bolt(false, Difficulty.NORMAL);
        bolt(true, Difficulty.NORMAL);
        bolt(false, Difficulty.PEACEFUL);
        packets();
        sampling();
        traps();
    }

    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("fire");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            server.overworld().getGameRules().set(GameRules.RANDOM_TICK_SPEED, 0, server);
            try (var stream = Files.newBufferedWriter(Path.of("fire.txt"), StandardOpenOption.CREATE, StandardOpenOption.APPEND)) {
                out = new PrintWriter(stream);
                if (args[0].equals("plots")) plots(server);
                else if (args[0].equals("storm")) storms(server);
                else if (args[0].equals("weather")) weather(server.overworld());
                else {
                    ready(server.overworld());
                    if (!world.getBlockState(P).is(Blocks.FIRE)) throw new IllegalStateException("Fire not restored");
                    world.getGameRules().set(GameRules.FIRE_SPREAD_RADIUS_AROUND_PLAYER, -1, server);
                    server.setDifficulty(Difficulty.NORMAL, true);
                    out.println("reload");
                    advance(600, false);
                    out.println("end");
                }
                out.close();
            }

        } catch (Throwable failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }
}
