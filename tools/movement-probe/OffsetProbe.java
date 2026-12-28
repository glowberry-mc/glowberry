import java.io.PrintWriter;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.util.ProblemReporter;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.MoverType;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.phys.Vec3;
import net.minecraft.world.phys.shapes.CollisionContext;

/** Fixed sweeps across a selection of columns, including negative coordinates. */
final class OffsetProbe {
    private static void put(ServerLevel world, BlockPos pos, BlockState state) {
        world.setBlock(pos, state, Block.UPDATE_KNOWN_SHAPE);
        world.getPathTypeCache().invalidate(pos);
    }

    static void record(ServerLevel world, ServerPlayer player, PrintWriter out) {
        for (var block : BuiltInRegistries.BLOCK) {
            if (block.getStateDefinition().getPossibleStates().stream().anyMatch(s ->
                s.hasOffsetFunction() && !s.getCollisionShape(world, BlockPos.ZERO).isEmpty())) {
                out.println("offset " + BuiltInRegistries.BLOCK.getKey(block));
            }
        }
        var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
        var item = new ItemEntity(world, 0, 100, 0, new ItemStack(Items.STONE));
        for (var pos : new BlockPos[]{new BlockPos(0, 100, 0), new BlockPos(7, 100, 9),
                 new BlockPos(-8, 100, 3), new BlockPos(15, 100, -2), new BlockPos(-1, 100, -1)}) {
            int x = pos.getX(), z = pos.getZ();
            for (var block : new Block[]{Blocks.BAMBOO, Blocks.BAMBOO_SAPLING,
                    Blocks.POINTED_DRIPSTONE, Blocks.ICICLE, Blocks.SULFUR_SPIKE}) {
                var state = block.defaultBlockState();
                put(world, pos, state);
                var shape = state.getCollisionShape(world, pos);
                var name = BuiltInRegistries.BLOCK.getKey(block);
                out.printf("block %s %d %d%n", name, x, z);
                for (var box : shape.toAabbs()) {
                    out.printf("box %s %s %s %s %s %s%n", box.minX, box.minY, box.minZ, box.maxX, box.maxY, box.maxZ);
                }
                for (var body : new Entity[]{player, pig, item}) {
                    for (var start : new Vec3[]{new Vec3(-1, 0, .5), new Vec3(.5, 0, -1),
                            new Vec3(.5, 2, .5), new Vec3(.25, 2, .25), new Vec3(.75, 2, .75)}) {
                        var by = start.y > 0 ? new Vec3(0, -2, 0) : start.x < 0 ? new Vec3(2, 0, 0) : new Vec3(0, 0, 2);
                        body.setPos(start.add(x, 100, z));
                        body.setOnGround(false);
                        body.move(MoverType.SELF, by);
                        var end = body.position().subtract(x, 100, z);
                        out.printf("move %s %s %s %s %s %s %s %s %s%n", (double)body.getBbWidth(), (double)body.getBbHeight(),
                            start.x, start.y, start.z, end.x, end.y, end.z, body.onGround());
                    }
                }
                for (double u : new double[]{.25, .375, .5, .625, .75}) {
                    player.setPos(x + u - .3, 100, z + .5);
                    boolean clear = world.isUnobstructed(state, pos,CollisionContext.empty());
                    player.setPos(x + 5, 100, z + 5);
                    var arrow = EntityTypes.ARROW.create(world, EntitySpawnReason.COMMAND);
                    arrow.setPos(x + u, 100.3, z + .5);
                    arrow.setDeltaMovement(0, .01, 0);
                    arrow.tick();
                    var saved = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                    arrow.saveWithoutId(saved);
                    out.printf("point %s %s %s%n", u, clear, saved.buildResult().getBoolean("inGround").orElse(false));
                    arrow.discard();
                }
                // A single lane forces the route over or through the test cell.
                for (int dx = -2; dx <= 2; dx++)
                    put(world, pos.offset(dx, -1, 0), Blocks.STONE.defaultBlockState());
                pig.setPos(x - 1.5, 100, z + .5);
                pig.setOnGround(true);
                var path = pig.getNavigation().createPath(pos.offset(2, 0, 0), 0);
                out.print("path " + (path != null && path.canReach()));
                for (int i = 0; path != null && i < path.getNodeCount(); i++) {
                    var step = path.getNodePos(i).subtract(pos);
                    out.printf(" %d,%d,%d", step.getX(), step.getY(), step.getZ());
                }
                out.println();
                for (int dx = -2; dx <= 2; dx++)
                    put(world, pos.offset(dx, -1, 0), Blocks.AIR.defaultBlockState());
                put(world, pos, Blocks.AIR.defaultBlockState());
            }
        }
    }

    static void support(ServerLevel world, PrintWriter out) {
        var air = Blocks.AIR.defaultBlockState();
        var tip = Blocks.POINTED_DRIPSTONE.defaultBlockState().setValue(
            net.minecraft.world.level.block.PointedDripstoneBlock.TIP_DIRECTION, net.minecraft.core.Direction.DOWN);
        for (var pos : new BlockPos[]{new BlockPos(0, 100, 0), new BlockPos(7, 100, 9),
                new BlockPos(-8, 100, 3), new BlockPos(15, 100, -2)}) {
            int x = pos.getX(), z = pos.getZ();
            for (var block : new Block[]{Blocks.BAMBOO, Blocks.POINTED_DRIPSTONE, Blocks.SULFUR_SPIKE, Blocks.DANDELION}) {
                var state = block.defaultBlockState();
                put(world, pos, state);
                double top = 100 + state.getShape(world, pos).bounds().maxY;
                out.printf("seat %d %d %s %s", x, z, BuiltInRegistries.BLOCK.getKey(block), top);
                for (double u : new double[]{-.25, .5, 1, 1.25}) {
                    var seat = EntityTypes.CUSHION.create(world, EntitySpawnReason.COMMAND);
                    seat.setPos(x + u, top, z + .5);
                    for (int i = 0; i < 105 && !seat.isRemoved(); i++) seat.tick();
                    out.print(" " + !seat.isRemoved());
                    seat.discard();
                }
                out.println();
            }
            put(world, pos, Blocks.BAMBOO.defaultBlockState());
            for (double u : new double[]{-.25, 1.25}) {
                var boat = EntityTypes.OAK_BOAT.create(world, EntitySpawnReason.COMMAND);
                boat.setPos(x + u, 101, z + .5);
                boat.setDeltaMovement(0, 0, .1);
                boat.tick();
                out.printf("boat %d %d %s %s%n", x, z, u, boat.getDeltaMovement().z);
                boat.discard();
            }
            put(world, pos.below(2), Blocks.CAMPFIRE.defaultBlockState());
            boolean smoke = net.minecraft.world.level.block.CampfireBlock.isSmokeyPos(world, pos.above());
            var pot = pos.below(2);
            put(world, pot, Blocks.CAULDRON.defaultBlockState());
            put(world, pos.above(2), tip);
            put(world, pos.above(3), Blocks.DRIPSTONE_BLOCK.defaultBlockState());
            put(world, pos.above(4), Blocks.WATER.defaultBlockState());
            world.getBlockState(pot).tick(world, pot, world.getRandom());
            out.printf("bamboo %d %d smoke %s drip %s%n", x, z, smoke, world.getBlockState(pot).is(Blocks.WATER_CAULDRON));
            for (int i = -2; i <= 4; i++) put(world, pos.above(i), air);
        }
    }
}
