/*
 * Vanilla light engine reference harness.
 * Boots Mojang's registries, builds small in-memory worlds of unfinished chunks,
 * runs vanilla's chunk lighting stages, and dumps exact light values and
 * face occlusion results for parity testing against glowberry-light.
 */

import io.netty.buffer.ByteBuf;
import io.netty.buffer.Unpooled;
import java.io.BufferedWriter;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.BitSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.TreeMap;
import java.util.concurrent.CompletableFuture;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.SectionPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.resources.Identifier;
import net.minecraft.network.protocol.game.ClientboundLightUpdatePacket;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ChunkTaskDispatcher;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ThreadedLevelLightEngine;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.util.Util;
import net.minecraft.util.thread.ConsecutiveExecutor;
import net.minecraft.world.level.BlockGetter;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.LightLayer;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.SlabBlock;
import net.minecraft.world.level.block.StairBlock;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.piston.PistonHeadBlock;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.block.state.properties.Half;
import net.minecraft.world.level.block.state.properties.SlabType;
import net.minecraft.world.level.block.state.properties.StairsShape;
import net.minecraft.world.level.chunk.DataLayer;
import net.minecraft.world.level.chunk.LightChunk;
import net.minecraft.world.level.chunk.LightChunkGetter;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.world.level.chunk.UpgradeData;
import net.minecraft.world.level.chunk.status.ChunkPyramid;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.chunk.status.WorldGenContext;
import net.minecraft.world.level.lighting.LightEngine;
import net.minecraft.world.level.material.FluidState;
import net.minecraft.world.level.material.Fluids;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.phys.shapes.Shapes;
import net.minecraft.world.phys.shapes.VoxelShape;

public final class LightHarness {
    static PalettedContainerFactory containerFactory;
    static ServerLevel host;

    public static void main(String[] args) throws Exception {
        if (args.length != 2) {
            System.err.println("usage: LightHarness <output directory> <scratch directory>");
            System.exit(2);
        }
        Path outDir = Path.of(args[0]);
        Files.createDirectories(outDir);

        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        Path scratch = Path.of(args[1]);
        try (var storage = LevelStorageSource.createDefault(scratch).createAccess("fixtures")) {
            try (var server = GameTestServer.create(Thread.currentThread(), storage,
                    ServerPacksSource.createVanillaTrustedRepository(), Optional.empty(), false, 1)) {
                // Boot the headless server on this thread to supply the real chunk map.
                var initServer = GameTestServer.class.getDeclaredMethod("initServer");
                initServer.setAccessible(true);
                initServer.invoke(server);
                host = server.overworld();
                containerFactory = PalettedContainerFactory.create(host.registryAccess());

                dumpFaceOcclusion(outDir.resolve("occlusion_pairs.txt"));
                runTorchOpen(outDir.resolve("torch_open.txt"));
                runOpenAirSources(outDir.resolve("open_air_sources.txt"));
                runTorchSealedBox(outDir.resolve("torch_sealed_box.txt"));
                runGlowstoneUnderWater(outDir.resolve("glowstone_under_water.txt"));
                runSlabsAndStairs(outDir.resolve("slabs_and_stairs.txt"));
                runSkyOverhang(outDir.resolve("sky_overhang.txt"));
                runSavedBorderReference(outDir.resolve("saved_border.txt"));
                runRoofHole(outDir.resolve("roof_hole.txt"));
                runLeavesAndGlass(outDir.resolve("leaves_and_glass.txt"));
                runChunkAndSectionBorders(outDir.resolve("chunk_and_section_borders.txt"));
                runWorldTopAndBottom(outDir.resolve("world_top_and_bottom.txt"));
                runFreshFlatChunk(outDir.resolve("fresh_flat_chunk.txt"));
                runIncrementalOrder(outDir.resolve("incremental_order.txt"));
                runSectionLifecycle(outDir.resolve("section_lifecycle.txt"));
            }
        } finally {
            Util.shutdownExecutors();
        }
        System.out.println("Wrote reference dumps to " + outDir);
    }

    /**
     * Small in-memory world that supplies unfinished chunks to the lighting engine.
     */
    static final class MiniWorld implements LightChunkGetter, BlockGetter {
        final int minY;
        final int height;
        final Map<Long, ProtoChunk> chunks = new LinkedHashMap<>();
        final ArrayDeque<Runnable> work = new ArrayDeque<>();
        final ThreadedLevelLightEngine lightEngine;
        final WorldGenContext generation;
        /** Sections the engine reported as changed since the last dump: [sky, block] per packed chunk. */
        final Map<Long, BitSet[]> changed = new TreeMap<>();

        @Override
        public void onLightUpdate(LightLayer layer, SectionPos pos) {
            if (lightEngine == null) {
                return;
            }
            // Raw section ys, offset so the bit index is never negative; the server's filter is applied when dumping.
            BitSet[] sets = changed.computeIfAbsent(ChunkPos.pack(pos.x(), pos.z()), k -> new BitSet[] {new BitSet(), new BitSet()});
            sets[layer == LightLayer.SKY ? 0 : 1].set(pos.y() + 1024);
        }

        MiniWorld(int minY, int height, boolean hasSkyLight) {
            this.minY = minY;
            this.height = height;
            var worker = new ConsecutiveExecutor(work::addLast, "reference light");
            var dispatcher = new ChunkTaskDispatcher(worker, work::addLast);
            // Keep each fixture's light work on this thread so edits and dumps are ordered.
            this.lightEngine = new ThreadedLevelLightEngine(
                this, host.getChunkSource().chunkMap, hasSkyLight, worker, dispatcher
            );
            this.generation = new WorldGenContext(host, null, null, lightEngine, work::addLast, null);
        }

        ProtoChunk createChunk(int cx, int cz) {
            ChunkPos pos = new ChunkPos(cx, cz);
            ProtoChunk chunk = new ProtoChunk(pos, UpgradeData.EMPTY, this, containerFactory, null);
            chunks.put(ChunkPos.pack(cx, cz), chunk);
            return chunk;
        }

        void setBlockRaw(int x, int y, int z, BlockState state) {
            ProtoChunk chunk = chunks.get(ChunkPos.pack(x >> 4, z >> 4));
            if (chunk == null) {
                throw new IllegalArgumentException("Chunk not loaded for " + x + "," + y + "," + z);
            }
            chunk.setBlockState(new BlockPos(x, y, z), state, 0);
        }

        void fillRaw(int x0, int y0, int z0, int x1, int y1, int z1, BlockState state) {
            for (int y = y0; y <= y1; y++) {
                for (int z = z0; z <= z1; z++) {
                    for (int x = x0; x <= x1; x++) {
                        setBlockRaw(x, y, z, state);
                    }
                }
            }
        }

        /** Runs each vanilla lighting status across the fixture before starting the next one. */
        void lightFixtures() {
            for (ChunkStatus status : List.of(ChunkStatus.INITIALIZE_LIGHT, ChunkStatus.LIGHT)) {
                var step = ChunkPyramid.GENERATION_PYRAMID.getStepTo(status);
                for (ProtoChunk chunk : chunks.values()) {
                    finish(step.apply(generation, null, chunk));
                }
            }
        }

        void editBlock(int x, int y, int z, BlockState state) {
            setBlockRaw(x, y, z, state);
        }

        void runUpdates() {
            drain();
            lightEngine.tryScheduleUpdate();
            drain();
        }

        void finish(CompletableFuture<?> result) {
            runUpdates();
            if (!result.isDone()) {
                throw new IllegalStateException("Vanilla light task did not finish");
            }
            result.join();
        }

        void drain() {
            while (!work.isEmpty()) {
                work.removeFirst().run();
            }
        }

        @Override
        public LightChunk getChunkForLighting(int x, int z) {
            return chunks.get(ChunkPos.pack(x, z));
        }

        @Override
        public BlockGetter getLevel() {
            return this;
        }

        @Override
        public int getHeight() {
            return height;
        }

        @Override
        public int getMinY() {
            return minY;
        }

        @Override
        public BlockEntity getBlockEntity(BlockPos pos) {
            return null;
        }

        @Override
        public BlockState getBlockState(BlockPos pos) {
            ProtoChunk chunk = chunks.get(ChunkPos.pack(pos.getX() >> 4, pos.getZ() >> 4));
            return chunk == null ? Blocks.AIR.defaultBlockState() : chunk.getBlockState(pos);
        }

        @Override
        public FluidState getFluidState(BlockPos pos) {
            return Fluids.EMPTY.defaultFluidState();
        }
    }

    static void writeBox(BufferedWriter w, MiniWorld world, String label,
                         int x0, int y0, int z0, int x1, int y1, int z1) throws IOException {
        // The third field is reserved for the old update count.
        w.write("STEP " + label + " 0 " + x0 + " " + y0 + " " + z0 + " " + x1 + " " + y1 + " " + z1 + "\n");
        BlockPos.MutableBlockPos pos = new BlockPos.MutableBlockPos();
        var blockLayer = world.lightEngine.getLayerListener(LightLayer.BLOCK);
        var skyLayer = world.lightEngine.getLayerListener(LightLayer.SKY);
        StringBuilder sb = new StringBuilder();
        for (int y = y0; y <= y1; y++) {
            for (int z = z0; z <= z1; z++) {
                sb.setLength(0);
                for (int x = x0; x <= x1; x++) {
                    pos.set(x, y, z);
                    int b = blockLayer.getLightValue(pos);
                    int s = skyLayer.getLightValue(pos);
                    sb.append(Character.forDigit(b, 16));
                    sb.append(Character.forDigit(s, 16));
                }
                w.write(sb.toString());
                w.write('\n');
            }
        }
        writeLightPackets(w, world);
    }

    /** One LIGHT line per chunk with changed sections: the changed sets, then vanilla's light_update body in hex. */
    static void writeLightPackets(BufferedWriter w, MiniWorld world) throws IOException {
        for (Map.Entry<Long, BitSet[]> e : world.changed.entrySet()) {
            int cx = ChunkPos.getX(e.getKey());
            int cz = ChunkPos.getZ(e.getKey());
            BitSet rawSky = e.getValue()[0];
            BitSet rawBlock = e.getValue()[1];
            // What the server's chunk holder keeps: section ys from the min light section to the max, inclusive.
            BitSet sky = serverFilter(world, rawSky);
            BitSet block = serverFilter(world, rawBlock);
            ClientboundLightUpdatePacket packet = new ClientboundLightUpdatePacket(new ChunkPos(cx, cz), world.lightEngine, sky, block);
            ByteBuf buf = Unpooled.buffer();
            ClientboundLightUpdatePacket.STREAM_CODEC.encode(buf, packet);
            byte[] bytes = new byte[buf.readableBytes()];
            buf.readBytes(bytes);
            StringBuilder hex = new StringBuilder(bytes.length * 2);
            for (byte b : bytes) {
                hex.append(Character.forDigit((b >> 4) & 15, 16)).append(Character.forDigit(b & 15, 16));
            }
            w.write("LIGHT " + cx + " " + cz + " " + rawBits(rawSky) + " " + rawBits(rawBlock) + " " + bits(sky) + " " + bits(block) + " " + hex + "\n");
        }
        world.changed.clear();
    }

    static BitSet serverFilter(MiniWorld world, BitSet raw) {
        BitSet filter = new BitSet();
        int min = world.lightEngine.getMinLightSection();
        int max = world.lightEngine.getMaxLightSection();
        raw.stream().forEach(i -> {
            int y = i - 1024;
            if (y >= min && y <= max) {
                filter.set(y - min);
            }
        });
        return filter;
    }

    /** Section ys as reported by the engine. */
    static String rawBits(BitSet set) {
        StringBuilder sb = new StringBuilder("[");
        set.stream().forEach(i -> sb.append(sb.length() > 1 ? "," : "").append(i - 1024));
        return sb.append(']').toString();
    }

    static String bits(BitSet set) {
        StringBuilder sb = new StringBuilder("[");
        set.stream().forEach(i -> sb.append(sb.length() > 1 ? "," : "").append(i));
        return sb.append(']').toString();
    }

    static void writeSectionSummary(BufferedWriter w, MiniWorld world, int cx, int cz) throws IOException {
        w.write("SECTIONS " + cx + " " + cz + "\n");
        var blockListener = world.lightEngine.getLayerListener(LightLayer.BLOCK);
        var skyListener = world.lightEngine.getLayerListener(LightLayer.SKY);
        for (int sy = world.lightEngine.getMinLightSection(); sy < world.lightEngine.getMaxLightSection(); sy++) {
            SectionPos sp = SectionPos.of(cx, sy, cz);
            DataLayer bd = blockListener.getDataLayerData(sp);
            DataLayer sd = skyListener.getDataLayerData(sp);
            String bt = world.lightEngine.getDebugData(LightLayer.BLOCK, sp);
            String st = world.lightEngine.getDebugData(LightLayer.SKY, sp);
            w.write(sy + " " + bt + " " + (bd != null ? 1 : 0) + " " + st + " " + (sd != null ? 1 : 0) + "\n");
        }
    }

    static void dumpFaceOcclusion(Path out) throws IOException {
        // Group all block states by their occlusion shape + light occlusion flags
        Map<String, BlockState> reps = new LinkedHashMap<>();
        // Always include AIR and STONE
        reps.put("air", Blocks.AIR.defaultBlockState());
        reps.put("stone", Blocks.STONE.defaultBlockState());
        for (BlockState state : Block.BLOCK_STATE_REGISTRY) {
            if (state.canOcclude() && state.useShapeForLightOcclusion()) {
                String key = state.getOcclusionShape().toAabbs().toString();
                reps.putIfAbsent(key, state);
            }
        }
        List<BlockState> states = new ArrayList<>(reps.values());
        Direction[] dirs = Direction.values();

        try (BufferedWriter w = Files.newBufferedWriter(out)) {
            w.write("STATES " + states.size() + "\n");
            for (BlockState s : states) {
                w.write(Integer.toString(Block.getId(s)));
                w.write(' ');
            }
            w.write('\n');
            for (int i = 0; i < states.size(); i++) {
                BlockState a = states.get(i);
                StringBuilder line = new StringBuilder(states.size() * 6);
                for (int j = 0; j < states.size(); j++) {
                    BlockState b = states.get(j);
                    for (Direction dir : dirs) {
                        VoxelShape fa = LightEngine.getOcclusionShape(a, dir);
                        VoxelShape fb = LightEngine.getOcclusionShape(b, dir.getOpposite());
                        boolean occ = Shapes.faceShapeOccludes(fa, fb);
                        line.append(occ ? '1' : '0');
                    }
                }
                w.write(line.toString());
                w.write('\n');
            }
        }
        System.out.println("Dumped " + states.size() + " occlusion representative states (" + (states.size() * states.size() * 6) + " pairs)");
    }

    static MiniWorld openAir() {
        MiniWorld world = new MiniWorld(0, 64, true);
        for (int cx = -1; cx <= 1; cx++) {
            for (int cz = -1; cz <= 1; cz++) {
                world.createChunk(cx, cz);
            }
        }
        world.fillRaw(-16, 0, -16, 31, 0, 31, Blocks.STONE.defaultBlockState());
        world.lightFixtures();
        return world;
    }

    static void runTorchOpen(Path out) throws IOException {
        MiniWorld world = openAir();
        try (BufferedWriter w = Files.newBufferedWriter(out)) {
            writeBox(w, world, "init", -8, 0, -8, 24, 16, 24);
            world.editBlock(8, 1, 8, Blocks.TORCH.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "place_torch", -8, 0, -8, 24, 16, 24);
            world.editBlock(8, 1, 8, Blocks.AIR.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "break_torch", -8, 0, -8, 24, 16, 24);
        }
    }

    static void runOpenAirSources(Path out) throws IOException {
        MiniWorld world = openAir();
        BlockState air = Blocks.AIR.defaultBlockState();
        BlockState lantern = Blocks.LANTERN.defaultBlockState();
        BlockState redstone = Blocks.REDSTONE_TORCH.defaultBlockState();
        record Source(String name, BlockState state) {}
        var sources = List.of(
            new Source("campfire", Blocks.CAMPFIRE.defaultBlockState().setValue(BlockStateProperties.LIT, true)),
            new Source("soul_campfire", Blocks.SOUL_CAMPFIRE.defaultBlockState().setValue(BlockStateProperties.LIT, true)),
            new Source("redstone_ore", Blocks.REDSTONE_ORE.defaultBlockState().setValue(BlockStateProperties.LIT, true)),
            new Source("deepslate_redstone_ore", Blocks.DEEPSLATE_REDSTONE_ORE.defaultBlockState().setValue(BlockStateProperties.LIT, true)),
            new Source("candle", Blocks.CANDLE.defaultBlockState().setValue(BlockStateProperties.LIT, true)),
            new Source("candle_cake", Blocks.CANDLE_CAKE.defaultBlockState().setValue(BlockStateProperties.LIT, true)),
            new Source("torch", Blocks.TORCH.defaultBlockState()),
            new Source("soul_torch", Blocks.SOUL_TORCH.defaultBlockState()),
            new Source("redstone_torch", redstone),
            new Source("lantern", lantern),
            new Source("glowstone", Blocks.GLOWSTONE.defaultBlockState()),
            new Source("hanging_lantern", lantern.setValue(BlockStateProperties.HANGING, true)),
            new Source("unlit_redstone_torch", redstone.setValue(BlockStateProperties.LIT, false))
        );
        try (BufferedWriter w = Files.newBufferedWriter(out)) {
            // Keep three layers of air above and below the source in each sample.
            writeBox(w, world, "init", 0, 5, 0, 16, 11, 16);
            for (Source source : sources) {
                world.editBlock(8, 8, 8, source.state());
                world.runUpdates();
                writeBox(w, world, "place_" + source.name(), 0, 5, 0, 16, 11, 16);

                world.editBlock(8, 8, 8, air);
                world.editBlock(16, 8, 8, source.state());
                world.runUpdates();
                writeBox(w, world, "move_" + source.name(), 8, 5, 0, 24, 11, 16);

                world.editBlock(16, 8, 8, air);
                world.runUpdates();
                writeBox(w, world, "remove_" + source.name(), 8, 5, 0, 24, 11, 16);
            }

            for (String wax : List.of("", "waxed_")) {
                for (String stage : List.of("", "exposed_", "weathered_", "oxidized_")) {
                    String name = wax + stage + "copper_bulb";
                    var bulb = BuiltInRegistries.BLOCK.getValue(Identifier.withDefaultNamespace(name));
                    for (boolean lit : new boolean[]{true, false}) {
                        world.editBlock(16, 8, 8, bulb.defaultBlockState().setValue(BlockStateProperties.LIT, lit));
                        world.runUpdates();
                        writeBox(w, world, name + "_" + lit, 8, 5, 0, 24, 11, 16);
                    }
                }
            }
            for (int charge : new int[]{0, 1, 2, 3, 4, 3, 2, 1, 0}) {
                var anchor = Blocks.RESPAWN_ANCHOR.defaultBlockState()
                    .setValue(BlockStateProperties.RESPAWN_ANCHOR_CHARGES, charge);
                world.editBlock(16, 8, 8, anchor);
                world.runUpdates();
                writeBox(w, world, "anchor_" + charge, 8, 5, 0, 24, 11, 16);
            }
            world.editBlock(16, 8, 8, air);
            // Direct chunk edits bypass the mushroom's survival check in daylight.
            world.editBlock(8, 8, 8, Blocks.BROWN_MUSHROOM.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "place_brown_mushroom", 0, 5, 0, 16, 11, 16);
            world.editBlock(8, 8, 8, air);
            world.runUpdates();
            writeBox(w, world, "remove_brown_mushroom", 0, 5, 0, 16, 11, 16);
        }
    }

    static void runTorchSealedBox(Path out) throws IOException {
        MiniWorld world = new MiniWorld(0, 64, true);
        world.createChunk(0, 0);
        // Sealed 7x7x7 stone box: x=4..10, y=1..7, z=4..10, hollow interior 5..9, 2..6, 5..9
        world.fillRaw(0, 0, 0, 15, 0, 15, Blocks.STONE.defaultBlockState());
        world.fillRaw(4, 1, 4, 10, 7, 10, Blocks.STONE.defaultBlockState());
        world.fillRaw(5, 2, 5, 9, 6, 9, Blocks.AIR.defaultBlockState());
        world.lightFixtures();

        try (BufferedWriter w = Files.newBufferedWriter(out)) {
            writeBox(w, world, "init", 3, 1, 3, 11, 8, 11);
            world.editBlock(7, 2, 7, Blocks.TORCH.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "torch_1", 3, 1, 3, 11, 8, 11);
            world.editBlock(9, 2, 7, Blocks.TORCH.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "torch_2", 3, 1, 3, 11, 8, 11);
            world.editBlock(7, 2, 7, Blocks.AIR.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "remove_1", 3, 1, 3, 11, 8, 11);
            world.editBlock(9, 2, 7, Blocks.AIR.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "remove_2", 3, 1, 3, 11, 8, 11);
        }
    }

    static void runGlowstoneUnderWater(Path out) throws IOException {
        MiniWorld world = new MiniWorld(0, 64, true);
        world.createChunk(0, 0);
        world.fillRaw(0, 0, 0, 15, 0, 15, Blocks.STONE.defaultBlockState());
        world.fillRaw(0, 1, 0, 15, 10, 15, Blocks.WATER.defaultBlockState());
        world.lightFixtures();

        try (BufferedWriter w = Files.newBufferedWriter(out)) {
            writeBox(w, world, "water_only", 0, 0, 0, 15, 13, 15);
            world.editBlock(8, 3, 8, Blocks.GLOWSTONE.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "glowstone", 0, 0, 0, 15, 13, 15);
            world.editBlock(8, 3, 8, Blocks.WATER.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "removed", 0, 0, 0, 15, 13, 15);
        }
    }

    static void runSlabsAndStairs(Path out) throws IOException {
        MiniWorld world = new MiniWorld(0, 64, true);
        world.createChunk(0, 0);
        world.fillRaw(0, 0, 0, 15, 0, 15, Blocks.STONE.defaultBlockState());

        BlockState bottomSlab = Blocks.OAK_SLAB.defaultBlockState().setValue(SlabBlock.TYPE, SlabType.BOTTOM);
        BlockState topSlab = Blocks.OAK_SLAB.defaultBlockState().setValue(SlabBlock.TYPE, SlabType.TOP);
        BlockState stairEastBottom = Blocks.OAK_STAIRS.defaultBlockState()
            .setValue(StairBlock.FACING, Direction.EAST)
            .setValue(StairBlock.HALF, Half.BOTTOM)
            .setValue(StairBlock.SHAPE, StairsShape.STRAIGHT);
        BlockState stairWestTop = Blocks.OAK_STAIRS.defaultBlockState()
            .setValue(StairBlock.FACING, Direction.WEST)
            .setValue(StairBlock.HALF, Half.TOP)
            .setValue(StairBlock.SHAPE, StairsShape.STRAIGHT);
        BlockState stairInner = Blocks.OAK_STAIRS.defaultBlockState()
            .setValue(StairBlock.FACING, Direction.NORTH)
            .setValue(StairBlock.HALF, Half.BOTTOM)
            .setValue(StairBlock.SHAPE, StairsShape.INNER_LEFT);
        BlockState stairOuter = Blocks.OAK_STAIRS.defaultBlockState()
            .setValue(StairBlock.FACING, Direction.SOUTH)
            .setValue(StairBlock.HALF, Half.TOP)
            .setValue(StairBlock.SHAPE, StairsShape.OUTER_RIGHT);
        BlockState pistonHead = Blocks.PISTON_HEAD.defaultBlockState()
            .setValue(PistonHeadBlock.FACING, Direction.NORTH);

        // Dark chamber at y=1..9, x=1..14, z=1..14 with stone shell so block light is isolated
        world.fillRaw(0, 1, 0, 15, 10, 15, Blocks.STONE.defaultBlockState());
        world.fillRaw(1, 2, 1, 14, 9, 14, Blocks.AIR.defaultBlockState());

        // Internal dividing walls using slabs and stairs:
        // 1. Horizontal slab wall at y=5, x=1..6, z=1..6: bottom slabs (blocks light going down, passes up)
        world.fillRaw(1, 5, 1, 6, 5, 6, bottomSlab);
        // 2. Horizontal slab wall at y=5, x=8..14, z=1..6: top slabs (blocks light going up, passes down)
        world.fillRaw(8, 5, 1, 14, 5, 6, topSlab);
        // 3. Two adjacent slabs meeting at a face: bottomSlab at (4,3,10) next to topSlab at (5,3,10)
        //    wrapped in a stone wall at x=4, z=8..13, y=2..8 so light only tests the slab-slab seam
        world.fillRaw(4, 2, 8, 4, 8, 13, Blocks.STONE.defaultBlockState());
        world.setBlockRaw(4, 3, 10, bottomSlab);
        world.setBlockRaw(5, 3, 10, topSlab);
        world.setBlockRaw(4, 5, 10, bottomSlab);
        world.setBlockRaw(5, 5, 10, bottomSlab);
        // 4. Stairs and piston head in the chamber
        world.setBlockRaw(10, 3, 10, stairEastBottom);
        world.setBlockRaw(11, 3, 10, stairWestTop);
        world.setBlockRaw(10, 4, 11, stairInner);
        world.setBlockRaw(11, 4, 11, stairOuter);
        world.setBlockRaw(12, 3, 10, pistonHead);

        // Open-sky slab/stair shelf on top of roof (y=14): tests sky light occlusion by face
        world.setBlockRaw(3, 14, 3, bottomSlab);
        world.setBlockRaw(6, 14, 3, topSlab);
        world.setBlockRaw(9, 14, 3, stairEastBottom);
        world.setBlockRaw(12, 14, 3, stairWestTop);
        // Double-face sky seal: bottomSlab at y=15 above topSlab at y=14 -> full seal?
        world.setBlockRaw(3, 15, 8, bottomSlab);
        world.setBlockRaw(3, 14, 8, topSlab);

        world.lightFixtures();
        try (BufferedWriter w = Files.newBufferedWriter(out)) {
            writeBox(w, world, "init", 0, 1, 0, 15, 16, 15);
            // Place torches in the chamber near the slabs and stairs
            world.editBlock(3, 6, 3, Blocks.TORCH.defaultBlockState());
            world.editBlock(11, 6, 3, Blocks.TORCH.defaultBlockState());
            world.editBlock(3, 3, 10, Blocks.TORCH.defaultBlockState());
            world.editBlock(3, 5, 10, Blocks.TORCH.defaultBlockState());
            world.editBlock(9, 3, 10, Blocks.TORCH.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "torches", 0, 1, 0, 15, 16, 15);
        }
    }

    static void runSkyOverhang(Path out) throws IOException {
        MiniWorld world = new MiniWorld(0, 64, true);
        world.createChunk(0, 0);
        world.createChunk(0, 1);
        world.fillRaw(0, 0, 0, 15, 0, 31, Blocks.STONE.defaultBlockState());
        // Overhang roof at y=10 covering z=0..15, open sky at z=16..31
        world.fillRaw(0, 10, 0, 15, 10, 15, Blocks.STONE.defaultBlockState());
        // Side walls at x=0 and x=15, back wall at z=0 so light only enters from z=16 side
        world.fillRaw(0, 1, 0, 0, 9, 15, Blocks.STONE.defaultBlockState());
        world.fillRaw(15, 1, 0, 15, 9, 15, Blocks.STONE.defaultBlockState());
        world.fillRaw(0, 1, 0, 15, 9, 0, Blocks.STONE.defaultBlockState());
        world.lightFixtures();

        try (BufferedWriter w = Files.newBufferedWriter(out)) {
            writeBox(w, world, "init", 0, 0, 0, 15, 12, 20);
            // Extend overhang by one row at z=16
            for (int x = 0; x < 16; x++) {
                world.editBlock(x, 10, 16, Blocks.STONE.defaultBlockState());
            }
            world.runUpdates();
            writeBox(w, world, "extended", 0, 0, 0, 15, 12, 20);
        }
    }

    static void runSavedBorderReference(Path out) throws IOException {
        MiniWorld world = new MiniWorld(0, 64, true);
        world.createChunk(0, 0);
        world.createChunk(0, 1);
        world.fillRaw(0, 0, 0, 15, 0, 31, Blocks.STONE.defaultBlockState());
        world.fillRaw(0, 10, 0, 15, 10, 15, Blocks.STONE.defaultBlockState());
        world.setBlockRaw(0, 5, 16, Blocks.GLOWSTONE.defaultBlockState());
        world.setBlockRaw(15, 5, 15, Blocks.TORCH.defaultBlockState());
        world.lightFixtures();
        try (BufferedWriter w = Files.newBufferedWriter(out)) {
            writeBox(w, world, "shared_face", 0, 0, 0, 15, 24, 31);
        }
    }

    static void runRoofHole(Path out) throws IOException {
        MiniWorld world = new MiniWorld(0, 64, true);
        for (int cx = -1; cx <= 1; cx++) {
            for (int cz = -1; cz <= 1; cz++) {
                world.createChunk(cx, cz);
            }
        }
        world.fillRaw(-16, 0, -16, 31, 0, 31, Blocks.STONE.defaultBlockState());
        world.fillRaw(-16, 12, -16, 31, 12, 31, Blocks.STONE.defaultBlockState());
        // Seal outer perimeter walls so the cavity is completely dark
        world.fillRaw(-16, 1, -16, -16, 11, 31, Blocks.STONE.defaultBlockState());
        world.fillRaw(31, 1, -16, 31, 11, 31, Blocks.STONE.defaultBlockState());
        world.fillRaw(-16, 1, -16, 31, 11, -16, Blocks.STONE.defaultBlockState());
        world.fillRaw(-16, 1, 31, 31, 11, 31, Blocks.STONE.defaultBlockState());
        world.lightFixtures();

        BlockState bottomSlab = Blocks.OAK_SLAB.defaultBlockState().setValue(SlabBlock.TYPE, SlabType.BOTTOM);
        try (BufferedWriter w = Files.newBufferedWriter(out)) {
            writeBox(w, world, "sealed", -2, 0, -2, 18, 14, 18);
            // Punch a 1x1 hole at (8, 12, 8)
            world.editBlock(8, 12, 8, Blocks.AIR.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "hole_open", -2, 0, -2, 18, 14, 18);
            // Put glass in the hole (should remain open to sky!)
            world.editBlock(8, 12, 8, Blocks.GLASS.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "hole_glass", -2, 0, -2, 18, 14, 18);
            // Put oak leaves in the hole (dampens by 1!)
            world.editBlock(8, 12, 8, Blocks.OAK_LEAVES.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "hole_leaves", -2, 0, -2, 18, 14, 18);
            // Put bottom slab in the hole (blocks sky below slab, 15 inside slab!)
            world.editBlock(8, 12, 8, bottomSlab);
            world.runUpdates();
            writeBox(w, world, "hole_slab", -2, 0, -2, 18, 14, 18);
            // Plug hole with stone again (back to dark!)
            world.editBlock(8, 12, 8, Blocks.STONE.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "plugged", -2, 0, -2, 18, 14, 18);
        }
    }

    static void runLeavesAndGlass(Path out) throws IOException {
        MiniWorld world = new MiniWorld(0, 64, true);
        world.createChunk(0, 0);
        world.fillRaw(0, 0, 0, 15, 0, 15, Blocks.STONE.defaultBlockState());

        // Three enclosed shafts open at top with different materials at y=6..9:
        // Shaft A (x=2..4, z=2..4, interior (3,*,3)): glass at y=6..9
        world.fillRaw(2, 1, 2, 4, 10, 4, Blocks.STONE.defaultBlockState());
        world.fillRaw(3, 1, 3, 3, 10, 3, Blocks.AIR.defaultBlockState());
        world.fillRaw(3, 6, 3, 3, 9, 3, Blocks.GLASS.defaultBlockState());

        // Shaft B (x=6..8, z=2..4, interior (7,*,3)): oak_leaves at y=6..9
        world.fillRaw(6, 1, 2, 8, 10, 4, Blocks.STONE.defaultBlockState());
        world.fillRaw(7, 1, 3, 7, 10, 3, Blocks.AIR.defaultBlockState());
        world.fillRaw(7, 6, 3, 7, 9, 3, Blocks.OAK_LEAVES.defaultBlockState());

        // Shaft C (x=10..12, z=2..4, interior (11,*,3)): tinted_glass at y=6
        world.fillRaw(10, 1, 2, 12, 10, 4, Blocks.STONE.defaultBlockState());
        world.fillRaw(11, 1, 3, 11, 10, 3, Blocks.AIR.defaultBlockState());
        world.setBlockRaw(11, 6, 3, Blocks.TINTED_GLASS.defaultBlockState());

        // Horizontal corridor at y=2, z=10, x=2..13, roofed at y=3, walled at z=9,11
        world.fillRaw(1, 1, 9, 14, 3, 11, Blocks.STONE.defaultBlockState());
        world.fillRaw(2, 2, 10, 13, 2, 10, Blocks.AIR.defaultBlockState());
        world.setBlockRaw(5, 2, 10, Blocks.GLASS.defaultBlockState());
        world.setBlockRaw(7, 2, 10, Blocks.OAK_LEAVES.defaultBlockState());
        world.setBlockRaw(9, 2, 10, Blocks.OAK_LEAVES.defaultBlockState());
        world.setBlockRaw(11, 2, 10, Blocks.TINTED_GLASS.defaultBlockState());

        world.lightFixtures();
        try (BufferedWriter w = Files.newBufferedWriter(out)) {
            writeBox(w, world, "init", 1, 0, 1, 14, 12, 12);
            // Put torches at bottom of shafts and start of corridor
            world.editBlock(3, 1, 3, Blocks.TORCH.defaultBlockState());
            world.editBlock(7, 1, 3, Blocks.TORCH.defaultBlockState());
            world.editBlock(11, 1, 3, Blocks.TORCH.defaultBlockState());
            world.editBlock(2, 2, 10, Blocks.TORCH.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "torches", 1, 0, 1, 14, 12, 12);
        }
    }

    static void runChunkAndSectionBorders(Path out) throws IOException {
        MiniWorld world = new MiniWorld(0, 96, true);
        for (int cx = -1; cx <= 1; cx++) {
            for (int cz = -1; cz <= 1; cz++) {
                world.createChunk(cx, cz);
            }
        }
        // Floor only in chunk (0,0) and (1,0) and (0,1) and (1,1) at y=0,
        // plus a high roof at y=64 in chunk (0,0) to create empty sections below y=64 in chunk (0,0)
        // adjacent to solid sections in chunk (1,0)! Exercises propagateFromEmptySections!
        world.fillRaw(0, 0, 0, 31, 0, 31, Blocks.STONE.defaultBlockState());
        world.fillRaw(0, 64, 0, 15, 64, 15, Blocks.STONE.defaultBlockState());
        // Vertical wall in chunk (1,0) at x=16 from y=1..63 so chunk (1,0) has stored sections while (0,0) sections 1,2 are empty!
        world.fillRaw(20, 1, 0, 20, 63, 15, Blocks.STONE.defaultBlockState());
        // Roof overhang crossing chunk border at x=15..16, y=16
        world.fillRaw(12, 16, 12, 19, 16, 19, Blocks.STONE.defaultBlockState());

        world.lightFixtures();
        try (BufferedWriter w = Files.newBufferedWriter(out)) {
            writeBox(w, world, "init_border", 10, 10, 10, 22, 22, 22);
            writeBox(w, world, "init_empty_sec", 13, 14, 4, 21, 66, 12);
            writeSectionSummary(w, world, 0, 0);
            writeSectionSummary(w, world, 1, 0);

            // Torch at exact chunk+section corner (15, 15, 15) and negative border (0, 16, 0)
            world.editBlock(15, 15, 15, Blocks.TORCH.defaultBlockState());
            world.editBlock(0, 16, 0, Blocks.TORCH.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "torches_pos", 10, 10, 10, 22, 22, 22);
            writeBox(w, world, "torches_neg", -5, 11, -5, 5, 21, 5);

            // Punch hole in high roof at (15, 64, 8) to exercise empty-section sky propagation!
            world.editBlock(15, 64, 8, Blocks.AIR.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "high_hole", 13, 14, 4, 21, 66, 12);

            // Break border torch and plug high hole
            world.editBlock(15, 15, 15, Blocks.AIR.defaultBlockState());
            world.editBlock(15, 64, 8, Blocks.STONE.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "cleanup_border", 10, 10, 10, 22, 22, 22);
            writeBox(w, world, "cleanup_high", 13, 14, 4, 21, 66, 12);
        }
    }

    static void runWorldTopAndBottom(Path out) throws IOException {
        // Real overworld height: minY = -64, height = 384 (maxY = 319, light sections -5..20)
        MiniWorld world = new MiniWorld(-64, 384, true);
        world.createChunk(0, 0);

        // Bedrock floor at y=-64 with a 1x1 hole at (8, -64, 8)
        world.fillRaw(0, -64, 0, 15, -64, 15, Blocks.BEDROCK.defaultBlockState());
        world.setBlockRaw(8, -64, 8, Blocks.AIR.defaultBlockState());
        // Build-limit roof at y=319 covering x=0..7, z=0..15
        world.fillRaw(0, 319, 0, 7, 319, 15, Blocks.STONE.defaultBlockState());

        world.lightFixtures();
        BlockState bottomSlab = Blocks.OAK_SLAB.defaultBlockState().setValue(SlabBlock.TYPE, SlabType.BOTTOM);
        try (BufferedWriter w = Files.newBufferedWriter(out)) {
            writeBox(w, world, "init_bottom", 4, -68, 4, 12, -60, 12);
            writeBox(w, world, "init_top", 4, 315, 4, 12, 323, 12);
            writeSectionSummary(w, world, 0, 0);

            // Place torch at bottom (y=-64 in the hole) and at top (y=319)
            world.editBlock(8, -64, 8, Blocks.TORCH.defaultBlockState());
            world.editBlock(10, 319, 8, Blocks.TORCH.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "torches_bottom", 4, -68, 4, 12, -60, 12);
            writeBox(w, world, "torches_top", 4, 315, 4, 12, 323, 12);

            // Replace bottom torch with a bottom slab at y=-64 (edge (-64, -65)!)
            world.editBlock(8, -64, 8, bottomSlab);
            world.runUpdates();
            writeBox(w, world, "slab_bottom", 4, -68, 4, 12, -60, 12);
        }
    }

    static void runFreshFlatChunk(Path out) throws IOException {
        // Real overworld height: minY = -64, height = 384, standard flat world:
        // y=-64 bedrock, y=-63..-62 dirt, y=-61 grass_block, rest air
        MiniWorld world = new MiniWorld(-64, 384, true);
        for (int cx = -1; cx <= 1; cx++) {
            for (int cz = -1; cz <= 1; cz++) {
                world.createChunk(cx, cz);
            }
        }
        world.fillRaw(-16, -64, -16, 31, -64, 31, Blocks.BEDROCK.defaultBlockState());
        world.fillRaw(-16, -63, -16, 31, -62, 31, Blocks.DIRT.defaultBlockState());
        world.fillRaw(-16, -61, -16, 31, -61, 31, Blocks.GRASS_BLOCK.defaultBlockState());
        world.lightFixtures();

        try (BufferedWriter w = Files.newBufferedWriter(out)) {
            writeBox(w, world, "flat_3x3", 0, -68, 0, 15, -45, 15);
            writeSectionSummary(w, world, 0, 0);
        }
    }

    static void runIncrementalOrder(Path out) throws IOException {
        MiniWorld world = new MiniWorld(0, 64, true);
        world.createChunk(0, 0);
        world.fillRaw(0, 0, 0, 15, 0, 15, Blocks.STONE.defaultBlockState());
        // Sealed roof at y=10
        world.fillRaw(0, 10, 0, 15, 10, 15, Blocks.STONE.defaultBlockState());
        world.fillRaw(0, 1, 0, 0, 9, 15, Blocks.STONE.defaultBlockState());
        world.fillRaw(15, 1, 0, 15, 9, 15, Blocks.STONE.defaultBlockState());
        world.fillRaw(0, 1, 0, 15, 9, 0, Blocks.STONE.defaultBlockState());
        world.fillRaw(0, 1, 15, 15, 9, 15, Blocks.STONE.defaultBlockState());
        world.lightFixtures();

        try (BufferedWriter w = Files.newBufferedWriter(out)) {
            // Multiple light sources of different levels (glowstone=15, torch=14, redstone_torch=7, soul_torch=10)
            // placed in one batch
            world.editBlock(4, 2, 8, Blocks.GLOWSTONE.defaultBlockState());
            world.editBlock(7, 2, 8, Blocks.TORCH.defaultBlockState());
            world.editBlock(10, 2, 8, Blocks.SOUL_TORCH.defaultBlockState());
            world.editBlock(12, 2, 8, Blocks.REDSTONE_TORCH.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "multi_place", 1, 1, 1, 14, 9, 14);

            // Simultaneous removal of glowstone + wall insertion + soul torch removal in one batch
            world.editBlock(4, 2, 8, Blocks.AIR.defaultBlockState());
            world.editBlock(8, 2, 8, Blocks.STONE.defaultBlockState());
            world.editBlock(10, 2, 8, Blocks.AIR.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "multi_edit", 1, 1, 1, 14, 9, 14);

            // Remove the stone wall so light pulls back in via PULL_LIGHT_IN_ENTRY
            world.editBlock(8, 2, 8, Blocks.AIR.defaultBlockState());
            world.runUpdates();
            writeBox(w, world, "pull_in", 1, 1, 1, 14, 9, 14);
        }
    }

    static void runSectionLifecycle(Path out) throws IOException {
        // Two chunks, a floor, then a lone block high in the sky that grows into a roof and goes away again.
        MiniWorld world = new MiniWorld(0, 128, true);
        world.createChunk(0, 0);
        world.createChunk(1, 0);
        world.fillRaw(0, 0, 0, 31, 0, 15, Blocks.STONE.defaultBlockState());
        world.lightFixtures();
        BlockState stone = Blocks.STONE.defaultBlockState();
        BlockState air = Blocks.AIR.defaultBlockState();
        try (BufferedWriter w = Files.newBufferedWriter(out)) {
            writeBox(w, world, "init", 0, 0, 8, 31, 127, 8);
            writeSectionSummary(w, world, 0, 0);
            writeSectionSummary(w, world, 1, 0);
            world.editBlock(8, 100, 8, stone);
            world.runUpdates();
            writeBox(w, world, "lone_block", 0, 0, 8, 31, 127, 8);
            writeSectionSummary(w, world, 0, 0);
            writeSectionSummary(w, world, 1, 0);
            for (int x = 0; x < 8; x++) {
                for (int z = 0; z < 16; z++) {
                    world.editBlock(x, 100, z, stone);
                }
            }
            world.runUpdates();
            writeBox(w, world, "half_roof", 0, 0, 8, 31, 127, 8);
            writeSectionSummary(w, world, 0, 0);
            writeSectionSummary(w, world, 1, 0);
            for (int x = 8; x < 16; x++) {
                for (int z = 0; z < 16; z++) {
                    world.editBlock(x, 100, z, stone);
                }
            }
            world.runUpdates();
            writeBox(w, world, "full_roof", 0, 0, 8, 31, 127, 8);
            writeSectionSummary(w, world, 0, 0);
            writeSectionSummary(w, world, 1, 0);
            for (int x = 0; x < 16; x++) {
                for (int z = 0; z < 16; z++) {
                    world.editBlock(x, 100, z, air);
                }
            }
            world.runUpdates();
            writeBox(w, world, "roof_gone", 0, 0, 8, 31, 127, 8);
            writeSectionSummary(w, world, 0, 0);
            writeSectionSummary(w, world, 1, 0);
        }
    }
}
