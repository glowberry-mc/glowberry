import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.ArrayDeque;
import java.util.LinkedHashMap;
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
import net.minecraft.network.protocol.game.ServerboundClientTickEndPacket;
import net.minecraft.network.protocol.game.ServerboundMovePlayerPacket;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.ai.attributes.Attributes;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.context.UseOnContext;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.BucketPickup;
import net.minecraft.world.level.block.BonemealSource;
import net.minecraft.world.level.block.BonemealableBlock;
import net.minecraft.world.level.levelgen.WorldgenRandom;
import net.minecraft.world.level.levelgen.XoroshiroRandomSource;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.BlockHitResult;
import net.minecraft.world.phys.Vec3;

/** Sample independent clicks, landings and individual random ticks on a reset plot. */
public final class FarmProbe {
    static final BlockPos P = new BlockPos(8, 80, 8);
    static final int N = 8192;
    // Separate 1 in 10 from both 1 in 9 and 1 in 11 at five standard errors.
    static final int LARGE_SAMPLE = 32 * N;
    static final InteractionHand HAND = InteractionHand.MAIN_HAND;

    public static void main(String[] args) {
        try {
            run(Path.of(args[0]), args.length > 1 ? args[1] : "farm");
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static void run(Path output, String mode) throws Exception {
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
        // The dark plot's roof spans the eight neighbouring chunks.
        int radius = mode.equals("spread") ? 1 : 0;
        for (int x = -radius; x <= radius; x++) {
            for (int z = -radius; z <= radius; z++) {
                world.setChunkForced(x, z, true);
                world.getChunk(x, z);
            }
        }
        var runTasks = GameTestServer.class.getDeclaredMethod("waitUntilNextTick");
        runTasks.setAccessible(true);
        // As in the redstone probe, let the server finish activating the
        // chunk before stepping the level alone. Otherwise a dripleaf can
        // accept a step while its scheduled tilt ticks never run.
        var poll = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        var ticks = net.minecraft.server.MinecraftServer.class.getDeclaredField("tickCount");
        ticks.setAccessible(true);
        long deadline = System.nanoTime() + 60_000_000_000L;
        while (!world.isPositionTickingWithEntitiesLoaded(ChunkPos.pack(0, 0))) {
            runTasks.invoke(server);
            ticks.setInt(server, ticks.getInt(server) + 1);
            for (int task = 0; task < 256 && (boolean) poll.invoke(server); task++) {}
            for (int task = 0; task < 256 && world.getChunkSource().pollTask(); task++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Forced chunk did not become ready");
            Thread.sleep(1);
        }
        try (var trace = new PrintWriter(output.toFile())) {
            world.getRandom().setSeed(43);
            var player = farmer(world, mode.startsWith("transform") ? heard : null);
            player.setPos(6.5, 80, 8.5);
            if (mode.startsWith("transform")) {
                transform(world, trace, player, mode.equals("transform-pack"));
                trace.println("end");
            } else if (mode.equals("copper")) {
                copper(world, trace);
                trace.println("end");
            } else if (mode.equals("natural")) {
                natural(world, trace, player);
                trace.println("end");
            } else if (mode.equals("spread")) {
                surface(world, trace, player);
                trace.println("end");
            } else if (mode.equals("trees")) {
                trees(world, trace);
                trace.println("end");
            } else if (mode.equals("growth")) {
                landings(world, trace);
                contacts(world, trace);
                plants(world, trace, player);
                trace.println("end");
            } else {
                soil(world, trace, player);
                compost(world, trace, player);
                crops(world, trace);
                lift(world, trace, player);
            }
        }
        server.close();
    }

    static ServerPlayer farmer(ServerLevel world) {
        return farmer(world, null);
    }

    static ServerPlayer farmer(ServerLevel world, StringBuilder channel) {
        var server = world.getServer();
        var player = new ServerPlayer(server, world, new GameProfile(UUID.randomUUID(), "Farmer"),
            ClientInformation.createDefault());
        player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND),
            player, CommonListenerCookie.createInitial(player.getGameProfile(), false)) {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet) {
                record(packet);
                if (channel == null) return;
                if (packet instanceof net.minecraft.network.protocol.game.ClientboundSoundPacket sound)
                    channel.append(",").append(BuiltInRegistries.SOUND_EVENT.getKey(sound.getSound().value()).getPath());
                if (packet instanceof net.minecraft.network.protocol.game.ClientboundLevelEventPacket event)
                    channel.append(",").append(event.getType());
            }
            @Override public boolean hasClientLoaded() { return true; }
        };
        player.setGameMode(GameType.SURVIVAL);
        return player;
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

    static final StringBuilder heard = new StringBuilder();
    static final StringBuilder nearby = new StringBuilder();

    static void transform(ServerLevel world, PrintWriter out, ServerPlayer player, boolean pack) throws Exception {
        var players = world.getServer().getPlayerList().getPlayers();
        players.add(player);
        var observer = farmer(world, nearby);
        observer.setPos(6.5, 80, 8.5);
        players.add(observer);
        var component = net.minecraft.core.component.DataComponents.BLOCK_TRANSFORMER;
        reset(world, P.below(), state("stone"));
        if (pack) {
            for (String block : new String[]{"dirt", "oak_log", "birch_log", "stone"})
                click(world, out, player, new ItemStack(Items.IRON_AXE), state(block), "normal", "-");
            players.remove(observer);
            players.remove(player);
            return;
        }
        for (var item : BuiltInRegistries.ITEM) {
            var stack = new ItemStack(item);
            if (item != Items.HONEYCOMB && !stack.has(component)) continue;
            String name = BuiltInRegistries.ITEM.getKey(item).getPath();
            for (var block : BuiltInRegistries.BLOCK) {
                String key = BuiltInRegistries.BLOCK.getKey(block).getPath();
                boolean copper = key.contains("copper") || key.endsWith("lightning_rod");
                boolean wood = key.endsWith("_log") || key.endsWith("_wood") || key.endsWith("_hyphae")
                    || key.equals("bamboo_block") || key.equals("crimson_stem") || key.equals("warped_stem");
                boolean soil = java.util.List.of("dirt", "grass_block", "dirt_path", "coarse_dirt",
                    "rooted_dirt", "podzol", "mycelium", "campfire", "soul_campfire").contains(key);
                if (!(name.endsWith("_axe") ? copper || wood : name.equals("honeycomb") ? copper : soil)) continue;
                var initial = block.defaultBlockState();
                // Use secondary clicks on statues so a bare one stays on the plot.
                if (key.endsWith("copper_stairs"))
                    initial = state(key + "[facing=east,half=top,waterlogged=true]");
                if (key.endsWith("copper_door"))
                    initial = state(key + "[facing=west,hinge=right,open=true]");
                if (key.endsWith("copper_trapdoor"))
                    initial = state(key + "[facing=south,half=top,open=true,waterlogged=true]");
                if (wood) initial = initial.setValue(BlockStateProperties.AXIS, Direction.Axis.X);
                for (String mode : new String[]{"normal", "sneak", "off", "creative", "down", "blocked"}) {
                    click(world, out, player, stack.copy(), initial, mode, "-");
                }
            }
        }
        for (var source : java.util.List.of(Items.IRON_AXE, Items.IRON_HOE, Items.IRON_SHOVEL, Items.HONEYCOMB)) {
            var stack = new ItemStack(Items.IRON_PICKAXE);
            if (source == Items.HONEYCOMB) {
                var registry = world.registryAccess().lookupOrThrow(net.minecraft.core.registries.Registries.BLOCK_TRANSFORMER);
                stack.set(component, registry.getOrThrow(net.minecraft.resources.ResourceKey.create(
                    net.minecraft.core.registries.Registries.BLOCK_TRANSFORMER, net.minecraft.resources.Identifier.parse("honeycomb"))));
            } else stack.set(component, new ItemStack(source).get(component));
            for (var base : java.util.List.of(Items.IRON_PICKAXE, Items.STICK)) {
                var patched = new ItemStack(base);
                patched.set(component, stack.get(component));
                for (String block : new String[]{"oak_log[axis=z]", "dirt", "exposed_copper", "campfire"}) {
                    click(world, out, player, patched.copy(), state(block), "normal", BuiltInRegistries.ITEM.getKey(source).getPath());
                }
            }
        }
        for (var item : java.util.List.of(Items.IRON_AXE, Items.IRON_HOE, Items.IRON_SHOVEL)) {
            var stack = new ItemStack(item);
            stack.remove(component);
            for (String block : new String[]{"oak_log", "dirt", "campfire"}) {
                click(world, out, player, stack.copy(), state(block), "normal", "removed");
            }
        }
        extraClicks(world, out, player);
        players.remove(observer);
        players.remove(player);
    }

    static void extraClicks(ServerLevel world, PrintWriter out, ServerPlayer player) throws Exception {
        var component = net.minecraft.core.component.DataComponents.BLOCK_TRANSFORMER;
        // Honeycomb with its component removed, and with the axe transformer.
        var bare = new ItemStack(Items.HONEYCOMB);
        bare.remove(component);
        for (String block : new String[]{"copper_block", "oak_log[axis=z]"})
            click(world, out, player, bare.copy(), state(block), "normal", "removed");
        var axeComb = new ItemStack(Items.HONEYCOMB);
        axeComb.set(component, new ItemStack(Items.IRON_AXE).get(component));
        for (String block : new String[]{"copper_block", "exposed_copper", "waxed_copper_block", "oak_log[axis=z]", "dirt"})
            click(world, out, player, axeComb.copy(), state(block), "normal", "axe");
        // Hoe with the axe transformer.
        var hoeAxe = new ItemStack(Items.IRON_HOE);
        hoeAxe.set(component, new ItemStack(Items.IRON_AXE).get(component));
        for (String block : new String[]{"oak_log[axis=z]", "dirt", "rooted_dirt"})
            click(world, out, player, hoeAxe.copy(), state(block), "normal", "axe");
        // An offhand click bypasses the default action on a door too.
        click(world, out, player, new ItemStack(Items.IRON_AXE), state("exposed_copper_door"), "plain_off", "-");
        // Axe without sneaking on every statue.
        for (var block : BuiltInRegistries.BLOCK) {
            String key = BuiltInRegistries.BLOCK.getKey(block).getPath();
            if (!key.endsWith("copper_golem_statue")) continue;
            for (String mode : new String[]{"plain", "plain_creative", "plain_off"}) {
                click(world, out, player, new ItemStack(Items.IRON_AXE), block.defaultBlockState(), mode, "-");
            }
        }
        // Shovel with its transformer removed on campfires.
        var shovel = new ItemStack(Items.IRON_SHOVEL);
        shovel.remove(component);
        click(world, out, player, shovel.copy(), state("soul_campfire"), "sneak", "removed");
        // A nearly broken axe strips and breaks.
        var worn = new ItemStack(Items.WOODEN_AXE);
        worn.setDamageValue(worn.getMaxDamage() - 1);
        click(world, out, player, worn, state("oak_log"), "normal", "-");
        for (String block : new String[]{"exposed_copper_chest", "waxed_copper_chest"}) {
            for (var item : java.util.List.of(Items.HONEYCOMB, Items.IRON_AXE))
                click(world, out, player, new ItemStack(item), state(block + "[type=left]"), "pair", "-");
        }
        // Honeycomb stack of three.
        var three = new ItemStack(Items.HONEYCOMB, 3);
        click(world, out, player, three, state("cut_copper_stairs[facing=east,half=top,waterlogged=true]"), "normal", "-");
        click(world, out, player, new ItemStack(Items.HONEYCOMB, 3), state("cut_copper_stairs"), "creative", "-");
    }

    static void click(ServerLevel world, PrintWriter out, ServerPlayer player, ItemStack stack,
            BlockState initial, String mode, String override) throws Exception {
        boolean plain = mode.startsWith("plain");
        if (plain) mode = mode.equals("plain") ? "normal" : mode.substring(6);
        var hand = mode.equals("off") ? InteractionHand.OFF_HAND : HAND;
        var face = mode.equals("down") ? Direction.DOWN : Direction.EAST;
        player.setGameMode(mode.equals("creative") ? GameType.CREATIVE : GameType.SURVIVAL);
        boolean sneak = !plain && (mode.equals("sneak") || initial.getBlock() instanceof net.minecraft.world.level.block.ChestBlock
            || initial.getBlock() instanceof net.minecraft.world.level.block.DoorBlock
            || initial.getBlock() instanceof net.minecraft.world.level.block.TrapDoorBlock
            || initial.hasProperty(BlockStateProperties.COPPER_GOLEM_POSE));
        player.setShiftKeyDown(sneak);
        player.setItemInHand(HAND, ItemStack.EMPTY);
        player.setItemInHand(InteractionHand.OFF_HAND, ItemStack.EMPTY);
        player.setItemInHand(hand, stack);
        reset(world, P, Blocks.AIR.defaultBlockState());
        reset(world, P.above(), initial.getBlock() instanceof net.minecraft.world.level.block.DoorBlock
            ? initial.setValue(BlockStateProperties.DOUBLE_BLOCK_HALF, net.minecraft.world.level.block.state.properties.DoubleBlockHalf.UPPER)
            : mode.equals("blocked") ? state("stone") : state("air"));
        var partner = mode.equals("pair") ? initial.setValue(BlockStateProperties.CHEST_TYPE,
            net.minecraft.world.level.block.state.properties.ChestType.RIGHT) : Blocks.AIR.defaultBlockState();
        reset(world, P.east(), partner);
        reset(world, P, initial);
        int count = stack.getCount(), damage = stack.getDamageValue();
        heard.setLength(0);
        nearby.setLength(0);
        String name = BuiltInRegistries.ITEM.getKey(stack.getItem()).getPath();
        var usedItem = stack.getItem();
        int usedBefore = player.getStats().getValue(net.minecraft.stats.Stats.ITEM_USED.get(usedItem));
        player.gameMode.useItemOn(player, world, stack, hand, new BlockHitResult(Vec3.atCenterOf(P), face, P, false));
        int usedAfter = player.getStats().getValue(net.minecraft.stats.Stats.ITEM_USED.get(usedItem));
        var held = player.getItemInHand(hand);
        out.printf("%s %s %d %s %d %d %d -%s -%s %d %d %d %d %d", name, override,
            Block.getId(initial), sneak ? mode + "+" : mode, Block.getId(world.getBlockState(P)),
            held.getCount(), held.getDamageValue(), heard, nearby, usedAfter - usedBefore, count, damage,
            Block.getId(partner), Block.getId(world.getBlockState(P.east())));
        for (var drop : world.getEntitiesOfClass(ItemEntity.class, new AABB(P).inflate(2))) {
            out.printf(" %s:%d", BuiltInRegistries.ITEM.getKey(drop.getItem().getItem()).getPath(), drop.getItem().getCount());
            drop.discard();
        }
        out.println();
    }

    static void copper(ServerLevel world, PrintWriter out) throws Exception {
        reset(world, P.below(), Blocks.STONE.defaultBlockState());
        for (var block : BuiltInRegistries.BLOCK) {
            var name = BuiltInRegistries.BLOCK.getKey(block).getPath();
            if (!name.contains("copper") && !name.contains("lightning_rod")) continue;
            if (!block.defaultBlockState().isRandomlyTicking()) continue;
            if (name.endsWith("_door")) {
                copperPair(world, out, state(name + "[half=lower]"), P.above(), state(name + "[half=upper]"));
            } else {
                copperTicks(world, out, block.defaultBlockState(), P.east(), Blocks.AIR.defaultBlockState(), P);
                if (name.endsWith("_chest")) {
                    copperPair(world, out, state(name + "[type=left]"), P.east(), state(name + "[type=right]"));
                }
            }
        }
        for (var name : java.util.List.of("oxidized_copper", "waxed_copper_block")) {
            copperTicks(world, out, state(name), P.east(), Blocks.AIR.defaultBlockState(), P);
        }
        for (var neighbour : java.util.List.of("copper_block", "exposed_copper_bars", "weathered_copper",
                "oxidized_cut_copper_slab", "waxed_copper_block")) {
            for (int distance : new int[]{4, 5}) {
                copperTicks(world, out, state("exposed_copper"), P.offset(1, 1, distance - 2), state(neighbour), P);
            }
        }
    }

    static void copperPair(ServerLevel world, PrintWriter out, BlockState first, BlockPos other, BlockState second) {
        copperTicks(world, out, first, other, second, P);
        copperTicks(world, out, first, other, second, other);
    }

    // Tick just one position and record both states after the shape updates.
    static void copperTicks(ServerLevel world, PrintWriter out, BlockState first, BlockPos other, BlockState second, BlockPos at) {
        var random = net.minecraft.util.RandomSource.create(42);
        int samples = 65536, changes = 0;
        reset(world, P, first);
        reset(world, other, second);
        var target = world.getBlockState(at);
        var a = first;
        var b = second;
        for (int i = 0; i < samples; i++) {
            random.setSeed(i * 100003L + 42);
            if (target.isRandomlyTicking()) target.randomTick(world, at, random);
            if (world.getBlockState(P) == first && world.getBlockState(other) == second) continue;
            changes++;
            a = world.getBlockState(P);
            b = world.getBlockState(other);
            reset(world, P, first);
            reset(world, other, second);
        }
        out.printf("copper %d %d %d %d %d %d %d %d %d %d%n", Block.getId(first), Block.getId(second),
            other.getX(), other.getY(), other.getZ(), at.equals(P) ? 0 : 1, samples, changes, Block.getId(a), Block.getId(b));
        reset(world, other, Blocks.AIR.defaultBlockState());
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

    static boolean ripeBush(BlockState plant) {
        return plant.is(Blocks.SWEET_BERRY_BUSH) && plant.getValue(BlockStateProperties.AGE_3) >= 2;
    }

    static void loot(ServerLevel world, PrintWriter out, BlockState plant) {
        // Three seeds from a new stem is a rare bin.
        int trials = plant.is(Blocks.PUMPKIN_STEM) || plant.is(Blocks.MELON_STEM) ? 8 * N : N;
        if (ripeBush(plant)) trials = LARGE_SAMPLE;
        var drops = new TreeMap<String, Integer>();
        var harvest = new TreeMap<String, Integer>();
        for (int i = 0; i < trials; i++) {
            harvest.clear();
            for (var stack : Block.getDrops(plant, world, P, null, null, ItemStack.EMPTY)) {
                if (stack.isEmpty()) continue;
                harvest.merge(BuiltInRegistries.ITEM.getKey(stack.getItem()).toString(), stack.getCount(), Integer::sum);
            }
            harvest.forEach((item, count) -> drops.merge(item + "," + count, 1, Integer::sum));
        }
        out.printf("loot %d %d", Block.getId(plant), trials);
        drops.forEach((key, count) -> out.print(" " + key + "=" + count));
        out.println();
    }

    static void settleLight(ServerLevel world, int expected) throws InterruptedException {
        long deadline = System.nanoTime() + 10_000_000_000L;
        while (System.nanoTime() < deadline) {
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

    static void landings(ServerLevel world, PrintWriter out) throws Exception {
        world.getGameRules().set(GameRules.MOB_GRIEFING, true, world.getServer());
        for (var soil : new BlockState[]{state("dirt"), state("farmland[moisture=7]")}) {
            for (var cover : new BlockState[]{state("air"), state("sweet_berry_bush[age=3]")}) {
                // From rest the penultimate move enters the bush. At the higher
                // speed the final move crosses it and can itself trample the soil.
                for (double speed : new double[]{0, -1.6}) {
                    var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
                    // NoAI would also stop gravity.
                    pig.getAttribute(Attributes.MOVEMENT_SPEED).setBaseValue(0);
                    fall(world, out, pig, soil, cover, speed);
                    fall(world, out, farmer(world), soil, cover, speed);
                }
            }
        }
    }

    static void fall(ServerLevel world, PrintWriter out, LivingEntity subject, BlockState soil, BlockState cover, double speed) {
        reset(world, P.below(), soil);
        reset(world, P, cover);
        subject.setPos(8.5, 90, 8.5);
        subject.setOldPosAndRot();
        subject.setInvulnerableTime(0);
        if (subject instanceof ServerPlayer player) {
            world.addNewPlayer(player);
            double floor = soil.is(Blocks.DIRT) ? 80 : 79.9375;
            double dy = speed;
            for (int i = 0; i < 40 && !player.onGround(); i++) {
                player.tick();
                player.connection.tick();
                double y = Math.max(floor, player.getY() + dy);
                player.connection.handleMovePlayer(new ServerboundMovePlayerPacket.Pos(8.5, y, 8.5, y == floor, false));
                player.connection.handleClientTickEnd(ServerboundClientTickEndPacket.INSTANCE);
                dy = (dy - 0.08) * 0.98;
            }
        } else {
            subject.setDeltaMovement(0, speed, 0);
            if (!world.addFreshEntity(subject)) throw new IllegalStateException("Could not add pig");
            for (int i = 0; i < 40 && !subject.onGround(); i++) world.tickNonPassenger(subject);
        }
        if (!subject.onGround()) throw new IllegalStateException("No landing");
        var source = subject.getLastDamageSource();
        out.printf("landing %s %d %d %s %s %s %s %d%n", subject instanceof ServerPlayer ? "player" : "pig",
            Block.getId(soil), Block.getId(cover), speed, subject.getY(),
            source == null ? "none" : source.typeHolder().unwrapKey().orElseThrow().identifier(),
            subject.getMaxHealth() - subject.getHealth(), Block.getId(world.getBlockState(P.below())));
        if (subject instanceof ServerPlayer player) world.removePlayerImmediately(player, Entity.RemovalReason.DISCARDED);
        else subject.discard();
    }

    static void contacts(ServerLevel world, PrintWriter out) throws Exception {
        var touch = net.minecraft.world.entity.Entity.class.getDeclaredMethod("applyEffectsFromBlocks");
        touch.setAccessible(true);
        reset(world, P.below(), state("dirt"));
        for (String name : new String[]{"air", "sweet_berry_bush", "sweet_berry_bush[age=1]",
                "sweet_berry_bush[age=2]", "sweet_berry_bush[age=3]"}) {
            var bush = state(name);
            reset(world, P, bush);
            for (double speed : new double[]{0.0, 0.001, 0.0029, 0.0031, 0.2}) {
                var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
                pig.setNoAi(true);
                pig.setNoGravity(true);
                pig.setPos(8.5, 80, 8.5);
                pig.setOldPosAndRot();
                pig.move(net.minecraft.world.entity.MoverType.SELF, new Vec3(speed, 0.0, 0.0));
                touch.invoke(pig);
                var first = pig.position();
                double damage = pig.getMaxHealth() - pig.getHealth();
                pig.move(net.minecraft.world.entity.MoverType.SELF, new Vec3(0.2, 0.1, 0.2));
                var second = pig.position().subtract(first);
                out.printf("contact %d %s %s %s %s %s %s%n", Block.getId(bush), speed, first.x - 8.5,
                    damage, second.x, second.y, second.z);
            }
        }
    }

    // The cells listed here are both the fixture and the observation window.
    // Record changes by cell index, so a sixteen-block stalk still fits on one line.
    static void sample(ServerLevel world, PrintWriter out, ServerPlayer player,
                       Map<BlockPos, BlockState> cells, boolean harvest, int n) {
        var plant = cells.get(P);
        for (String action : harvest ? new String[]{"tick", "meal", "pick"} : new String[]{"tick", "meal"}) {
            int trials = n;
            if (action.equals("tick")) {
                if (plant.is(Blocks.NETHER_WART) || plant.is(Blocks.CAVE_VINES) || plant.is(Blocks.KELP)
                        || (plant.is(Blocks.CACTUS) && plant.getValue(BlockStateProperties.AGE_15) == 8)) {
                    trials = Math.max(n, LARGE_SAMPLE);
                }
            } else if (harvest) {
                // Picking a vine is deterministic. A bush can give two different stack sizes.
                trials = ripeBush(plant) ? LARGE_SAMPLE : Math.min(n, N);
            }
            var counts = new TreeMap<String, Integer>();
            int light = world.getMaxLocalRawBrightness(P, 0);
            int above = world.getMaxLocalRawBrightness(P.above(), 0);
            for (int i = 0; i < trials; i++) {
                cells.forEach((pos, block) -> reset(world, pos, block));
                if ((plant.is(Blocks.PUMPKIN_STEM) || plant.is(Blocks.MELON_STEM))
                        && world.getMaxLocalRawBrightness(P, 0) != light) {
                    throw new IllegalStateException("Stem light changed while sampling");
                }
                int cost = 0;
                if (action.equals("tick")) {
                    if (plant.isRandomlyTicking()) plant.randomTick(world, P, world.getRandom());
                } else {
                    var held = action.equals("meal") ? new ItemStack(Items.BONE_MEAL) : ItemStack.EMPTY;
                    player.setItemInHand(HAND, held);
                    player.gameMode.useItemOn(player, world, held, HAND, hit(P));
                    if (action.equals("meal")) cost = 1 - held.getCount();
                }
                var key = new StringBuilder().append(cost);
                int index = 0;
                for (var cell : cells.entrySet()) {
                    var after = world.getBlockState(cell.getKey());
                    if (after != cell.getValue()) key.append(',').append(index).append(':').append(Block.getId(after));
                    index++;
                }
                if (harvest && !action.equals("tick")) {
                    for (var entity : world.getEntitiesOfClass(ItemEntity.class, new AABB(P).inflate(2))) {
                        var drop = entity.getItem();
                        key.append(',').append(BuiltInRegistries.ITEM.getKey(drop.getItem())).append(':').append(drop.getCount());
                        entity.discard();
                    }
                }
                counts.merge(key.toString(), 1, Integer::sum);
            }
            out.printf("%s %d %d %d %d", action, trials, light, above, plant.getLightEmission());
            cells.forEach((pos, block) -> out.printf(" %d,%d,%d,%d", pos.getX() - P.getX(), pos.getY() - P.getY(),
                pos.getZ() - P.getZ(), Block.getId(block)));
            out.print(" |");
            counts.forEach((key, count) -> out.printf(" %s=%d", key, count));
            out.println();
            out.flush();
        }
        cells.keySet().forEach(pos -> reset(world, pos, Blocks.AIR.defaultBlockState()));
    }

    static Map<BlockPos, BlockState> column(String plant, String base, String... above) throws Exception {
        var cells = new LinkedHashMap<BlockPos, BlockState>();
        cells.put(P, state(plant));
        cells.put(P.below(), state(base));
        for (int i = 0; i < above.length; i++) cells.put(P.above(i + 1), state(above[i]));
        return cells;
    }

    static void plants(ServerLevel world, PrintWriter out, ServerPlayer player) throws Exception {
        reset(world, P, state("air"));
        reset(world, P.below(), state("air"));
        settleLight(world, 15);
        for (String kind : new String[]{"cocoa", "nether_wart", "sweet_berry_bush"}) {
            for (int age = 0; age <= (kind.equals("cocoa") ? 2 : 3); age++) {
                var cells = column(kind + "[age=" + age + "]", kind.equals("nether_wart") ? "soul_sand" : "dirt");
                if (kind.equals("cocoa")) cells.put(P.north(), state("jungle_log"));
                sample(world, out, player, cells, kind.equals("sweet_berry_bush"), N);
                loot(world, out, cells.get(P));
            }
        }
        for (String fruit : new String[]{"pumpkin", "melon"}) {
            for (int age = 0; age <= 7; age++) {
                var cells = field(fruit, age, "farmland[moisture=7]");
                sample(world, out, player, cells, false, N);
                loot(world, out, cells.get(P));
            }
            var mixed = field(fruit, 7, "dirt");
            mixed.put(P.north().below(), state("stone"));
            mixed.put(P.south(), state("short_grass"));
            mixed.put(P.west().below(), state("grass_block"));
            sample(world, out, player, mixed, false, LARGE_SAMPLE);
            var crowded = field(fruit, 4, "farmland");
            crowded.put(P.south().east(), crowded.get(P));
            sample(world, out, player, crowded, false, LARGE_SAMPLE);
            var attached = column("attached_" + fruit + "_stem[facing=north]", "farmland");
            attached.put(P.north(), state(fruit));
            sample(world, out, player, attached, false, 256);
            loot(world, out, attached.get(P));
            loot(world, out, state(fruit));
        }
        for (String kind : new String[]{"cactus", "sugar_cane"}) {
            for (int height = 1; height <= 3; height++) {
                for (int age = 0; age <= 15; age++) {
                    var cells = column(kind + "[age=" + age + "]", "sand", "air", "air");
                    for (int i = 1; i < height; i++) cells.put(P.below(i), state(kind));
                    cells.put(P.below(height), state("sand"));
                    if (kind.equals("sugar_cane")) cells.put(P.below(height).east(), state("water"));
                    sample(world, out, player, cells, false, age == 15 || age == 8 ? N : 256);
                    if (height == 1) loot(world, out, cells.get(P));
                }
            }
            sample(world, out, player, column(kind + "[age=15]", "sand", "stone"), false, 256);
        }
        sample(world, out, player, column("cactus[age=8]", "sand", "air", "stone"), false, N);
        var tall = column("cactus[age=8]", "cactus", "air");
        tall.put(P.below(2), state("cactus"));
        tall.put(P.below(3), state("cactus"));
        tall.put(P.below(4), state("sand"));
        sample(world, out, player, tall, false, N);
        sample(world, out, player, column("cave_vines", "stone", "stone"), true, N);
        for (int age = 0; age <= 25; age++) {
            for (boolean berries : new boolean[]{false, true}) {
                var vine = column("cave_vines[age=" + age + ",berries=" + berries + "]", "air", "stone");
                // Only about one tick in ten reaches the roll for berries on the new tip.
                sample(world, out, player, vine, true, age == 0 ? 256 * N : N);
                loot(world, out, vine.get(P));
            }
            var kelp = column("kelp[age=" + age + "]", "stone", "water");
            sample(world, out, player, kelp, false, age == 0 ? LARGE_SAMPLE : N);
            loot(world, out, kelp.get(P));
        }
        for (boolean berries : new boolean[]{false, true}) {
            var vine = column("cave_vines_plant[berries=" + berries + "]", "cave_vines", "stone");
            sample(world, out, player, vine, true, 512);
            loot(world, out, vine.get(P));
        }
        for (String target : new String[]{"air", "water[level=3]", "water[level=8]", "oak_slab[waterlogged=true]"}) {
            sample(world, out, player, column("kelp", "stone", target), false, N);
        }
        for (int age : new int[]{5, 25}) {
            sample(world, out, player, column("kelp_plant", "stone", "kelp[age=" + age + "]", "water"), false, N);
        }
        loot(world, out, state("kelp_plant"));
        settleLight(world, 15);
        sample(world, out, player, column("bamboo_sapling", "dirt", "air"), false, N);
        loot(world, out, state("bamboo_sapling"));
        for (String kind : new String[]{"bamboo_sapling", "bamboo"}) {
            sample(world, out, player, column(kind, "dirt", "stone"), false, 256);
        }
        for (String leaves : new String[]{"none", "small", "large"}) {
            for (int age : new int[]{0, 1}) {
                for (int stage : new int[]{0, 1}) {
                    String stalk = "bamboo[leaves=" + leaves + ",age=" + age + ",stage=" + stage + "]";
                    sample(world, out, player, column(stalk, "dirt", "air", "air"), false, N);
                    loot(world, out, state(stalk));
                }
            }
        }
        for (int height = 3; height <= 5; height++) {
            var cells = column("bamboo[leaves=small]", "bamboo[leaves=small]", "air", "air");
            for (int i = 2; i < height; i++) cells.put(P.below(i), state("bamboo"));
            cells.put(P.below(height), state("dirt"));
            sample(world, out, player, cells, false, N);
        }
        for (int height : new int[]{2, 3, 4, 10, 11, 12, 13, 14, 15, 16}) {
            var cells = column(height == 2 ? "bamboo[leaves=small]" : "bamboo[age=1,leaves=large]",
                height == 2 ? "bamboo" : "bamboo[age=1,leaves=small]", "air", "air");
            for (int i = 2; i < height; i++) cells.put(P.below(i), state("bamboo[age=1]"));
            cells.put(P.below(height), state("dirt"));
            sample(world, out, player, cells, false, height >= 11 && height < 16 ? LARGE_SAMPLE : N);
        }
        sample(world, out, player, column("bamboo", "dirt", "bamboo[leaves=small]", "air", "air"), false, N);
        sample(world, out, player, column("bamboo", "dirt", "bamboo[stage=1]", "air", "air"), false, N);
        sample(world, out, player, column("bamboo", "dirt", "bamboo", "stone"), false, N);
        for (var at : BlockPos.betweenClosed(P.offset(-3,-2,-3), P.offset(3,3,3))) {
            int dx = at.getX() - P.getX(), dy = at.getY() - P.getY(), dz = at.getZ() - P.getZ();
            boolean wall = Math.abs(dx) == 3 || dy == -2 || dy == 3 || Math.abs(dz) == 3;
            world.setBlockAndUpdate(at, wall ? Blocks.STONE.defaultBlockState() : Blocks.AIR.defaultBlockState());
        }
        for (int light : new int[]{0, 7, 8, 9, 10}) {
            world.setBlockAndUpdate(P.east(2), state("light[level=" + (light + 2) + "]"));
            settleLight(world, light);
            sample(world, out, player, column("sweet_berry_bush", "dirt"), true, N);
            sample(world, out, player, column("bamboo", "dirt", "air", "air"), false, N);
            sample(world, out, player, column("bamboo_sapling", "dirt", "air", "air"), false, N);
            var cocoa = column("cocoa", "dirt");
            cocoa.put(P.north(), state("jungle_log"));
            sample(world, out, player, cocoa, false, N);
            sample(world, out, player, column("nether_wart", "soul_sand"), false, N);
        }
        // A pumpkin can shade the stem from a side light between trials.
        // Illuminate these plots from above, clear of every fruit position.
        world.setBlockAndUpdate(P.east(2), Blocks.AIR.defaultBlockState());
        for (int light : new int[]{0, 7, 8, 9, 10}) {
            world.setBlockAndUpdate(P.above(2), state("light[level=" + (light + 2) + "]"));
            settleLight(world, light);
            sample(world, out, player, field("pumpkin", 6, "farmland[moisture=7]"), false, N);
        }
    }

    static Map<BlockPos, BlockState> field(String fruit, int age, String soil) throws Exception {
        var cells = column(fruit + "_stem[age=" + age + "]", "farmland[moisture=7]");
        for (var at : BlockPos.betweenClosed(P.offset(-1,0,-1), P.offset(1,0,1))) {
            if (at.equals(P)) continue;
            cells.put(at.immutable(), state("air"));
            cells.put(at.below(), state(soil));
        }
        return cells;
    }
    // Measure the roll separately from the space check. Even a successful
    // dose can leave the plot unchanged, for example under a low ceiling.
    static void rolls(ServerLevel world, PrintWriter out, String name, String soil, String above) throws Exception {
        var plant = state(name);
        var base = state(soil);
        var top = state(above);
        reset(world, P.below(), base);
        reset(world, P.above(), top);
        reset(world, P, plant);
        var source = BonemealSource.INTERACTION;
        var target = (BonemealableBlock)plant.getBlock();
        boolean valid = target.isValidBonemealTarget(world, P, plant, source);
        boolean supported = plant.canSurvive(world, P);
        int light = world.getMaxLocalRawBrightness(P, 0);
        int sky = world.getMaxLocalRawBrightness(P.above(), 0);
        int trials = 8 * N, success = 0, ticks = 0;
        int next = Block.getId(plant);
        for (int i = 0; i < trials; i++) {
            if (valid && target.isBonemealSuccess(world, world.getRandom(), P, plant, source)) success++;
            if (plant.isRandomlyTicking() && !name.endsWith("_mushroom")) {
                plant.randomTick(world, P, world.getRandom());
                if (world.getBlockState(P) != plant) {
                    ticks++;
                    next = Block.getId(world.getBlockState(P));
                    reset(world, P, plant);
                }
            }
        }
        out.printf("roll %d %d %d %d %d %b %b %d %d %d %d%n", Block.getId(plant), Block.getId(base),
            Block.getId(top), light, sky, supported, valid, trials, success, ticks, next);
    }

    // A square of soil in air. Record the whole difference, including the
    // soil and the three unclicked saplings, then undo it before the next run.
    static void shape(ServerLevel world, PrintWriter out, String plantName, String soil, String layout,
                      int seed) throws Exception {
        shape(world, out, plantName, soil, layout, seed, Map.of());
    }

    static void shape(ServerLevel world, PrintWriter out, String plantName, String soil, String layout,
                      int seed, Map<BlockPos, BlockState> neighbours) throws Exception {
        var plant = state(plantName);
        var ground = state(soil);
        var air = Blocks.AIR.defaultBlockState();
        int floor = layout.equals("surface") ? 0 : -1;
        for (var p : BlockPos.betweenClosed(P.offset(-12,floor,-12), P.offset(12,floor,12))) reset(world, p, ground);
        var cells = new LinkedHashMap<BlockPos, BlockState>();
        if (layout.startsWith("square") || layout.equals("crowd")) {
            int corner = layout.equals("crowd") ? 3 : layout.charAt(6) - '0';
            var start = P.offset(-(corner % 2), 0, -(corner / 2));
            int end = layout.equals("crowd") ? 2 : 1;
            for (int x = 0; x <= end; x++) for (int z = 0; z <= end; z++)
                cells.put(start.offset(x, 0, z), plant.getBlock().defaultBlockState());
        }
        if (layout.equals("fork")) {
            for (int dx = -1; dx <= 1; dx++) for (int dz = -1; dz <= 1; dz++)
                if (dx * dz <= 0) cells.put(P.offset(dx, 0, dz), plant.getBlock().defaultBlockState());
        }
        if (layout.equals("covered")) cells.put(P.above(), state("stone"));
        if (layout.equals("pair") || layout.equals("pairwet") || layout.equals("pairblocked")) cells.put(P.above(), plant.setValue(BlockStateProperties.DOUBLE_BLOCK_HALF,
            net.minecraft.world.level.block.state.properties.DoubleBlockHalf.UPPER));
        if (layout.equals("pairwet")) cells.put(P.above(2), state("water"));
        if (layout.equals("thin")) cells.put(P.above(), state("short_grass"));
        if (layout.equals("flowing")) cells.put(P.above(), state("water[level=2]"));
        if (layout.equals("upper")) {
            cells.put(P.below(), state("small_dripleaf"));
            cells.put(P.below(2), state("clay"));
        }
        if (layout.equals("twist")) cells.put(P.above(), state("twisting_vines"));
        if (layout.equals("weep")) {
            cells.put(P.above(), state("netherrack"));
            cells.put(P.below(), state("weeping_vines"));
        }
        if (layout.equals("nyliumboth")) cells.put(P.east(), state("crimson_nylium"));
        if (layout.startsWith("nylium")) cells.put(P.west(), state("warped_nylium"));
        if (layout.equals("ceiling")) cells.put(P.above(), state("netherrack"));
        if (layout.equals("stem")) cells.put(P.above(), state("big_dripleaf[facing=east]"));
        if (layout.endsWith("blocked")) cells.put(P.above(2), Blocks.STONE.defaultBlockState());
        if (layout.equals("flower")) cells.put(P.east(2), Blocks.POPPY.defaultBlockState());
        if (layout.equals("distant")) cells.put(P.east(3), Blocks.POPPY.defaultBlockState());
        if (layout.equals("wet")) cells.put(P.above(), state("water"));
        if (layout.equals("side")) cells.put(P.east().above(4), Blocks.STONE.defaultBlockState());
        if (layout.equals("hanging")) cells.put(P.above(), state("mangrove_leaves[persistent=true]"));
        boolean detector = layout.equals("detector") || layout.equals("powered");
        boolean grass = surfaceMode && plant.is(Blocks.GRASS_BLOCK);
        if (grass) {
            world.getBlockTicks().clearArea(net.minecraft.world.level.levelgen.structure.BoundingBox.fromCorners(
                P.offset(-12,-5,-12), P.offset(12,40,12)));
        }
        if (detector) {
            // Drain the previous plot's ticks before placing the instruments.
            for (int i = 0; i < 6; i++) world.tick(() -> true);
            cells.put(P.north(), state("observer[facing=south]"));
            cells.put(P.south(), state("oak_fence"));
            if (layout.equals("powered")) {
                cells.put(P.west(2), state("redstone_block"));
                cells.put(P.west(), state("repeater[facing=west,powered=true]"));
                cells.put(P.east(), state("redstone_lamp"));
            } else {
                cells.put(P.east(), state("redstone_lamp[lit=true]"));
            }
            if (plant.is(Blocks.OAK_SAPLING)) {
                cells.put(P.offset(3, 3, 0), state("observer[facing=west]"));
                cells.put(P.offset(3, 4, 0), state("redstone_lamp[lit=true]"));
            }
        }
        cells.putAll(neighbours);
        cells.put(P, plant);
        cells.forEach((p, block) -> reset(world, p, block));
        var random = new WorldgenRandom(new XoroshiroRandomSource(seed));
        boolean valid = plant.getBlock() instanceof BonemealableBlock b
            && b.isValidBonemealTarget(world, P, plant, BonemealSource.INTERACTION);
        if (valid && plant.getBlock() instanceof BonemealableBlock target)
            target.performBonemeal(world, random, P, plant, BonemealSource.INTERACTION);
        out.printf("grow %d %d %s", seed, Block.getId(ground), layout);
        if (surfaceMode) {
            out.print(" " + valid);
            for (var entity : world.getEntitiesOfClass(ItemEntity.class, new AABB(P).inflate(3))) {
                out.print("," + BuiltInRegistries.ITEM.getKey(entity.getItem().getItem()));
                entity.discard();
            }
        }
        cells.forEach((p, block) -> cell(out, p, block));
        out.print(" |");
        var ticks = new LinkedHashMap<BlockPos, BlockState>();
        for (var p : BlockPos.betweenClosed(P.offset(-12,-5,-12), P.offset(12,40,12))) {
            var block = world.getBlockState(p);
            var before = p.getY() == P.getY() + floor ? ground : air;
            if (block != cells.getOrDefault(p, before)) cell(out, p, block);
            if ((detector || grass) && !block.isAir() && world.getBlockTicks().hasScheduledTick(p, block.getBlock()))
                ticks.put(p.immutable(), block);
            if (!block.isAir() && (surfaceMode || p.getY() != P.getY() - 1)) reset(world, p, air);
        }
        if (detector || grass) {
            out.print(" |");
            ticks.forEach((p, block) -> cell(out, p, block));
        }
        out.println();
        out.flush();
    }

    static void cell(PrintWriter out, BlockPos p, BlockState block) {
        out.print(" " + (p.getX() - P.getX()) + "," + (p.getY() - P.getY()) + ","
            + (p.getZ() - P.getZ()) + "," + Block.getId(block));
    }

    // Each seed gets one tick. Only the seeds that left a second mushroom
    // need coordinates. A miss, including a failed walk, leaves no entry.
    static void spread(ServerLevel world, PrintWriter out, String name, String soil, int neighbours) throws Exception {
        var mushroom = state(name);
        var base = state(soil);
        for (var p : BlockPos.betweenClosed(P.offset(-5,-1,-5), P.offset(5,-1,5))) reset(world, p, base);
        reset(world, P, mushroom);
        for (int i = 1; i <= neighbours; i++) reset(world, P.east(i), mushroom);
        int trials = 2 * N;
        out.printf("spread %d %d %d %d %d", Block.getId(mushroom), Block.getId(base), neighbours,
            world.getMaxLocalRawBrightness(P, 0), trials);
        var floor = BlockPos.betweenClosed(P.offset(-5,0,-5), P.offset(5,0,5));
        for (int seed = 0; seed < trials; seed++) {
            mushroom.randomTick(world, P, new WorldgenRandom(new XoroshiroRandomSource(seed)));
            for (var p : floor) {
                if (p.getZ() == P.getZ() && p.getX() >= P.getX() && p.getX() <= P.getX() + neighbours) continue;
                if (world.getBlockState(p) == mushroom) {
                    out.printf(" %d,%d,%d", seed, p.getX() - P.getX(), p.getZ() - P.getZ());
                    reset(world, p, Blocks.AIR.defaultBlockState());
                }
            }
        }
        out.println();
        for (int i = 0; i <= neighbours; i++) reset(world, P.east(i), Blocks.AIR.defaultBlockState());
    }

    static final String[] WOODS = {"oak", "birch", "spruce", "jungle", "acacia", "dark_oak", "pale_oak", "cherry", "poplar"};

    static void sky(ServerLevel world, PrintWriter out, int time, String weather) throws Exception {
        var server = world.getServer();
        var source = server.createCommandSourceStack();
        server.getCommands().performPrefixedCommand(source, "weather " + weather);
        for (int i = 0; i < 110; i++) world.tick(() -> true);
        server.getCommands().performPrefixedCommand(source, "time set " + time);
        settleLight(world, 15);
        out.printf("sky %d %s %d%n", time, weather, world.getSkyDarken());
        for (String wood : WOODS) rolls(world, out, wood + "_sapling", "dirt", "air");
        rolls(world, out, "mangrove_propagule[age=4]", "clay", "air");
        rolls(world, out, "mangrove_propagule[hanging=true]", "air", "mangrove_leaves");
        rolls(world, out, "azalea", "dirt", "air");
        rolls(world, out, "flowering_azalea", "dirt", "air");
        rolls(world, out, "brown_mushroom", "dirt", "air");
        rolls(world, out, "red_mushroom", "dirt", "air");
        rolls(world, out, "crimson_fungus", "crimson_nylium", "air");
        rolls(world, out, "warped_fungus", "warped_nylium", "air");
        spread(world, out, "brown_mushroom", "dirt", 0);
        // Controls that grow in full skylight even at midnight.
        for (String name : new String[]{"wheat", "sweet_berry_bush", "bamboo_sapling"}) {
            var plant = state(name);
            var soil = state(name.equals("wheat") ? "farmland[moisture=7]" : "dirt");
            reset(world, P.below(), soil);
            int changes = 0;
            for (int i = 0; i < N; i++) {
                reset(world, P, plant);
                reset(world, P.above(), Blocks.AIR.defaultBlockState());
                plant.randomTick(world, P, world.getRandom());
                if (world.getBlockState(P) != plant) changes++;
            }
            out.printf("control %d %d %d %d%n", Block.getId(plant), Block.getId(soil), N, changes);
        }
        reset(world, P, Blocks.AIR.defaultBlockState());
        reset(world, P.above(), Blocks.AIR.defaultBlockState());
    }

    static void trees(ServerLevel world, PrintWriter out) throws Exception {
        settleLight(world, 15);
        spread(world, out, "brown_mushroom", "dirt", 0);
        spread(world, out, "red_mushroom", "podzol", 0);
        spread(world, out, "brown_mushroom", "mycelium", 3);
        spread(world, out, "brown_mushroom", "mycelium", 4);
        // A uniformly lit floor distinguishes the light check on spread
        // from the support check on an existing mushroom.
        var ceiling = BlockPos.betweenClosed(P.offset(-12,2,-12), P.offset(12,2,12));
        for (int light : new int[]{12, 13}) {
            var lamp = state("light[level=" + (light + 2) + "]");
            for (var p : ceiling) {
                reset(world, p.above(), Blocks.STONE.defaultBlockState());
                reset(world, p.immutable(), lamp);
            }
            for (int step = 0; step < 100; step++) {
                settleLight(world, light);
                boolean ready = true;
                for (var p : BlockPos.betweenClosed(P.offset(-5,0,-5), P.offset(5,0,5))) {
                    int actual = world.getMaxLocalRawBrightness(p, 0);
                    if (actual != light) {
                        if (step == 99) throw new IllegalStateException("Expected " + light + " at " + p + ", got " + actual);
                        ready = false;
                        break;
                    }
                }
                if (ready) break;
            }
            spread(world, out, "brown_mushroom", "stone", 0);
        }
        for (var p : ceiling) {
            reset(world, p.above(), Blocks.AIR.defaultBlockState());
            reset(world, p, Blocks.AIR.defaultBlockState());
        }
        settleLight(world, 15);
        for (String wood : WOODS) rolls(world, out, wood + "_sapling", "grass_block", "air");
        for (String soil : new String[]{"stone", "farmland", "clay", "moss_block", "dirt"}) {
            rolls(world, out, "oak_sapling", soil, "air");
            rolls(world, out, "mangrove_propagule[age=4]", soil, "air");
            rolls(world, out, "azalea", soil, "air");
        }
        rolls(world, out, "azalea", "clay", "stone");
        rolls(world, out, "azalea", "clay", "oak_leaves");
        rolls(world, out, "azalea", "clay", "lava");
        rolls(world, out, "flowering_azalea", "clay", "stone");
        rolls(world, out, "azalea", "clay", "short_grass");
        rolls(world, out, "azalea", "clay", "water");
        for (int i = 0; i <= 4; i++)
            rolls(world, out, "mangrove_propagule[hanging=true,age=" + i + "]", "air", "mangrove_leaves");
        rolls(world, out, "mangrove_leaves[persistent=true]", "air", "air");
        rolls(world, out, "mangrove_leaves[persistent=true]", "water", "air");
        for (String soil : new String[]{"dirt", "stone", "podzol", "crimson_nylium", "warped_nylium"}) {
            rolls(world, out, "red_mushroom", soil, "air");
            rolls(world, out, "brown_mushroom", soil, "air");
            rolls(world, out, "warped_fungus", soil, "air");
            rolls(world, out, "crimson_fungus", soil, "air");
        }
        for (var p : BlockPos.betweenClosed(P.offset(-3,-2,-3), P.offset(3,3,3))) {
            boolean wall = Math.abs(p.getX() - 8) == 3 || Math.abs(p.getZ() - 8) == 3
                || p.getY() == 78 || p.getY() == 83;
            reset(world, p, wall ? Blocks.STONE.defaultBlockState() : Blocks.AIR.defaultBlockState());
        }
        for (int light : new int[]{0, 8, 9, 10, 12, 13}) {
            reset(world, P.east(2), state("light[level=" + (light + 2) + "]"));
            settleLight(world, light);
            rolls(world, out, "oak_sapling", "dirt", "air");
            rolls(world, out, "mangrove_propagule[age=4]", "clay", "air");
            rolls(world, out, "brown_mushroom", "stone", "air");
        }
        for (var p : BlockPos.betweenClosed(P.offset(-3,-2,-3), P.offset(3,3,3))) reset(world, p, Blocks.AIR.defaultBlockState());
        settleLight(world, 15);
        shape(world, out, "mangrove_propagule[age=4,stage=1]", "dirt", "detector", 0);
        shape(world, out, "oak_sapling", "dirt", "detector", 0);
        shape(world, out, "oak_sapling[stage=1]", "dirt", "powered", 0);
        shape(world, out, "red_mushroom", "podzol", "detector", 0);
        shape(world, out, "crimson_fungus", "crimson_nylium", "detector", 0);
        settleLight(world, 15);
        for (String wood : WOODS) {
            String plant = wood + "_sapling[stage=1]";
            for (int seed = 0; seed < 8; seed++) shape(world, out, plant, "grass_block", "single", seed);
            shape(world, out, plant, "dirt", "blocked", 42);
            if (wood.equals("spruce") || wood.equals("jungle") || wood.endsWith("oak")) {
                for (int corner = 0; corner < 4; corner++) shape(world, out, plant, "grass_block", "square" + corner, corner);
                shape(world, out, plant, "dirt", "square3blocked", 42);
                shape(world, out, plant, "dirt", "crowd", 7);
            }
        }
        for (String plant : new String[]{"azalea", "flowering_azalea", "mangrove_propagule[age=4,stage=1]",
                "red_mushroom", "brown_mushroom", "crimson_fungus", "warped_fungus"}) {
            String ground = plant.endsWith("_fungus") ? plant.replace("fungus", "nylium")
                : plant.endsWith("_mushroom") ? "podzol" : "dirt";
            for (int seed = 0; seed < 8; seed++) shape(world, out, plant, ground, "single", seed);
            shape(world, out, plant, ground, "blocked", 42);
        }
        shape(world, out, "mangrove_propagule[age=4,stage=1,waterlogged=true]", "clay", "single", 42);
        shape(world, out, "mangrove_propagule[hanging=true,age=1]", "air", "hanging", 42);
        shape(world, out, "mangrove_leaves[persistent=true]", "air", "single", 42);
        shape(world, out, "red_mushroom", "stone", "single", 42);
        shape(world, out, "oak_sapling[stage=1]", "farmland", "single", 42);
        for (int seed : new int[]{73, 74, 46, 90, 200}) shape(world, out, "mangrove_propagule[age=4,stage=1]", "dirt", "single", seed);
        shape(world, out, "dark_oak_sapling[stage=1]", "dirt", "fork", 7);
        shape(world, out, "oak_sapling[stage=1]", "dirt", "distant", 35);
        shape(world, out, "mangrove_propagule[age=4,stage=1,waterlogged=true]", "clay", "blocked", 42);
        shape(world, out, "oak_sapling[stage=1]", "dirt", "wet", 42);
        shape(world, out, "azalea", "clay", "wet", 42);
        for (String plant : new String[]{"red_mushroom", "brown_mushroom"})
            shape(world, out, plant, "mycelium", "side", 42);
        for (String plant : new String[]{"oak", "birch", "cherry"})
            for (int seed : new int[]{1, 7, 35, 42})
                shape(world, out, plant + "_sapling[stage=1]", "dirt", "flower", seed);
        sky(world, out, 18000, "clear");
        sky(world, out, 6000, "thunder");
        sky(world, out, 12500, "thunder");
    }

    static final StringBuilder effects = new StringBuilder();

    // Observe packets from the same place as the player standing on the leaf.
    static void record(net.minecraft.network.protocol.Packet<?> packet) {
        if (packet instanceof net.minecraft.network.protocol.game.ClientboundSoundPacket sound) {
            String key = BuiltInRegistries.SOUND_EVENT.getKey(sound.getSound().value()).toString();
            if (key.contains("dripleaf") || key.contains("eyeblossom")) effects.append(",").append(key);
        } else if (packet instanceof net.minecraft.network.protocol.game.ClientboundBlockEventPacket event
                && event.getPos().equals(P)) {
            effects.append(",event:").append(event.getB0()).append(":").append(event.getB1());
        }
    }

    static void tilt(ServerLevel world, PrintWriter out, ServerPlayer player, int power, boolean arrow) throws Exception {
        var leaf = state("big_dripleaf");
        reset(world, P.below(), state("clay"));
        reset(world, P, leaf);
        player.setPos(8.5, 80.9375, 8.5);
        player.setOnGround(true);
        out.printf("tilt %d %b", power, arrow);
        for (int t = 0; t <= 125; t++) {
            effects.setLength(0);
            if (t > 0) world.tick(() -> true);
            if (t == power) world.setBlockAndUpdate(P.east(), Blocks.REDSTONE_BLOCK.defaultBlockState());
            if (t == 0) {
                if (arrow) leaf.onProjectileHit(world, leaf, hit(P), EntityTypes.ARROW.create(world, EntitySpawnReason.COMMAND));
                else leaf.entityInside(world, P, player, net.minecraft.world.entity.InsideBlockEffectApplier.NOOP, true);
            }
            var now = world.getBlockState(P);
            if (t == 0 || leaf != now || !effects.isEmpty()) out.printf(" %d,%d%s", t, Block.getId(now), effects);
            leaf = now;
        }
        out.println();
        reset(world, P.east(), state("air"));
        reset(world, P, state("air"));
        reset(world, P.below(), state("air"));
    }

    static void neighbours(ServerLevel world, PrintWriter out, String name, int seed) throws Exception {
        var plant = state(name);
        var nearby = BlockPos.betweenClosed(P.offset(-4,0,-4), P.offset(4,0,4));
        for (var pos : nearby) {
            reset(world, pos.below(), Blocks.DIRT.defaultBlockState());
            reset(world, pos, plant);
        }
        for (int y : new int[]{-4,-3,-2,2,3,4}) {
            var at = P.offset(y, y, 1);
            reset(world, at.below(), Blocks.DIRT.defaultBlockState());
            reset(world, at, plant);
        }
        world.getRandom().setSeed(seed);
        plant.randomTick(world, P, new WorldgenRandom(new XoroshiroRandomSource(seed)));
        var ticks = (net.minecraft.world.ticks.LevelChunkTicks<?>) world.getChunk(0, 0).getBlockTicks();
        out.printf("chain %d %d", Block.getId(plant), seed);
        ticks.getAll().filter(t -> t.type() == plant.getBlock())
            .sorted(java.util.Comparator.comparingLong(net.minecraft.world.ticks.ScheduledTick::subTickOrder))
            .forEach(t -> out.printf(" %d,%d,%d,%d", t.pos().getX() - P.getX(), t.pos().getY() - P.getY(),
                t.pos().getZ() - P.getZ(), t.triggerTick() - world.getGameTime()));
        out.println();
        for (var pos : nearby) {
            reset(world, pos, Blocks.AIR.defaultBlockState());
            reset(world, pos.below(), Blocks.AIR.defaultBlockState());
        }
        for (int y : new int[]{-4,-3,-2,2,3,4}) {
            var at = P.offset(y, y, 1);
            reset(world, at, Blocks.AIR.defaultBlockState());
            reset(world, at.below(), Blocks.AIR.defaultBlockState());
        }
        world.getBlockTicks().clearArea(new net.minecraft.world.level.levelgen.structure.BoundingBox(0, 70, 0, 15, 90, 15));
    }

    static void bloom(ServerLevel world, PrintWriter out, int time, String name, boolean scheduled) throws Exception {
        var server = world.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "time set " + time);
        var flower = state(name);
        reset(world, P.below(), state("grass_block"));
        reset(world, P, flower);
        effects.setLength(0);
        if (scheduled) flower.tick(world, P, world.getRandom());
        else if (flower.isRandomlyTicking()) flower.randomTick(world, P, world.getRandom());
        out.printf("bloom %d %b %d %d%s%n", time, scheduled, Block.getId(flower), Block.getId(world.getBlockState(P)), effects);
        reset(world, P, state("air"));
        reset(world, P.below(), state("air"));
    }

    // Compare every state after a single random tick. Unlisted seeds left the plot unchanged.
    static void trials(ServerLevel world, PrintWriter out, Map<BlockPos, BlockState> cells, int n) {
        cells.forEach((pos, block) -> reset(world, pos, block));
        var plant = cells.get(P);
        out.printf("trial %d %d %d %b", n, world.getMaxLocalRawBrightness(P.above(), 0),
            world.getSkyDarken(), world.getGameRules().get(GameRules.SPREAD_VINES));
        cells.forEach((p, block) -> cell(out, p, block));
        out.print(" |");
        var air = Blocks.AIR.defaultBlockState();
        var area = plant.is(Blocks.POINTED_DRIPSTONE)
            ? BlockPos.betweenClosed(P.below(20), P)
            : BlockPos.betweenClosed(P.offset(-1,-3,-1), P.offset(1,1,1));
        for (int seed = 0; seed < n; seed++) {
            if (plant.isRandomlyTicking()) plant.randomTick(world, P, new WorldgenRandom(new XoroshiroRandomSource(seed)));
            for (var p : area) {
                var before = cells.getOrDefault(p, air);
                var after = world.getBlockState(p);
                if (after != before) {
                    out.print(" " + seed);
                    cell(out, p, after);
                    reset(world, p, before);
                }
            }
        }
        out.println();
        cells.keySet().forEach(p -> reset(world, p, air));
    }

    static void patches(ServerLevel world, PrintWriter out) throws Exception {
        var server = world.getServer();
        for (int time : new int[]{6000, 18000}) {
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "time set " + time);
            settleLight(world, 15);
            for (String name : new String[]{"grass_block", "mycelium"}) {
                var cells = new LinkedHashMap<BlockPos, BlockState>();
                cells.put(P, state(name));
                for (var p : BlockPos.betweenClosed(P.offset(-1,0,-1), P.offset(1,0,1)))
                    if (!p.equals(P)) cells.put(p.immutable(), state("dirt"));
                trials(world, out, cells, 512);
                cells.put(P.east().above(), state("snow"));
                cells.put(P.north().west().above(), state("powder_snow"));
                cells.put(P.south().west().above(), state("snow_block"));
                cells.put(P.west().above(), state("water[level=2]"));
                cells.put(P.south().above(), state("water"));
                cells.put(P.north().above(), state("stone"));
                cells.remove(P.north().east());
                cells.put(P.north().east().below(3), state("dirt"));
                cells.put(P.south().east().above(), state("dirt"));
                trials(world, out, cells, 512);
            }
        }
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "time set 6000");
        settleLight(world, 15);
        for (String name : new String[]{"grass_block", "mycelium", "warped_nylium", "crimson_nylium"}) {
            for (String cover : new String[]{"air", "stone", "glass", "snow", "snow[layers=2]", "water",
                    "water[level=3]", "lava", "oak_slab", "oak_slab[type=top]", "oak_leaves", "ice"}) {
                trials(world, out, Map.of(P, state(name), P.above(), state(cover)), 8);
            }
        }
        var roof = BlockPos.betweenClosed(P.offset(-15,3,-15), P.offset(15,3,15));
        for (var p : roof) reset(world, p, state("stone"));
        for (int light : new int[]{0, 8, 9}) {
            reset(world, P.above(2), state("light[level=" + (light + 1) + "]"));
            settleLight(world, Math.max(0, light - 1));
            for (String name : new String[]{"grass_block", "mycelium", "crimson_nylium"})
                trials(world, out, Map.of(P, state(name), P.east(), state("dirt")), 256);
        }
        for (var p : roof) reset(world, p, Blocks.AIR.defaultBlockState());
        reset(world, P.above(2), state("air"));
    }

    static void vines(ServerLevel world, PrintWriter out) throws Exception {
        var stone = state("stone");
        var vine = state("vine[north=true]");
        for (boolean allow : new boolean[]{false, true}) {
            world.getGameRules().set(GameRules.SPREAD_VINES, allow, world.getServer());
            trials(world, out, Map.of(P, vine, P.north(), stone), N);
            trials(world, out, Map.of(P, state("twisting_vines"), P.below(), stone), LARGE_SAMPLE);
            trials(world, out, Map.of(P, state("weeping_vines"), P.above(), stone), LARGE_SAMPLE);
            trials(world, out, Map.of(P, state("cave_vines"), P.above(), stone), LARGE_SAMPLE);
            trials(world, out, Map.of(P, state("weeping_vines[age=25]"), P.above(), stone), 128);
        }
        trials(world, out, Map.of(P, vine, P.north(), stone, P.north().above(), stone,
            P.north().east(), stone, P.north().west(), stone, P.south(), stone), N);
        trials(world, out, Map.of(P, vine, P.north(), stone, P.above(), stone,
            P.east().above(), stone, P.west().above(), stone, P.east().north(), state("glass")), N);
        trials(world, out, Map.of(P, vine, P.north(), stone, P.south().above(), stone), N);
        trials(world, out, Map.of(P, vine, P.north(), stone, P.below(), state("vine[south=true]"),
            P.below().south(), stone), N);
        var cross = new LinkedHashMap<BlockPos, BlockState>();
        cross.put(P, state("vine[north=true,east=true,west=true,south=true]"));
        for (var d : Direction.Plane.HORIZONTAL) {
            cross.put(P.relative(d), stone);
            cross.put(P.relative(d).above(), stone);
        }
        trials(world, out, cross, N);
        for (int i = 1; i <= 4; i++) cross.put(P.east(i).south(2), vine);
        trials(world, out, cross, N);
    }

    // Bushes and tall dry grass pick a vacant neighbour using the level's random source.
    static void shrubs(ServerLevel world, PrintWriter out, String name, int walls) throws Exception {
        var plant = state(name);
        var target = (BonemealableBlock)plant.getBlock();
        var source = BonemealSource.INTERACTION;
        var sides = new BlockPos[]{P.north(), P.east(), P.south(), P.west()};
        var air = Blocks.AIR.defaultBlockState();
        boolean dry = plant.is(Blocks.TALL_DRY_GRASS);
        var soil = dry ? state("sand") : state("dirt");
        var child = dry ? state("short_dry_grass") : plant;
        reset(world, P.below(), soil);
        reset(world, P, plant);
        for (int i = 0; i < 4; i++) {
            reset(world, sides[i].below(), soil);
            if (i < walls) reset(world, sides[i], Blocks.STONE.defaultBlockState());
        }
        var count = new int[4];
        int used = 0;
        for (int i = 0; i < N; i++) {
            if (!target.isValidBonemealTarget(world, P, plant, source)) continue;
            used++;
            target.performBonemeal(world, world.getRandom(), P, plant, source);
            for (int k = 0; k < 4; k++) {
                if (world.getBlockState(sides[k]) == child) {
                    count[k]++;
                    reset(world, sides[k], air);
                }
            }
        }
        out.printf("shrub %d %d %d %d %d %d", Block.getId(plant), Block.getId(soil), Block.getId(child), walls, N, used);
        for (int c : count) out.print(" " + c);
        out.println();
        for (var at : sides) {
            reset(world, at, air);
            reset(world, at.below(), air);
        }
        reset(world, P, air);
        reset(world, P.below(), air);
    }

    static void wallPlants(ServerLevel world, PrintWriter out) throws Exception {
        var stone = state("stone");
        var wall = Map.of(P.east(), stone, P.east().above(), stone);
        String carpet = "pale_moss_carpet[east=low]";
        shape(world, out, carpet, "dirt", "ledge", 0, Map.of(P.east(), stone));
        shape(world, out, carpet, "dirt", "wall", 0, wall);
        shape(world, out, carpet, "dirt", "covered", 0, wall);
        shape(world, out, carpet, "dirt", "wet", 0, wall);
        var corner = new LinkedHashMap<>(wall);
        corner.put(P.north(), stone);
        corner.put(P.north().above(), stone);
        shape(world, out, "pale_moss_carpet[east=low,north=low]", "dirt", "corner", 0, corner);
        corner.put(P.above(), state("pale_moss_carpet[bottom=false,north=low]"));
        shape(world, out, "pale_moss_carpet[east=low,north=tall]", "dirt", "partial", 0, corner);
        corner.put(P.above(), state("pale_moss_carpet[bottom=false,north=low,east=low]"));
        shape(world, out, "pale_moss_carpet[east=tall,north=tall]", "dirt", "complete", 0, corner);
        shape(world, out, "pale_moss_carpet[bottom=false,east=low]", "air", "carpet_top", 0,
            Map.of(P.below(2), stone, P.below(), state("pale_moss_carpet[east=tall]"),
                P.below().east(), stone, P.east(), stone, P.above().east(), stone));

        shape(world, out, "short_dry_grass", "sand", "single", 0);
        shape(world, out, "short_dry_grass", "sand", "covered", 0);
        shape(world, out, "short_dry_grass", "dirt", "detector", 0);
        for (String next : new String[]{"air", "short_dry_grass", "water"}) {
            shape(world, out, "tall_dry_grass", "stone", "sand_edge", 0,
                Map.of(P.below(), state("sand"), P.east().below(), state("sand"), P.east(), state(next)));
        }
        for (int age : new int[]{0, 1}) {
            shape(world, out, "shelf_mushroom[facing=north,age=" + age + "]", "air", "detector", 0,
                Map.of(P.south(), state("oak_log")));
            shape(world, out, "shelf_mushroom[facing=west,age=" + age + "]", "dirt", "log", 0,
                Map.of(P.east(), state("oak_log"), P.east().above(), state("oak_log")));
        }

        String lichen = "glow_lichen[north=true]";
        var ridge = Map.of(P.north(), stone);
        for (int seed = 0; seed < 8; seed++) {
            shape(world, out, lichen, "air", "ridge", seed, ridge);
            shape(world, out, lichen, "air", "corner", seed, Map.of(P.north(), stone, P.east(), stone));
            shape(world, out, "glow_lichen[down=true]", "stone", "floor", seed);
            shape(world, out, "glow_lichen[north=true,down=true]", "air", "faces", seed,
                Map.of(P.north(), stone, P.below(), stone));
        }
        // Fill three neighbours, leaving only the eastern face to spread to.
        var sheet = new LinkedHashMap<>(ridge);
        for (var p : new BlockPos[]{P.above(), P.below(), P.west(), P.east()}) {
            sheet.put(p.north(), stone);
            sheet.put(p, state(lichen));
        }
        sheet.put(P.east().south(), stone);
        for (String next : new String[]{lichen, "air", "water", "water[level=2]", "glow_lichen[south=true]"}) {
            sheet.put(P.east(), state(next));
            shape(world, out, lichen, "air", "sheet", 0, sheet);
        }
    }

    static boolean surfaceMode;
    static void surface(ServerLevel world, PrintWriter out, ServerPlayer player) throws Exception {
        surfaceMode = true;
        for (var dim : world.getServer().getAllLevels()) {
            if (dim == world) continue;
            dim.getChunk(0, 0);
            for (String name : new String[]{"closed_eyeblossom", "open_eyeblossom"}) {
                var plant = state(name);
                reset(dim, P.below(), state("dirt"));
                reset(dim, P, plant);
                plant.randomTick(dim, P, dim.getRandom());
                if (dim.getBlockState(P) != plant) throw new IllegalStateException("Changed in " + dim.dimension());
            }
        }
        var players = world.getServer().getPlayerList().getPlayers();
        players.add(player);
        for (int power : new int[]{-1, 0, 5, 15, 25}) tilt(world, out, player, power, false);
        tilt(world, out, player, -1, true);
        tilt(world, out, player, 0, true);
        for (int time : new int[]{6000, 12599, 12600, 18000, 23400, 23401}) {
            for (String name : new String[]{"closed_eyeblossom", "open_eyeblossom", "potted_closed_eyeblossom", "potted_open_eyeblossom"}) {
                bloom(world, out, time, name, false);
                if (!name.startsWith("potted")) bloom(world, out, time, name, true);
            }
        }
        players.remove(player);
        out.println("biome " + world.getBiome(P).unwrapKey().orElseThrow().identifier());
        for (int i = 0; i < 256; i++) neighbours(world, out, "open_eyeblossom", i);
        neighbours(world, out, "potted_open_eyeblossom", 0);
        out.flush();
        patches(world, out);
        vines(world, out);
        for (String name : new String[]{"bush", "firefly_bush", "red_shrub", "tall_dry_grass"}) {
            for (int walls : new int[]{0, 2, 4}) shrubs(world, out, name, walls);
        }
        wallPlants(world, out);
        for (int seed = 0; seed < 8; seed++) {
            for (String name : new String[]{"grass_block", "crimson_nylium", "warped_nylium", "moss_block", "pale_moss_block"})
                shape(world, out, name, name.endsWith("moss_block") ? "stone" : name, "surface", seed);
            shape(world, out, "small_dripleaf[facing=east]", "clay", "pair", seed);
            shape(world, out, "twisting_vines", "netherrack", "single", seed);
            shape(world, out, "weeping_vines", "air", "ceiling", seed);
        }
        for (String name : new String[]{"grass_block", "mycelium", "warped_nylium", "crimson_nylium", "pale_moss_block",
                "moss_block", "short_grass", "fern", "big_dripleaf", "rooted_dirt", "pink_petals", "wildflowers",
                "pink_petals[flower_amount=4]", "red_tulip", "torchflower", "poppy", "dandelion", "closed_eyeblossom",
                "golden_dandelion", "pale_moss_carpet", "vine[north=true]", "hanging_roots", "pale_hanging_moss"}) {
            for (String layout : new String[]{"single", "covered"}) shape(world, out, name, "dirt", layout, 42);
        }
        for (String flower : new String[]{"sunflower", "lilac", "peony", "rose_bush", "tall_grass", "pitcher_plant"})
            shape(world, out, flower, "dirt", "pair", 42);
        shape(world, out, "rooted_dirt", "air", "single", 42);
        shape(world, out, "rooted_dirt", "water", "single", 42);
        shape(world, out, "netherrack", "stone", "nylium", 42);
        shape(world, out, "warped_nylium", "stone", "thin", 42);
        shape(world, out, "pale_hanging_moss", "air", "ceiling", 42);
        shape(world, out, "big_dripleaf", "clay", "thin", 42);
        shape(world, out, "small_dripleaf[waterlogged=true]", "clay", "pairwet", 1);
        shape(world, out, "small_dripleaf", "clay", "pairblocked", 1);
        shape(world, out, "big_dripleaf[facing=east]", "clay", "wet", 42);
        shape(world, out, "big_dripleaf_stem[facing=east]", "clay", "stem", 42);
        shape(world, out, "grass_block", "dirt", "thin", 0);
        shape(world, out, "short_grass", "stone", "single", 0);
        shape(world, out, "short_grass", "dirt", "thin", 0);
        shape(world, out, "big_dripleaf", "clay", "flowing", 0);
        shape(world, out, "big_dripleaf[tilt=full]", "clay", "single", 0);
        shape(world, out, "small_dripleaf[half=upper]", "clay", "upper", 1);
        shape(world, out, "twisting_vines[age=25]", "netherrack", "single", 0);
        shape(world, out, "twisting_vines_plant", "netherrack", "twist", 0);
        shape(world, out, "weeping_vines_plant", "air", "weep", 0);
        shape(world, out, "netherrack", "stone", "nyliumboth", 0);
        shape(world, out, "netherrack", "stone", "nyliumboth", 1);
        for (String biome : new String[]{"plains", "birch_forest", "flower_forest", "meadow", "cherry_grove", "pale_garden", "the_void"}) {
            var server = world.getServer();
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "fillbiome -8 72 -8 23 87 23 " + biome);
            out.println("biome " + world.getBiome(P).unwrapKey().orElseThrow().identifier());
            for (int seed = 0; seed < 8; seed++) shape(world, out, "grass_block", "grass_block", "surface", seed);
        }
        // A row of logs gives several carpets in one patch a second block to climb.
        var logs = new LinkedHashMap<BlockPos, BlockState>();
        for (int z = -4; z <= 4; z++) {
            for (int y = 1; y <= 2; y++) logs.put(P.offset(2, y, z), state("oak_log"));
        }
        for (int seed = 0; seed < 8; seed++) {
            world.getRandom().setSeed(43);
            shape(world, out, "pale_moss_block", "stone", "surface", seed, logs);
        }
    }

    static void natural(ServerLevel world, PrintWriter out, ServerPlayer player) throws Exception {
        var air = state("air");
        var stone = state("stone");
        var water = state("water");
        reset(world, P.below(), stone);
        for (var fluid : new BlockState[]{air, water, state("water[level=2]"), state("water[level=8]")}) {
            reset(world, P, fluid);
            for (int n = 1; n <= 4; n++) {
                var item = new ItemStack(Items.SEA_PICKLE);
                player.setItemInHand(HAND, item);
                player.gameMode.useItemOn(player, world, item, HAND, hit(n == 1 ? P.below() : P));
                var pickle = world.getBlockState(P);
                out.printf("pickle %d %d %d %d%n", Block.getId(fluid), n, Block.getId(pickle), pickle.getLightEmission());
            }
        }
        reset(world, P, air);
        reset(world, P.below(), air);

        // Keep the dark control inside the forced chunk, with space to branch.
        var room = BlockPos.betweenClosed(P.offset(-3,-4,-3), P.offset(3,4,3));
        for (var p : room) {
            if (Math.abs(p.getX() - P.getX()) == 3 || Math.abs(p.getY() - P.getY()) == 4
                    || Math.abs(p.getZ() - P.getZ()) == 3) reset(world, p, stone);
        }
        settleLight(world, 0);
        trials(world, out, Map.of(P, state("chorus_flower"), P.below(), state("end_stone")), 128);
        for (var p : room) reset(world, p, air);
        settleLight(world, 15);
        for (String name : new String[]{"tube_coral", "fire_coral_fan", "horn_coral_wall_fan[facing=east]", "brain_coral_block"}) {
            var dry = state(name);
            if (dry.hasProperty(BlockStateProperties.WATERLOGGED))
                dry = dry.setValue(BlockStateProperties.WATERLOGGED, false);
            for (var near : new BlockState[]{air, water, state("water[level=4]"), state("seagrass")})
                coral(world, out, player, dry, near);
            if (dry.hasProperty(BlockStateProperties.WATERLOGGED)) coral(world, out, player, state(name), air);
        }
        for (String biome : new String[]{"plains", "warm_ocean"}) {
            var server = world.getServer();
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "fillbiome -8 72 -8 23 87 23 " + biome);
            out.println("biome " + world.getBiome(P).unwrapKey().orElseThrow().identifier());
            for (int seed = 0; seed < 8; seed++) {
                pool(world, out, player, seed, "sand", "water", "water", Direction.UP);
                pool(world, out, player, seed, "sand", "water", "water", Direction.EAST);
                pool(world, out, player, seed, "tube_coral_block", "sea_pickle", "water", Direction.UP);
            }
        }
        for (int seed = 0; seed < 16; seed++)
            pool(world, out, player, seed, "bubble_coral_block", "sea_pickle", "water", Direction.UP);
        for (String above : new String[]{"air", "water", "water[level=2]", "stone"})
            pool(world, out, player, 42, "sand", "seagrass", above, Direction.UP);
        pool(world, out, player, 42, "sand", "sea_pickle", "water", Direction.UP);
        pool(world, out, player, 42, "fire_coral_block", "sea_pickle[waterlogged=false]", "air", Direction.UP);
        pool(world, out, player, 42, "horn_coral_block", "sea_pickle[pickles=4]", "water", Direction.UP);
        pool(world, out, player, 42, "dead_brain_coral_block", "sea_pickle", "water", Direction.UP);
        pool(world, out, player, 42, "magma_block", "water", "water", Direction.UP);
        pool(world, out, player, 42, "oak_slab", "water", "water", Direction.UP);
        for (String depth : new String[]{"water[level=3]", "water[level=8]"})
            pool(world, out, player, 42, "sand", depth, "water", Direction.UP);
        pool(world, out, player, 42, "end_stone", "chorus_flower", "air", Direction.UP);
        out.flush();

        for (String name : new String[]{"air", "water", "water[level=1]", "water[level=8]", "stone",
                "small_amethyst_bud", "medium_amethyst_bud[waterlogged=true]", "large_amethyst_bud", "amethyst_cluster"}) {
            var cells = new LinkedHashMap<BlockPos, BlockState>();
            cells.put(P, state("budding_amethyst"));
            var target = state(name);
            for (var face : Direction.values()) {
                var next = target.hasProperty(BlockStateProperties.FACING)
                    ? target.setValue(BlockStateProperties.FACING, face == Direction.WEST ? Direction.UP : face) : target;
                cells.put(P.relative(face), next);
            }
            trials(world, out, cells, N);
        }
        for (String source : new String[]{"water", "water[level=1]", "lava", "oak_slab[waterlogged=true]", "air"})
            spikes(world, out, source, "dripstone_block", "air", 1, 4);
        spikes(world, out, "water", "stone", "air", 1, 4);
        for (String gap : new String[]{"water", "pointed_dripstone", "pointed_dripstone[waterlogged=true]", "short_grass", "stone"})
            spikes(world, out, "water", "dripstone_block", gap, 1, 1);
        var down = state("pointed_dripstone[vertical_direction=down]");
        for (String floor : new String[]{"pointed_dripstone", "pointed_dripstone[waterlogged=true]", "water",
                "oak_slab[type=top]", "oak_slab[type=top,waterlogged=true]", "stone", "short_grass"}) {
            trials(world, out, Map.of(P.above(2), water, P.above(), state("dripstone_block"), P, down,
                P.below(3), state(floor), P.below(4), stone), N);
        }
        trials(world, out, Map.of(P.above(2), water, P.above(), state("dripstone_block"),
            P, down.setValue(BlockStateProperties.WATERLOGGED, true), P.below(3), stone), N);
        for (int length : new int[]{2, 6, 7, 8, 9})
            spikes(world, out, "water", "dripstone_block", "air", length, 2);
        for (int gap : new int[]{1, 9, 10, 11, 12})
            spikes(world, out, "water", "dripstone_block", "air", 1, gap);
        out.flush();

        var end = world.getServer().getLevel(net.minecraft.world.level.Level.END);
        end.getChunk(0, 0);
        for (int seed = 0; seed < 16; seed++) chorus(end, out, seed);
        for (int length = 0; length <= 6; length++) {
            for (int age : new int[]{0, 3, 4, 5}) {
                var cells = new LinkedHashMap<BlockPos, BlockState>();
                cells.put(P, state("chorus_flower[age=" + age + "]"));
                for (int i = 1; i <= length; i++) cells.put(P.below(i), state("chorus_plant[up=true,down=true]"));
                cells.put(P.below(length + 1), state("end_stone"));
                trials(end, out, cells, 128);
                cells.remove(P.below(length + 1));
                trials(end, out, cells, 128);
            }
        }
        for (var obstacle : new BlockPos[]{P.above(), P.above(2), P.above().east(), P.east(), P.below()}) {
            var cells = new LinkedHashMap<BlockPos, BlockState>();
            cells.put(P, state("chorus_flower"));
            cells.put(P.below(), state("end_stone"));
            cells.put(obstacle, stone);
            trials(end, out, cells, 128);
        }
    }

    // Give each new flower one tick in breadth-first order. A blocked
    // flower that stays in place cannot advance on an unchanged plot.
    static void chorus(ServerLevel world, PrintWriter out, int seed) throws Exception {
        reset(world, P.below(), state("end_stone"));
        reset(world, P, state("chorus_flower"));
        var queue = new ArrayDeque<BlockPos>();
        queue.add(P);
        int tick = 0;
        while (!queue.isEmpty()) {
            var pos = queue.remove();
            var flower = world.getBlockState(pos);
            if (!flower.is(Blocks.CHORUS_FLOWER) || !flower.isRandomlyTicking()) continue;
            var random = new WorldgenRandom(new XoroshiroRandomSource(seed + 16L * tick++));
            flower.randomTick(world, pos, random);
            if (!world.getBlockState(pos).is(Blocks.CHORUS_PLANT)) continue;
            for (var face : Direction.values()) {
                var next = pos.relative(face);
                if (world.getBlockState(next).is(Blocks.CHORUS_FLOWER)) queue.add(next);
            }
        }
        out.print("chorus " + seed);
        var air = state("air");
        for (var p : BlockPos.betweenClosed(P.offset(-5,0,-5), P.offset(5,32,5))) {
            var block = world.getBlockState(p);
            if (block.isAir()) continue;
            cell(out, p, block);
            reset(world, p, air);
        }
        out.println();
        reset(world, P.below(), air);
    }

    static void spikes(ServerLevel world, PrintWriter out, String source, String base,
                       String first, int length, int gap) throws Exception {
        var cells = new LinkedHashMap<BlockPos, BlockState>();
        cells.put(P.above(2), state(source));
        cells.put(P.above(), state(base));
        for (int i = 0; i < length; i++) {
            String thickness = i == length - 1 ? "tip" : i == length - 2 ? "frustum" : i == 0 ? "base" : "middle";
            cells.put(P.below(i), state("pointed_dripstone[vertical_direction=down,thickness=" + thickness + "]"));
        }
        cells.put(P.below(length), state(first));
        cells.put(P.below(length + gap), state("stone"));
        trials(world, out, cells, N);
    }

    static void coral(ServerLevel world, PrintWriter out, ServerPlayer player, BlockState coral, BlockState near) throws Exception {
        var air = state("air");
        var ticks = (net.minecraft.world.ticks.LevelChunkTicks<?>) world.getChunk(0, 0).getBlockTicks();
        var area = net.minecraft.world.level.levelgen.structure.BoundingBox.fromCorners(P, P);
        reset(world, P.below(), state("stone"));
        reset(world, P.west(), state("stone"));
        reset(world, P.south().below(), state("stone"));
        reset(world, P.south(), near);
        var delays = new java.util.LongSummaryStatistics();
        boolean placed = false;
        boolean drain = coral.hasProperty(BlockStateProperties.WATERLOGGED)
            && !coral.getValue(BlockStateProperties.WATERLOGGED);
        var initial = drain ? coral.setValue(BlockStateProperties.WATERLOGGED, true) : air;
        var stone = state("stone");
        for (int seed = 0; seed < 256; seed++) {
            reset(world, P, initial);
            world.getBlockTicks().clearArea(area);
            world.getRandom().setSeed(seed);
            if (drain) {
                ((BucketPickup)initial.getBlock()).pickupBlock(player, world, P, initial);
                if (world.getBlockState(P) != coral) throw new IllegalStateException("Bucket did not drain " + coral);
            } else {
                world.setBlock(P, coral, Block.UPDATE_ALL);
            }
            placed = world.getBlockTicks().hasScheduledTick(P, coral.getBlock());
            world.setBlock(P.east(), seed % 2 == 0 ? stone : air, Block.UPDATE_ALL);
            ticks.getAll().filter(t -> t.pos().equals(P)).forEach(t ->
                delays.accept(t.triggerTick() - world.getGameTime()));
        }
        coral.tick(world, P, world.getRandom());
        out.printf("coral %d %d %b %d %d %d %d%n", Block.getId(coral), Block.getId(near), placed,
            delays.getCount() == 0 ? 0 : delays.getMin(), delays.getCount() == 0 ? 0 : delays.getMax(),
            Block.getId(world.getBlockState(P)), Block.getId(initial));
        world.getBlockTicks().clearArea(area);
        for (var p : new BlockPos[]{P, P.east(), P.west(), P.below(), P.south(), P.south().below()}) reset(world, p, air);
    }

    static void pool(ServerLevel world, PrintWriter out, ServerPlayer player, int seed, String ground,
                     String centre, String above, Direction face) throws Exception {
        var base = state(ground);
        var water = state("water");
        var cells = new LinkedHashMap<BlockPos, BlockState>();
        for (var p : BlockPos.betweenClosed(P.offset(-7,0,-7), P.offset(7,0,7))) {
            cells.put(p.below(), base);
            cells.put(p.immutable(), water);
            cells.put(p.above(), water);
        }
        var steps = new LinkedHashMap<BlockPos, BlockState>();
        if (ground.equals("bubble_coral_block")) {
            for (int z = -2; z <= 2; z++) {
                steps.put(P.west().north(z), base);
                steps.put(P.east().north(z).below(), water);
                steps.put(P.east().north(z).below(2), base);
            }
            cells.putAll(steps);
        }
        cells.put(P, state(centre));
        cells.put(P.above(), state(above));
        var click = centre.startsWith("water") ? P.relative(face.getOpposite()) : P;
        if (face != Direction.UP) cells.put(click, base);
        cells.forEach((p, block) -> reset(world, p, block));
        var held = new ItemStack(Items.BONE_MEAL);
        player.setItemInHand(HAND, held);
        world.getRandom().setSeed(seed);
        player.gameMode.useItemOn(player, world, held, HAND, new BlockHitResult(Vec3.atCenterOf(click), face, click, false));
        out.printf("pool %d %d %d %d %s %b", seed, Block.getId(base), Block.getId(state(centre)),
            Block.getId(state(above)), face, held.isEmpty());
        steps.forEach((p, block) -> cell(out, p, block));
        out.print(" |");
        cells.forEach((p, block) -> {
            var after = world.getBlockState(p);
            if (after != block) cell(out, p, after);
            reset(world, p, Blocks.AIR.defaultBlockState());
        });
        out.println();
    }
}
