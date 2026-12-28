import com.mojang.authlib.GameProfile;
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
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.ClientboundBundlePacket;
import net.minecraft.network.protocol.game.ClientboundLevelEventPacket;
import net.minecraft.network.protocol.game.ClientboundLevelParticlesPacket;
import net.minecraft.network.protocol.game.ClientboundSoundPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.phys.Vec3;
import net.minecraft.world.ticks.LevelChunkTicks;
import net.minecraft.world.ticks.ScheduledTick;

/** Drives vanilla's game-test world manually, without opening a network socket. */
public final class FluidProbe {
    record Edit(int tick, BlockPos min, BlockPos max, BlockState state, String bucket) {}
    record Layout(String name, int y, int ticks, int bottom, int top, boolean water, boolean lava, List<Edit> edits) {}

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
        // Initialise the normal game-test world, then step each dimension ourselves.
        // The game-test runner would otherwise stop the server when its tests end.
        var initialise = GameTestServer.class.getDeclaredMethod("initServer");
        initialise.setAccessible(true);
        initialise.invoke(server);
        var world = server.overworld();
        world.getGameRules().set(GameRules.RANDOM_TICK_SPEED, 0, server);
        prepare(world);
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
            var layouts = Path.of(args[0]);
            recordLayouts(world, layouts(layouts), "", trace);
            var shared = layouts(layouts.resolveSibling("dimensions.txt"));
            for (var key : List.of(Level.OVERWORLD, Level.NETHER, Level.END)) {
                var dimension = server.getLevel(key);
                if (dimension != world) prepare(dimension);
                recordLayouts(dimension, shared, key.identifier().getPath() + "/", trace);
            }
        }
        bottles(world, Path.of(args[1]).resolveSibling("bottles.txt"));
        interactions(server, Path.of(args[1]).resolveSibling("interactions.txt"));
        server.close();
    }

    static void prepare(ServerLevel world) throws Exception {
        var server = world.getServer();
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
    }

    static void recordLayouts(ServerLevel world, List<Layout> cases, String prefix,
            java.io.BufferedWriter trace) throws Exception {
        var server = world.getServer();
        String inspect = System.getenv("GLOWBERRY_PROBE_TICK_ORDER");
        for (Layout layout : cases) {
            world.getGameRules().set(GameRules.WATER_SOURCE_CONVERSION, layout.water(), server);
            world.getGameRules().set(GameRules.LAVA_SOURCE_CONVERSION, layout.lava(), server);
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
                if (tick != 0) {
                    // Only the overworld advances the shared clock.
                    if (world != server.overworld())
                        server.getWorldData().overworldData().setGameTime(world.getGameTime() + 1);
                    world.tick(() -> true);
                }
                trace.write(prefix + layout.name() + " " + tick);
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
                if (!prefix.isEmpty() || layout.name().startsWith("sponge_") || layout.name().startsWith("bucket_") || layout.name().equals("bubble_kelp")) {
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

    static void pour(ServerLevel world, BlockPos at, String bucket) {
        var player = new net.minecraft.world.entity.player.Player(world,
                new com.mojang.authlib.GameProfile(java.util.UUID.randomUUID(), "Swimmer")) {
            @Override public GameType gameMode() { return GameType.SURVIVAL; }
        };
        player.setPos(at.getX() + 0.5, at.getY() + 1, at.getZ() + 0.5);
        player.setXRot(90);
        var hand = InteractionHand.MAIN_HAND;
        var item = BuiltInRegistries.ITEM.getValue(net.minecraft.resources.Identifier.parse(bucket));
        var stack = new ItemStack(item);
        player.setItemInHand(hand, stack);
        if (!stack.use(world, player, hand).consumesAction()) throw new IllegalStateException(bucket);
    }

    // Observe both ends. Some effects are predicted only by the player using the item.
    static class Client extends Connection {
        final List<String> effects = new ArrayList<>();
        final net.minecraft.core.RegistryAccess registries;
        Client(ServerLevel level) {
            super(PacketFlow.SERVERBOUND);
            registries = level.registryAccess();
        }
        @Override public <T extends net.minecraft.network.PacketListener> void setupInboundProtocol(
                net.minecraft.network.ProtocolInfo<T> protocol, T listener) {}
        @Override public boolean isConnected() { return true; }
        @Override public void flushChannel() {}
        @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                io.netty.channel.ChannelFutureListener listener, boolean flush) {
            if (packet instanceof ClientboundBundlePacket bundle) {
                bundle.subPackets().forEach(this::send);
                return;
            }
            if (!(packet instanceof ClientboundSoundPacket || packet instanceof ClientboundLevelEventPacket
                    || packet instanceof ClientboundLevelParticlesPacket)) return;
            var buffer = new net.minecraft.network.RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), registries);
            try {
                String kind;
                if (packet instanceof ClientboundSoundPacket sound) {
                    kind = "sound";
                    ClientboundSoundPacket.STREAM_CODEC.encode(buffer, sound);
                    // The playback seed comes from a separate stream. Keep the seeded pitch.
                    buffer.writerIndex(buffer.writerIndex() - Long.BYTES);
                } else if (packet instanceof ClientboundLevelEventPacket event) {
                    kind = "event";
                    ClientboundLevelEventPacket.STREAM_CODEC.encode(buffer, event);
                } else {
                    kind = "particles";
                    ClientboundLevelParticlesPacket.STREAM_CODEC.encode(buffer, (ClientboundLevelParticlesPacket)packet);
                }
                effects.add(kind + ":" + io.netty.buffer.ByteBufUtil.hexDump(buffer));
            } finally {
                buffer.release();
            }
        }

        ServerPlayer join(ServerLevel level, String name) {
            var profile = new GameProfile(java.util.UUID.randomUUID(), name);
            var server = level.getServer();
            var player = new ServerPlayer(server, level, profile, ClientInformation.createDefault());
            server.getPlayerList().placeNewPlayer(this, player, CommonListenerCookie.createInitial(profile, false));
            player.setGameMode(GameType.SURVIVAL);
            player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
            return player;
        }

        String events() {
            return effects.isEmpty() ? "-" : String.join("/", effects);
        }
    }

    static void interactions(GameTestServer server, Path path) throws Exception {
        var actor = new Client(server.overworld());
        var watcher = new Client(server.overworld());
        var player = actor.join(server.overworld(), "Pourer");
        var observer = watcher.join(server.overworld(), "Watcher");
        var source = server.createCommandSourceStack().withSuppressedOutput();
        var at = new BlockPos(8, 170, 8);
        var hand = InteractionHand.MAIN_HAND;
        try (var out = Files.newBufferedWriter(path)) {
            for (var key : List.of(Level.OVERWORLD, Level.NETHER, Level.END)) {
                var world = server.getLevel(key);
                var prefix = "execute in " + key.identifier() + " run tp ";
                server.getCommands().performPrefixedCommand(source, prefix + "Pourer 8.5 171 8.5 0 90");
                server.getCommands().performPrefixedCommand(source, prefix + "Watcher 6.5 171 8.5");
                world.setBlockAndUpdate(at.below(2), Blocks.STONE.defaultBlockState());
                for (String action : List.of("pour", "slab", "lava", "sponge", "fill", "drain",
                        "break", "unsupported", "floating", "waterlogged", "kelp", "seagrass",
                        "bubble", "over_lava", "silk", "creative", "break_frost", "melt", "frost", "basalt")) {
                    var support = switch (action) {
                        case "basalt" -> Blocks.SOUL_SOIL.defaultBlockState();
                        case "unsupported" -> Blocks.AIR.defaultBlockState();
                        case "waterlogged" -> Blocks.LIGHT.defaultBlockState()
                            .setValue(BlockStateProperties.WATERLOGGED, true);
                        case "kelp" -> Blocks.KELP.defaultBlockState();
                        case "seagrass" -> Blocks.SEAGRASS.defaultBlockState();
                        case "floating" -> Blocks.WATER.defaultBlockState();
                        case "bubble" -> Blocks.BUBBLE_COLUMN.defaultBlockState();
                        case "over_lava" -> Blocks.LAVA.defaultBlockState();
                        default -> Blocks.STONE.defaultBlockState();
                    };
                    // Clear the last row's water first so it can't quench a lava support.
                    world.setBlockAndUpdate(at, Blocks.AIR.defaultBlockState());
                    world.setBlockAndUpdate(at.below(2), (action.equals("bubble")
                        ? Blocks.SOUL_SAND : Blocks.STONE).defaultBlockState());
                    player.setGameMode(action.equals("creative") ? GameType.CREATIVE : GameType.SURVIVAL);
                    world.setBlockAndUpdate(at.below(), support);
                    if (action.equals("basalt")) world.setBlockAndUpdate(at.east(), Blocks.BLUE_ICE.defaultBlockState());
                    var initial = switch (action) {
                        case "slab" -> Blocks.OAK_SLAB;
                        case "fill" -> Blocks.CAULDRON;
                        case "drain" -> Blocks.WATER_CAULDRON;
                        case "break", "unsupported", "floating", "waterlogged", "kelp", "seagrass", "bubble", "over_lava",
                            "silk", "creative", "melt" -> Blocks.ICE;
                        case "frost", "break_frost" -> Blocks.FROSTED_ICE;
                        default -> Blocks.AIR;
                    };
                    var state = initial.defaultBlockState();
                    if (action.equals("drain")) state = state.setValue(BlockStateProperties.LEVEL_CAULDRON, 3);
                    if (action.equals("frost")) state = state.setValue(BlockStateProperties.AGE_3, 3);
                    world.setBlockAndUpdate(at, state);
                    var item = switch (action) {
                        case "pour", "slab", "fill" -> Items.WATER_BUCKET;
                        case "lava", "basalt" -> Items.LAVA_BUCKET;
                        case "drain" -> Items.BUCKET;
                        case "sponge" -> Items.WET_SPONGE;
                        case "silk" -> Items.DIAMOND_PICKAXE;
                        default -> Items.AIR;
                    };
                    var stack = new ItemStack(item);
                    if (action.equals("silk")) stack.enchant(world.registryAccess()
                        .lookupOrThrow(net.minecraft.core.registries.Registries.ENCHANTMENT)
                        .getOrThrow(net.minecraft.world.item.enchantment.Enchantments.SILK_TOUCH), 1);
                    player.setItemInHand(hand, stack);
                    world.getRandom().setSeed(42);
                    actor.effects.clear();
                    watcher.effects.clear();
                    switch (action) {
                        case "break", "unsupported", "floating", "waterlogged", "kelp", "seagrass", "bubble", "over_lava",
                            "silk", "creative", "break_frost" -> {
                            if (!world.getBlockState(at.below()).is(support.getBlock()))
                                throw new IllegalStateException("Missing support for " + action);
                            if (!player.gameMode.destroyBlock(at)) throw new IllegalStateException(action);
                        }
                        case "melt", "frost" -> {
                            world.setBlockAndUpdate(at.east(), Blocks.GLOWSTONE.defaultBlockState());
                            var light = world.getChunkSource().getLightEngine();
                            var done = light.waitForPendingTasks(0, 0);
                            long deadline = System.nanoTime() + 30_000_000_000L;
                            while (!done.isDone()) {
                                if (System.nanoTime() >= deadline) throw new IllegalStateException("Light worker stalled");
                                light.tryScheduleUpdate();
                                Thread.sleep(1);
                            }
                            done.join();
                            if (world.getBrightness(net.minecraft.world.level.LightLayer.BLOCK, at) < 12)
                                throw new IllegalStateException("Ice not lit");
                            if (action.equals("melt")) state.randomTick(world, at, world.getRandom());
                            else state.tick(world, at, world.getRandom());
                        }
                        case "fill", "drain", "sponge" -> {
                            var clicked = action.equals("sponge") ? at.below() : at;
                            var hit = new net.minecraft.world.phys.BlockHitResult(Vec3.atCenterOf(clicked),
                                net.minecraft.core.Direction.UP, clicked, false);
                            if (!player.gameMode.useItemOn(player, world, stack, hand, hit).consumesAction())
                                throw new IllegalStateException(action);
                        }
                        default -> {
                            if (!player.gameMode.useItem(player, world, stack, hand).consumesAction())
                                throw new IllegalStateException(action);
                        }
                    }
                    var left = player.getMainHandItem();
                    out.write(key.identifier().getPath() + " " + action + " " + Block.getId(state) + " " +
                        item + " " + Block.getId(world.getBlockState(at)) + " " + left.getItem() + " " +
                        left.getCount() + " " + left.getDamageValue() + " " + actor.events() + " " + watcher.events());
                    out.newLine();
                }
            }
        }
        server.getPlayerList().remove(observer);
        server.getPlayerList().remove(player);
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
        var hand = InteractionHand.MAIN_HAND;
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
                    number(fields, 4), number(fields, 5), Boolean.parseBoolean(fields[6]),
                    fields.length > 7 && Boolean.parseBoolean(fields[7]), new ArrayList<>());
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
