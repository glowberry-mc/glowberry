import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.Map;
import java.util.Optional;
import java.util.TreeMap;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.commands.arguments.blocks.BlockStateParser;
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
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.context.UseOnContext;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.BlockHitResult;
import net.minecraft.world.phys.Vec3;

/** Sample independent clicks, landings and individual random ticks on a reset plot. */
public final class FarmProbe {
    static final BlockPos P = new BlockPos(8, 80, 8);
    static final int N = 8192;
    static final InteractionHand HAND = InteractionHand.MAIN_HAND;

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
        var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("farm");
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
        long deadline = System.nanoTime() + 60_000_000_000L;
        while (!world.getChunkSource().isPositionTicking(0)) {
            runTasks.invoke(server);
            for (int task = 0; task < 64 && world.getChunkSource().pollTask(); task++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Forced chunk did not become ready");
        }
        for (int ticks = 0; ticks < 40 && !world.areEntitiesActuallyLoadedAndTicking(new ChunkPos(0, 0)); ticks++) {
            runTasks.invoke(server);
            world.tick(() -> true);
        }
        try (var trace = new PrintWriter(output.toFile())) {
            world.getRandom().setSeed(43);
            var player = new ServerPlayer(server, world, new GameProfile(new UUID(0, 43), "Farmer"),
                ClientInformation.createDefault());
            player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND),
                player, CommonListenerCookie.createInitial(player.getGameProfile(), false)) {
                @Override public void send(net.minecraft.network.protocol.Packet<?> packet) {}
            };
            player.setGameMode(GameType.SURVIVAL);
            player.setPos(6.5, 80, 8.5);
            soil(world, trace, player);
            compost(world, trace, player);
            crops(world, trace);
            lift(world, trace, player);
        }
        server.close();
    }

    static BlockState state(String text) throws Exception {
        return BlockStateParser.parseForBlock(BuiltInRegistries.BLOCK, text, false).blockState();
    }

    static void reset(ServerLevel world, BlockPos pos, BlockState state) {
        world.setBlock(pos, state, Block.UPDATE_KNOWN_SHAPE);
    }

    static BlockHitResult hit(BlockPos pos) {
        return new BlockHitResult(Vec3.atCenterOf(pos), Direction.UP, pos, false);
    }

    static void soil(ServerLevel world, PrintWriter out, ServerPlayer player) throws Exception {
        var wet = state("farmland[moisture=7]");
        for (String top : new String[]{"air", "wheat", "torchflower", "oak_fence_gate", "stone"}) {
            reset(world, P.above(), Blocks.AIR.defaultBlockState());
            reset(world, P, wet);
            world.setBlockAndUpdate(P.above(), state(top));
            out.printf("dry %d %d", Block.getId(state(top)), Block.getId(world.getBlockState(P)));
            world.tick(() -> true);
            for (int i = 0; i <= 8; i++) {
                if (i != 0) world.getBlockState(P).randomTick(world, P, world.getRandom());
                out.print(" " + Block.getId(world.getBlockState(P)));
            }
            out.println();
        }
        reset(world, P.above(), Blocks.AIR.defaultBlockState());
        for (int[] d : new int[][]{{4,0,4}, {-4,1,-4}, {5,0,0}, {0,-1,1}, {1,2,0}}) {
            for (String water : new String[]{"water", "water[level=5]", "oak_slab[waterlogged=true]"}) {
                var at = P.offset(d[0], d[1], d[2]);
                reset(world, at, state(water));
                reset(world, P, Blocks.FARMLAND.defaultBlockState());
                world.getBlockState(P).randomTick(world, P, world.getRandom());
                out.printf("water %d %d %d %d %d%n", d[0], d[1], d[2], Block.getId(state(water)),
                    Block.getId(world.getBlockState(P)));
                reset(world, at, Blocks.AIR.defaultBlockState());
            }
        }
        var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
        var chicken = EntityTypes.CHICKEN.create(world, EntitySpawnReason.COMMAND);
        var item = new ItemEntity(world, 8.5, 81, 8.5, new ItemStack(Items.WHEAT));
        for (var entity : java.util.List.of(player, pig, chicken, item)) {
            for (boolean grief : new boolean[]{true, false}) {
                world.getGameRules().set(GameRules.MOB_GRIEFING, grief, world.getServer());
                for (double distance : new double[]{0.5, 1.0, 1.5}) {
                    int changed = 0;
                    for (int i = 0; i < N; i++) {
                        reset(world, P, wet);
                        wet.getBlock().fallOn(world, wet, P, entity, distance);
                        if (world.getBlockState(P).is(Blocks.DIRT)) changed++;
                    }
                    out.printf(java.util.Locale.ROOT, "fall %s %b %.1f %d %d%n", BuiltInRegistries.ENTITY_TYPE.getKey(entity.getType()),
                        grief, distance, N, changed);
                }
            }
        }
    }

    static void lift(ServerLevel world, PrintWriter out, ServerPlayer player) throws Exception {
        world.getGameRules().set(GameRules.MOB_GRIEFING, true, world.getServer());
        var wet = state("farmland[moisture=7]");
        reset(world, P, wet);
        reset(world, P.above(), Blocks.AIR.defaultBlockState());
        reset(world, P.above(2), Blocks.AIR.defaultBlockState());
        var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
        pig.setPos(8.5, 80.9375, 8.5);
        if (!world.addFreshEntity(pig)) throw new IllegalStateException("Could not add pig");
        double before = pig.getY();
        player.setPos(8.1, before, 8.5);
        world.addNewPlayer(player);
        wet.getBlock().fallOn(world, wet, P, pig, 1.5);
        out.printf("lift %s %s %s %d%n", before, pig.getY(), player.getY(), Block.getId(world.getBlockState(P)));
    }

    static void compost(ServerLevel world, PrintWriter out, ServerPlayer player) throws Exception {
        for (var item : java.util.List.of(Items.WHEAT_SEEDS, Items.CACTUS, Items.WHEAT, Items.BREAD,
                Items.CAKE, Items.STONE)) {
            for (int level : new int[]{0, 3, 7}) {
                var bin = state("composter[level=" + level + "]");
                int changed = 0, used = 0;
                for (int i = 0; i < N; i++) {
                    reset(world, P, bin);
                    var stack = new ItemStack(item);
                    player.setItemInHand(HAND, stack);
                    bin.useItemOn(stack, world, player, HAND, hit(P));
                    if (world.getBlockState(P) != bin) changed++;
                    if (player.getItemInHand(HAND).isEmpty()) used++;
                }
                out.printf("fill %s %d %d %d %d%n", BuiltInRegistries.ITEM.getKey(item), level, N, used, changed);
            }
        }
        reset(world, P, state("composter[level=6]"));
        var cake = new ItemStack(Items.CAKE);
        player.setItemInHand(HAND, cake);
        world.getBlockState(P).useItemOn(cake, world, player, HAND, hit(P));
        out.print("ready");
        for (int i = 0; i <= 21; i++) {
            if (i != 0) world.tick(() -> true);
            out.print(" " + Block.getId(world.getBlockState(P)));
        }
        player.setItemInHand(HAND, ItemStack.EMPTY);
        world.getBlockState(P).useWithoutItem(world, player, hit(P));
        int count = world.getEntitiesOfClass(ItemEntity.class, new AABB(P).inflate(2)).stream()
            .map(ItemEntity::getItem).filter(stack -> stack.is(Items.BONE_MEAL)).mapToInt(ItemStack::getCount).sum();
        out.printf(" %d %d%n", Block.getId(world.getBlockState(P)), count);
    }

    static void loot(ServerLevel world, PrintWriter out, BlockState plant) {
        var drops = new TreeMap<String, Integer>();
        var harvest = new TreeMap<String, Integer>();
        for (int i = 0; i < N; i++) {
            harvest.clear();
            for (var stack : Block.getDrops(plant, world, P, null, null, ItemStack.EMPTY)) {
                harvest.merge(BuiltInRegistries.ITEM.getKey(stack.getItem()).toString(), stack.getCount(), Integer::sum);
            }
            harvest.forEach((item, count) -> drops.merge(item + "," + count, 1, Integer::sum));
        }
        out.printf("loot %d %d", Block.getId(plant), N);
        drops.forEach((key, count) -> out.print(" " + key + "=" + count));
        out.println();
    }

    static void settleLight(ServerLevel world, int expected) throws InterruptedException {
        for (int i = 0; i < 100; i++) {
            world.tick(() -> true);
            world.getChunkSource().getLightEngine().tryScheduleUpdate();
            for (int task = 0; task < 64 && world.getChunkSource().pollTask(); task++) {}
            Thread.sleep(5);
            if (world.getMaxLocalRawBrightness(P, 0) == expected) return;
        }
        throw new IllegalStateException("Expected light " + expected + " at " + P
            + ", got " + world.getMaxLocalRawBrightness(P, 0));
    }

    static void crops(ServerLevel world, PrintWriter out) throws Exception {
        var air = Blocks.AIR.defaultBlockState();
        // The composter shaded the plot. Wait for the light worker before sampling.
        reset(world, P, air);
        reset(world, P.above(), air);
        settleLight(world, 15);
        for (String crop : new String[]{"wheat", "carrots", "potatoes", "beetroots", "torchflower_crop", "pitcher_crop"}) {
            int last = switch (crop) {
                case "beetroots" -> 3;
                case "torchflower_crop" -> 1;
                case "pitcher_crop" -> 4;
                default -> 7;
            };
            for (int age = 0; age <= last; age++) {
                var plant = state(crop + "[age=" + age + "]");
                var top = crop.equals("pitcher_crop") && age >= 3 ? state(crop + "[half=upper,age=" + age + "]") : air;
                plot(world, out, plant, top, 7, "field", false);
                if (!top.isAir()) plot(world, out, plant, top, 7, "field", true);
                if (crop.equals("pitcher_crop") && age <= 2) {
                    plot(world, out, plant, Blocks.GLASS.defaultBlockState(), 7, "field", false);
                }
                loot(world, out, plant);
                if (!top.isAir()) loot(world, out, top);
            }
        }
        plot(world, out, state("torchflower"), air, 7, "field", false);
        loot(world, out, state("torchflower"));
        for (String layout : new String[]{"single", "soil_pair", "field", "row", "corner", "diagonal", "mixed"}) {
            for (int moisture : new int[]{0, 1, 7}) {
                plot(world, out, state("wheat"), air, moisture, layout, false);
            }
        }
        // An enclosed room with a light block two positions east of the plant.
        for (var at : BlockPos.betweenClosed(P.offset(-3,-2,-3), P.offset(3,2,3))) {
            int dx = at.getX() - P.getX(), dy = at.getY() - P.getY(), dz = at.getZ() - P.getZ();
            boolean wall = Math.abs(dx) == 3 || Math.abs(dy) == 2 || Math.abs(dz) == 3;
            world.setBlockAndUpdate(at, wall ? Blocks.STONE.defaultBlockState() : air);
        }
        for (int light : new int[]{7, 8, 9}) {
            world.setBlockAndUpdate(P.east(2), state("light[level=" + (light + 2) + "]"));
            settleLight(world, light);
            plot(world, out, state("wheat"), air, 7, "room", false);
            plot(world, out, state("pitcher_crop"), air, 7, "room", false);
        }
    }

    static void plot(ServerLevel world, PrintWriter out, BlockState plant, BlockState top,
                     int moisture, String layout, boolean upper) throws Exception {
        var soil = state("farmland[moisture=" + moisture + "]");
        for (int dx = -1; dx <= 1; dx++) {
            for (int dz = -1; dz <= 1; dz++) {
                var cell = P.offset(dx, 0, dz);
                boolean tilled = switch (layout) {
                    case "single" -> cell.equals(P);
                    case "soil_pair" -> cell.equals(P) || (dx == 1 && dz == 1);
                    default -> true;
                };
                reset(world, cell.below(), tilled ? soil : Blocks.DIRT.defaultBlockState());
                boolean adjacent = switch (layout) {
                    case "row" -> dz == 0;
                    case "corner" -> dz == 0 || dx == 0;
                    case "diagonal", "mixed" -> dz == 1 && dx == 1;
                    default -> false;
                };
                reset(world, cell, !adjacent ? Blocks.AIR.defaultBlockState() : layout.equals("mixed") ? state("carrots") : plant);
            }
        }
        BlockPos at = upper ? P.above() : P;
        for (String mode : new String[]{"tick", "meal"}) {
            // Enough rolls to separate even a 1/13 chance from 1/14 on dry soil.
            int trials = moisture == 0 && mode.equals("tick") ? 64 * N : N;
            Map<String, Integer> histogram = new TreeMap<>();
            for (int i = 0; i < trials; i++) {
                reset(world, P, plant);
                reset(world, P.above(), top);
                var crop = world.getBlockState(at);
                var cost = 0;
                if (mode.equals("tick")) {
                    if (crop.isRandomlyTicking()) crop.randomTick(world, at, world.getRandom());
                } else {
                    var meal = new ItemStack(Items.BONE_MEAL);
                    meal.useOn(UseOnContext.nonPlayer(world, meal, hit(at)));
                    cost = 1 - meal.getCount();
                }
                var key = Block.getId(world.getBlockState(P)) + "," + Block.getId(world.getBlockState(P.above())) + "," + cost;
                histogram.merge(key, 1, Integer::sum);
            }
            int light = world.getMaxLocalRawBrightness(P, 0);
            if (!layout.equals("room") && light != 15) throw new IllegalStateException("Outdoor light changed to " + light);
            out.printf("%s %d %d %d %s %b %d %b %d", mode, Block.getId(plant), Block.getId(top), moisture,
                layout, upper, light, plant.canSurvive(world, P), trials);
            histogram.forEach((key, n) -> out.print(" " + key + "=" + n));
            out.println();
        }
    }
}
