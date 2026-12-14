import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Optional;
import net.minecraft.SharedConstants;
import net.minecraft.commands.arguments.blocks.BlockStateParser;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.ticks.LevelChunkTicks;
import net.minecraft.world.ticks.ScheduledTick;

/** Drives vanilla's game-test world manually, without opening a network socket. */
public final class FluidProbe {
    record Edit(int tick, BlockPos min, BlockPos max, BlockState state, String bucket) {}
    record Layout(String name, int y, int ticks, int bottom, int top, boolean sources, List<Edit> edits) {}

    public static void main(String[] args) {
        try {
            run(args);
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static void run(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("fluids");
        var packs = ServerPacksSource.createPackRepository(storage);
        var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
        // Initialise the normal game-test world, then step its overworld ourselves.
        // The game-test runner would otherwise stop the server when its tests end.
        var initialise = GameTestServer.class.getDeclaredMethod("initServer");
        initialise.setAccessible(true);
        initialise.invoke(server);
        var world = server.overworld();
        world.getGameRules().set(GameRules.RANDOM_TICK_SPEED, 0, server);
        world.setChunkForced(0, 0, true);
        world.getChunk(0, 0);
        var runTasks = GameTestServer.class.getDeclaredMethod("waitUntilNextTick");
        runTasks.setAccessible(true);
        // A forced chunk can accept fluid ticks before the server will run them.
        // Finish loading its entities before stepping the level on its own.
        var poll = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        var ticks = net.minecraft.server.MinecraftServer.class.getDeclaredField("tickCount");
        ticks.setAccessible(true);
        long deadline = System.nanoTime() + 60_000_000_000L;
        while (!world.isPositionTickingWithEntitiesLoaded(0)) {
            runTasks.invoke(server);
            ticks.setInt(server, ticks.getInt(server) + 1);
            for (int task = 0; task < 256 && (boolean) poll.invoke(server); task++) {}
            for (int task = 0; task < 256 && world.getChunkSource().pollTask(); task++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Forced chunk did not become ready");
            Thread.sleep(1);
        }
        String inspect = System.getenv("GLOWBERRY_PROBE_TICK_ORDER");
        var report = new ArrayList<String>();
        for (var state : Block.BLOCK_STATE_REGISTRY) {
            var name = BuiltInRegistries.BLOCK.getKey(state.getBlock()).getPath();
            if (name.endsWith("_wall_head") || name.endsWith("_wall_skull")) {
                report.add("wall-head " + Block.getId(state) + " " + name + " " + state.getOcclusionShape().isEmpty());
            }
            if (name.endsWith("copper_grate") && !state.getFluidState().isEmpty()) {
                report.add("copper-grate " + Block.getId(state) + " " + name
                    + " " + state.getFluidState().isSource() + " " + state.getFluidState().isFalling());
            }
        }
        Files.write(Path.of(args[1]).resolveSibling("winter-states.txt"), report);
        try (var trace = Files.newBufferedWriter(Path.of(args[1]))) {
            for (Layout layout : layouts(Path.of(args[0]))) {
                world.getGameRules().set(GameRules.WATER_SOURCE_CONVERSION, layout.sources(), server);
                int[] previous = new int[16 * 16 * (layout.top() - layout.bottom() + 1)];
                for (int tick = 0; tick <= layout.ticks(); tick++) {
                    for (Edit edit : layout.edits()) {
                        if (edit.tick() == tick) {
                            for (BlockPos pos : BlockPos.betweenClosed(edit.min(), edit.max())) {
                                if (edit.bucket() != null) pour(world, pos, edit.bucket());
                                else world.setBlock(pos, edit.state(), Block.UPDATE_ALL);
                            }
                        }
                    }
                    if (tick != 0) world.tick(() -> true);
                    trace.write(layout.name() + " " + tick);
                    int index = 0;
                    for (int y = layout.bottom(); y <= layout.top(); y++) {
                        for (int z = 0; z < 16; z++) {
                            for (int x = 0; x < 16; x++, index++) {
                                int state = Block.getId(world.getBlockState(new BlockPos(x, layout.y() + y, z)));
                                if (previous[index] != state) {
                                    trace.write(" " + x + "," + y + "," + z + "=" + state);
                                    previous[index] = state;
                                }
                            }
                        }
                    }
                    if (layout.name().startsWith("sponge_") || layout.name().startsWith("bucket_")) {
                        var pending = (LevelChunkTicks<?>) world.getChunk(0, 0).getFluidTicks();
                        for (var entry : pending.getAll().sorted(Comparator.comparingLong(ScheduledTick::subTickOrder)).toList()) {
                            var pos = entry.pos();
                            int y = pos.getY() - layout.y();
                            if (layout.bottom() <= y && y <= layout.top()) {
                                trace.write(" t=" + pos.getX() + "," + y + "," + pos.getZ() + ":" +
                                    (entry.triggerTick() - world.getGameTime()));
                            }
                        }
                    }
                    trace.newLine();
                    if (layout.name().equals(inspect)) dumpTicks(world, layout, tick);
                }
            }
        }
        bottles(world, Path.of(args[1]).resolveSibling("bottles.txt"));
        server.close();
    }

    static void pour(ServerLevel world, BlockPos at, String bucket) {
        var player = new net.minecraft.world.entity.player.Player(world,
                new com.mojang.authlib.GameProfile(java.util.UUID.randomUUID(), "Swimmer")) {
            @Override public GameType gameMode() { return GameType.SURVIVAL; }
        };
        player.setPos(at.getX() + 0.5, at.getY() + 1, at.getZ() + 0.5);
        player.setXRot(90);
        var hand = net.minecraft.world.InteractionHand.MAIN_HAND;
        var item = BuiltInRegistries.ITEM.getValue(net.minecraft.resources.Identifier.parse(bucket));
        var stack = new net.minecraft.world.item.ItemStack(item);
        player.setItemInHand(hand, stack);
        if (!stack.use(world, player, hand).consumesAction()) throw new IllegalStateException(bucket);
    }

    static void bottles(ServerLevel world, Path path) throws Exception {
        var player = new net.minecraft.world.entity.player.Player(world,
                new com.mojang.authlib.GameProfile(java.util.UUID.randomUUID(), "Bottles")) {
            GameType mode = GameType.SURVIVAL;
            @Override public GameType gameMode() { return mode; }
        };
        var pos = new BlockPos(8, 250, 8);
        player.setPos(8.5, 252, 8.5);
        player.setXRot(90);
        var hand = net.minecraft.world.InteractionHand.MAIN_HAND;
        var lines = new ArrayList<String>();
        for (var name : List.of("water", "water[level=3]", "lava", "oak_slab[waterlogged=true]",
                "seagrass", "dirt", "coarse_dirt", "rooted_dirt", "grass_block", "stone")) {
            var state = BlockStateParser.parseForBlock(BuiltInRegistries.BLOCK, name, false).blockState();
            world.setBlock(pos, state, Block.UPDATE_CLIENTS);
            var bottle = new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.GLASS_BOTTLE);
            player.setItemInHand(hand, bottle);
            var filled = bottle.use(world, player, hand).consumesAction();
            for (var face : net.minecraft.core.Direction.values()) {
                world.setBlock(pos, state, Block.UPDATE_CLIENTS);
                var potion = net.minecraft.world.item.alchemy.PotionContents.createItemStack(
                    net.minecraft.world.item.Items.POTION, net.minecraft.world.item.alchemy.Potions.WATER);
                player.setItemInHand(hand, potion);
                var hit = new net.minecraft.world.phys.BlockHitResult(net.minecraft.world.phys.Vec3.atCenterOf(pos), face, pos, false);
                potion.useOn(new net.minecraft.world.item.context.UseOnContext(player, hand, hit));
                lines.add(Block.getId(state) + " " + filled + " " + face + " "
                    + Block.getId(world.getBlockState(pos)) + " " + player.getItemInHand(hand).getItem());
            }
        }
        player.mode = GameType.ADVENTURE;
        world.setBlock(pos, net.minecraft.world.level.block.Blocks.WATER.defaultBlockState(), Block.UPDATE_CLIENTS);
        var empty = new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.GLASS_BOTTLE);
        player.setItemInHand(hand, empty);
        lines.add("adventure " + empty.use(world, player, hand).consumesAction());
        Files.write(path, lines);
        world.removeBlock(pos, false);
    }

    static void dumpTicks(ServerLevel world, Layout layout, int tick) {
        var ticks = (LevelChunkTicks<?>) world.getChunk(0, 0).getFluidTicks();
        ticks.getAll()
            .filter(entry -> Math.abs(entry.pos().getY() - layout.y()) <= 5)
            .sorted(Comparator.comparingLong(ScheduledTick::subTickOrder))
            .forEach(entry -> {
                var pos = entry.pos();
                System.out.printf("pending %s %d %d,%d,%d due=%d order=%d%n",
                    layout.name(), tick, pos.getX(), pos.getY() - layout.y(), pos.getZ(),
                    entry.triggerTick() - world.getGameTime() + tick, entry.subTickOrder());
            });
    }

    static List<Layout> layouts(Path path) throws Exception {
        var layouts = new ArrayList<Layout>();
        Layout layout = null;
        for (String line : Files.readAllLines(path)) {
            line = line.strip();
            if (line.isEmpty() || line.startsWith("#")) continue;
            var fields = line.split("\\s+");
            if (fields[0].equals("case")) {
                layout = new Layout(fields[1], number(fields, 2), number(fields, 3),
                    number(fields, 4), number(fields, 5), Boolean.parseBoolean(fields[6]), new ArrayList<>());
                layouts.add(layout);
                continue;
            }
            var min = position(fields, 1, layout.y());
            var max = fields.length == 8 ? position(fields, 4, layout.y()) : min;
            String name = fields[fields.length - 1];
            boolean bucket = name.endsWith("_bucket");
            var state = bucket ? null : BlockStateParser.parseForBlock(BuiltInRegistries.BLOCK, name, false).blockState();
            layout.edits().add(new Edit(number(fields, 0), min, max, state, bucket ? name : null));
        }
        return layouts;
    }

    static BlockPos position(String[] fields, int first, int y) {
        return new BlockPos(number(fields, first), y + number(fields, first + 1), number(fields, first + 2));
    }

    static int number(String[] fields, int index) {
        return Integer.parseInt(fields[index]);
    }
}
