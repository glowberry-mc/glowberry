import java.nio.file.Path;
import java.util.Optional;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.DoorBlock;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.DoubleBlockHalf;
import net.minecraft.world.level.pathfinder.WalkNodeEvaluator;
import net.minecraft.world.level.storage.LevelStorageSource;

/** Asks vanilla to plan through fixed layouts above a disposable flat world. */
public final class PathProbe {
    private static final int Y = 80;

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("paths");
        var packs = ServerPacksSource.createPackRepository(storage);
        try (var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1)) {
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            run(server.overworld());
        }
        System.exit(0);
    }

    private static void run(ServerLevel level) {
        var pig = EntityTypes.PIG.create(level, EntitySpawnReason.COMMAND);
        var from = new BlockPos(2, Y, 8);
        var target = new BlockPos(11, Y, 8);
        for (int x = 0; x < 16; x++) {
            for (int z = 0; z < 16; z++) {
                put(level, x, Y - 1, z, Blocks.STONE.defaultBlockState());
            }
        }
        pig.setPos(2.5, Y, 8.5);
        pig.setOnGround(true);
        for (int z = 6; z <= 10; z++) {
            for (int dy = 0; dy < 2; dy++) {
                put(level, 7, Y + dy, z, Blocks.STONE.defaultBlockState());
            }
        }
        show("wall", pig, target, 1);
        var door = Blocks.OAK_DOOR.defaultBlockState();
        put(level, 7, Y, 8, door);
        put(level, 7, Y + 1, 8, door.setValue(DoorBlock.HALF, DoubleBlockHalf.UPPER));
        show("closed door", pig, target, 1);
        put(level, 7, Y, 8, door.setValue(DoorBlock.OPEN, true));
        put(level, 7, Y + 1, 8, door.setValue(DoorBlock.HALF, DoubleBlockHalf.UPPER).setValue(DoorBlock.OPEN, true));
        show("open door", pig, target, 0);

        var stone = Blocks.STONE.defaultBlockState();
        put(level, 4, Y, 8, stone);
        show("step", pig, new BlockPos(4, Y + 1, 8), 0);
        for (var block : new Block[] {
            Blocks.STONE, Blocks.WATER, Blocks.LAVA, Blocks.FIRE, Blocks.MAGMA_BLOCK,
            Blocks.CACTUS, Blocks.SWEET_BERRY_BUSH, Blocks.POWDER_SNOW, Blocks.WITHER_ROSE,
            Blocks.OAK_FENCE, Blocks.OAK_TRAPDOOR, Blocks.OAK_LEAVES, Blocks.HONEY_BLOCK,
            Blocks.OAK_SLAB, Blocks.RAIL, Blocks.SULFUR_SPIKE
        }) {
            put(level, 3, Y, 8, block.defaultBlockState());
            var pos = new BlockPos(3, Y, 8);
            print("type %s: %s, above %s, beside %s", block.builtInRegistryHolder().key().identifier(),
                WalkNodeEvaluator.getPathTypeStatic(pig, pos),
                WalkNodeEvaluator.getPathTypeStatic(pig, pos.above()),
                WalkNodeEvaluator.getPathTypeStatic(pig, from));
        }

        // Separate platforms with a straight edge and no way round it.
        for (int z = 0; z < 16; z++) {
            for (int x = 0; x < 16; x++) {
                for (int y = Y - 1; y <= Y + 1; y++) {
                    put(level, x, y, z, Blocks.AIR.defaultBlockState());
                }
                put(level, x, x <= 5 ? Y - 1 : Y - 4, z, stone);
            }
        }
        show("three block drop", pig, new BlockPos(8, Y - 3, 8), 0);
        for (int x = 6; x < 16; x++) {
            for (int z = 0; z < 16; z++) {
                put(level, x, Y - 4, z, Blocks.AIR.defaultBlockState());
                put(level, x, Y - 5, z, stone);
            }
        }
        show("four block drop", pig, new BlockPos(8, Y - 4, 8), 0);
    }

    private static void show(String name, net.minecraft.world.entity.Mob mob, BlockPos target, int reach) {
        var route = mob.getNavigation().createPath(target, reach);
        var nodes = new StringBuilder();
        for (int i = 0; route != null && i < route.getNodeCount(); i++) {
            var p = route.getNodePos(i);
            nodes.append(" ").append(p.getX()).append(",").append(p.getY()).append(",").append(p.getZ());
        }
        print("%s %s:%s", name, route != null && route.canReach(), nodes);
    }

    private static void put(ServerLevel level, int x, int y, int z, BlockState state) {
        var pos = new BlockPos(x, y, z);
        level.setBlock(pos, state, Block.UPDATE_KNOWN_SHAPE);
        level.getPathTypeCache().invalidate(pos);
    }

    private static void print(String format, Object... args) {
        System.out.printf("PATH " + format + "%n", args);
    }
}
