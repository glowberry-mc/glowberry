import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.Locale;
import java.util.Optional;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.ai.attributes.Attributes;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.util.ProblemReporter;
import net.minecraft.world.entity.item.FallingBlockEntity;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.entity.animal.pig.Pig;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.PointedDripstoneBlock;
import net.minecraft.world.level.block.LeavesBlock;
import net.minecraft.world.level.block.ScaffoldingBlock;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.phys.AABB;

/** Steps vanilla over fixed layouts and records observable states and entities. */
public final class GravityProbe {
    static final int FLOOR = 80;

    public static void main(String[] args) {
        try {
            run(Path.of(args[0]));
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static void run(Path output) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("gravity");
        var packs = ServerPacksSource.createPackRepository(storage);
        var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
        var initialise = GameTestServer.class.getDeclaredMethod("initServer");
        initialise.setAccessible(true);
        initialise.invoke(server);
        var world = server.overworld();
        world.getGameRules().set(GameRules.RANDOM_TICK_SPEED, 0, server);
        world.setChunkForced(0, 0, true);
        world.getChunk(0, 0);
        var runTasks = GameTestServer.class.getDeclaredMethod("waitUntilNextTick");
        runTasks.setAccessible(true);
        var clock = net.minecraft.server.MinecraftServer.class.getDeclaredField("tickCount");
        clock.setAccessible(true);
        var poll = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        long deadline = System.nanoTime() + 90_000_000_000L;
        while (!world.areEntitiesActuallyLoadedAndTicking(new ChunkPos(0, 0))) {
            runTasks.invoke(server);
            clock.setInt(server, clock.getInt(server) + 1);
            for (int task = 0; task < 256 && (boolean) poll.invoke(server); task++) {}
            for (int task = 0; task < 64 && world.getChunkSource().pollTask(); task++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Forced chunk did not become ready");
        }
        try (var trace = new PrintWriter(output.toFile())) {
            for (var block : BuiltInRegistries.BLOCK) {
                for (Class<?> type = block.getClass(); type != null; type = type.getSuperclass()) {
                    if (type.getSimpleName().equals("FallingBlock") || type.getSimpleName().equals("DragonEggBlock")) {
                        trace.println("family " + BuiltInRegistries.BLOCK.getKey(block));
                        break;
                    }
                }
            }
            gravity(world, trace, "column", 2, 2);
            gravity(world, trace, "torch", 6, 2);
            gravity(world, trace, "water", 10, 2);
            gravity(world, trace, "concrete", 2, 6);
            gravity(world, trace, "anvil", 6, 6);
            gravity(world, trace, "dripstone", 10, 6);
            gravity(world, trace, "scaffolding", 2, 10);
            gravity(world, trace, "slab", 6, 10);
            gravity(world, trace, "suspicious", 10, 10);
            gravity(world, trace, "dragon_egg", 13, 2);
            ice(world, trace);
            world.getGameRules().set(GameRules.RANDOM_TICK_SPEED, 96, server);
            leaves(world, trace);
        }
        server.close();
    }

    static void ice(ServerLevel world, PrintWriter trace) {
        var pos = new BlockPos(13, FLOOR + 8, 10);
        var down = net.minecraft.core.Direction.DOWN;
        var icicle = Blocks.ICICLE.defaultBlockState().setValue(PointedDripstoneBlock.TIP_DIRECTION, down);
        world.setBlockAndUpdate(pos.above(), Blocks.STONE.defaultBlockState());
        world.setBlockAndUpdate(pos, icicle);
        world.setBlockAndUpdate(pos.below(), icicle);
        world.setBlockAndUpdate(pos.above(), Blocks.AIR.defaultBlockState());
        var area = new AABB(pos.below(5)).expandTowards(0, 7, 0);
        for (int tick = 0; tick <= 3; tick++) {
            if (tick > 0) world.tick(() -> true);
            trace.printf("icicle %d %s %s falls=%d%n", tick, world.getBlockState(pos),
                world.getBlockState(pos.below()), world.getEntitiesOfClass(FallingBlockEntity.class, area).size());
        }
        var crystal = Blocks.ICE_CRYSTAL.defaultBlockState()
            .setValue(net.minecraft.world.level.block.state.properties.BlockStateProperties.WATERLOGGED, true);
        var support = pos.east(1);
        world.setBlockAndUpdate(support, Blocks.STONE.defaultBlockState());
        world.setBlockAndUpdate(support.above(), crystal);
        world.setBlockAndUpdate(support, Blocks.AIR.defaultBlockState());
        trace.printf("ice_crystal support %s%n", world.getBlockState(support.above()));

        var warm = pos.south(2);
        world.setBlockAndUpdate(warm.above(), Blocks.STONE.defaultBlockState());
        world.setBlockAndUpdate(warm, icicle);
        world.setBlockAndUpdate(warm.below(), icicle);
        world.setBlockAndUpdate(warm.below(3), Blocks.MAGMA_BLOCK.defaultBlockState());
        world.getBlockState(warm).randomTick(world, warm, world.getRandom());
        world.getBlockState(warm.below()).randomTick(world, warm.below(), world.getRandom());
        trace.printf("icicle magma %s %s%n", world.getBlockState(warm), world.getBlockState(warm.below()));

        var brittle = pos.north(2);
        world.setBlockAndUpdate(brittle, Blocks.BRITTLE_ICE.defaultBlockState());
        for (var type : java.util.List.of(EntityTypes.STRAY, EntityTypes.FROSTBITE, EntityTypes.PIG)) {
            var mob = type.create(world, EntitySpawnReason.COMMAND);
            var state = world.getBlockState(brittle);
            state.getBlock().stepOn(world, brittle, state, mob);
            trace.printf("brittle %s %s%n", type, world.getBlockState(brittle));
        }
    }

    static void gravity(ServerLevel world, PrintWriter trace, String name, int x, int z) throws Exception {
        var floor = new BlockPos(x, FLOOR, z);
        var source = floor.above(8);
        var bounds = new AABB(floor.getX(), FLOOR - 1, floor.getZ(), floor.getX() + 1, FLOOR + 12, floor.getZ() + 1);
        world.setBlockAndUpdate(floor, Blocks.STONE.defaultBlockState());
        Pig pig = null;
        switch (name) {
            case "column" -> {
                world.setBlockAndUpdate(source.below(), Blocks.STONE.defaultBlockState());
                world.setBlockAndUpdate(source, Blocks.SAND.defaultBlockState());
                world.setBlockAndUpdate(source.above(), Blocks.SAND.defaultBlockState());
                world.tick(() -> true);
                world.tick(() -> true);
                world.setBlockAndUpdate(source.below(), Blocks.AIR.defaultBlockState());
            }
            case "torch" -> world.setBlockAndUpdate(floor.above(), Blocks.TORCH.defaultBlockState());
            case "slab" -> world.setBlockAndUpdate(floor.above(), Blocks.STONE_SLAB.defaultBlockState());
            case "water", "concrete" -> {
                for (var rim : new BlockPos[] {floor.north(), floor.south(), floor.east(), floor.west()}) {
                    for (int dy = 1; dy <= 3; dy++) world.setBlockAndUpdate(rim.above(dy), Blocks.STONE.defaultBlockState());
                }
                for (int dy = 1; dy <= 3; dy++) world.setBlockAndUpdate(floor.above(dy), Blocks.WATER.defaultBlockState());
            }
            case "anvil", "dripstone" -> {
                pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
                pig.setNoAi(true);
                pig.getAttribute(Attributes.MAX_HEALTH).setBaseValue(50);
                pig.setHealth(50);
                pig.setPos(x + 0.5, FLOOR + 1, z + 0.5);
                world.addFreshEntity(pig);
            }
        }
        switch (name) {
            case "column" -> {}
            case "suspicious" -> world.getServer().getCommands().performPrefixedCommand(
                world.getServer().createCommandSourceStack().withSuppressedOutput(),
                "setblock " + x + " " + source.getY() + " " + z +
                " suspicious_sand{LootTable:'minecraft:archaeology/ocean_ruin_warm',LootTableSeed:42L}");
            case "dragon_egg" -> world.setBlockAndUpdate(source, Blocks.DRAGON_EGG.defaultBlockState());
            case "anvil" -> world.setBlockAndUpdate(source, Blocks.ANVIL.defaultBlockState());
            case "dripstone" -> {
                world.setBlockAndUpdate(source.above(), Blocks.STONE.defaultBlockState());
                world.setBlockAndUpdate(source, Blocks.POINTED_DRIPSTONE.defaultBlockState()
                    .setValue(PointedDripstoneBlock.TIP_DIRECTION, net.minecraft.core.Direction.DOWN));
                world.setBlockAndUpdate(source.above(), Blocks.AIR.defaultBlockState());
            }
            case "concrete" -> world.setBlockAndUpdate(source, net.minecraft.commands.arguments.blocks.BlockStateParser.parseForBlock(BuiltInRegistries.BLOCK, "minecraft:white_concrete_powder", false).blockState());
            case "scaffolding" -> world.setBlockAndUpdate(source, Blocks.SCAFFOLDING.defaultBlockState()
                .setValue(ScaffoldingBlock.DISTANCE, 7));
            default -> world.setBlockAndUpdate(source, Blocks.SAND.defaultBlockState());
        }
        for (int tick = 0; tick <= 35; tick++) {
            if (tick != 0) {
                var before = world.getEntitiesOfClass(FallingBlockEntity.class, bounds);
                var counts = new java.util.IdentityHashMap<FallingBlockEntity, Integer>();
                before.forEach(entity -> counts.put(entity, entity.tickCount));
                world.tick(() -> true);
                for (var entity : world.getEntitiesOfClass(FallingBlockEntity.class, bounds)) {
                    if (entity.tickCount == counts.getOrDefault(entity, 0)) world.tickNonPassenger(entity);
                }
            }
            trace.printf("%s %d", name, tick);
            for (int y = FLOOR + 1; y <= FLOOR + 9; y++) {
                var state = world.getBlockState(new BlockPos(x, y, z));
                if (!state.isAir()) trace.printf(" %d=%d", y - FLOOR, Block.getId(state));
            }
            var falls = world.getEntitiesOfClass(FallingBlockEntity.class, bounds);
            falls.sort(java.util.Comparator.comparingDouble(FallingBlockEntity::getY));
            for (var entity : falls) {
                trace.printf(Locale.ROOT, " fall=%d,%.8f", Block.getId(entity.getBlockState()), entity.getY() - FLOOR);
                if (tick == 4 && (name.equals("anvil") || name.equals("dripstone") || name.equals("suspicious"))) {
                    var nbt = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                    entity.save(nbt);
                    System.out.println(name + " " + nbt.buildResult());
                }
            }
            for (var item : world.getEntitiesOfClass(ItemEntity.class, bounds.inflate(2))) {
                trace.printf(" drop=%s", BuiltInRegistries.ITEM.getKey(item.getItem().getItem()).getPath());
            }
            if (pig != null) trace.printf(Locale.ROOT, " health=%.1f", pig.getHealth());
            trace.println();
        }
        if (pig != null) pig.discard();
        // A drop can drift into the next plot, and would count there.
        world.getEntitiesOfClass(ItemEntity.class, bounds.inflate(8)).forEach(ItemEntity::discard);
    }

    static void leaves(ServerLevel world, PrintWriter trace) {
        var log = new BlockPos(4, 96, 13);
        var leaf = Blocks.OAK_LEAVES.defaultBlockState();
        for (int trial = 0; trial < 32; trial++) {
            world.setBlockAndUpdate(log, Blocks.OAK_LOG.defaultBlockState());
            for (int i = 6; i >= 1; i--) {
                world.setBlockAndUpdate(log.east(i), leaf.setValue(LeavesBlock.DISTANCE, i)
                    .setValue(LeavesBlock.PERSISTENT, i == 6));
            }
            world.setBlockAndUpdate(log, Blocks.AIR.defaultBlockState());
            var prev = "";
            for (int tick = 0; tick <= 320; tick++) {
                if (tick != 0) world.tick(() -> true);
                var row = new StringBuilder();
                for (int i = 1; i <= 6; i++) {
                    var state = world.getBlockState(log.east(i));
                    row.append(state.isAir() ? "." : state.getValue(LeavesBlock.DISTANCE));
                }
                if (!row.toString().equals(prev)) {
                    trace.printf("leaves %d %d %s%n", trial, tick, row);
                    prev = row.toString();
                }
            }
        }
    }
}
