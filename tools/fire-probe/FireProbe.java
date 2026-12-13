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
import net.minecraft.world.entity.LightningBolt;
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
