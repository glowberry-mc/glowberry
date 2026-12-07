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
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.ticks.LevelChunkTicks;
import net.minecraft.world.ticks.ScheduledTick;

/** Drives vanilla's game-test world manually, without opening a network socket. */
public final class FluidProbe {
    record Edit(int tick, BlockPos min, BlockPos max, BlockState state) {}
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
        var runTasks = GameTestServer.class.getDeclaredMethod("waitUntilNextTick");
        runTasks.setAccessible(true);
        long deadline = System.nanoTime() + 60_000_000_000L;
        while (!world.isPositionTickingWithEntitiesLoaded(0)) {
            runTasks.invoke(server);
            for (int task = 0; task < 64 && world.getChunkSource().pollTask(); task++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Forced chunk did not become ready. Chunk ticking " + world.getChunkSource().isPositionTicking(0) + ", entities loaded " + world.areEntitiesLoaded(0));
            Thread.sleep(1);
        }
        String inspect = System.getenv("PATINAMC_PROBE_TICK_ORDER");
        try (var trace = Files.newBufferedWriter(Path.of(args[1]))) {
            for (Layout layout : layouts(Path.of(args[0]))) {
                world.getGameRules().set(GameRules.WATER_SOURCE_CONVERSION, layout.sources(), server);
                int[] previous = new int[16 * 16 * (layout.top() - layout.bottom() + 1)];
                for (int tick = 0; tick <= layout.ticks(); tick++) {
                    for (Edit edit : layout.edits()) {
                        if (edit.tick() == tick) {
                            for (BlockPos pos : BlockPos.betweenClosed(edit.min(), edit.max())) {
                                world.setBlock(pos, edit.state(), Block.UPDATE_ALL);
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
                    trace.newLine();
                    if (layout.name().equals(inspect)) dumpTicks(world, layout, tick);
                }
            }
        }
        server.close();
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
            var state = BlockStateParser.parseForBlock(BuiltInRegistries.BLOCK, fields[fields.length - 1], false).blockState();
            layout.edits().add(new Edit(number(fields, 0), min, max, state));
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
