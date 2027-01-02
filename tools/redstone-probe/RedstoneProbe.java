import com.mojang.authlib.GameProfile;
import java.io.BufferedWriter;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.util.debug.DebugSubscriptions;
import net.minecraft.util.debug.ServerDebugSubscribers;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.redstone.Orientation;
import net.minecraft.commands.arguments.blocks.BlockStateParser;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.component.DataComponents;
import net.minecraft.server.network.Filterable;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.alchemy.PotionContents;
import net.minecraft.world.item.alchemy.Potions;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.component.WritableBookContent;
import net.minecraft.world.level.block.LecternBlock;
import net.minecraft.world.level.block.entity.LecternBlockEntity;
import net.minecraft.core.Holder;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.world.InteractionHand;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.sounds.SoundEvent;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.item.FallingBlockEntity;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.entity.item.PrimedTnt;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.piston.PistonMovingBlockEntity;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.phys.BlockHitResult;
import net.minecraft.world.phys.Vec3;
import net.minecraft.world.ticks.LevelChunkTicks;
import net.minecraft.world.ticks.ScheduledTick;

/**
 * Drives vanilla's game-test world by hand, with no network socket, and
 * records what redstone does: every block change in the order it happens,
 * block events, level events, sounds and explosions, then the blocks, moving
 * pistons and entities left at the end of each tick.
 */
public final class RedstoneProbe {
    /** Chunks either side of chunk 0,0 that tick. */
    static final int RADIUS = 2;

    record Action(int tick, int period, String kind, BlockPos min, BlockPos max, BlockState state, String text) {
        boolean due(int now) {
            return period == 0 ? now == tick : now % period == tick;
        }
    }

    record Layout(String name, int y, int ticks, int bottom, int top, int[] bounds, List<Action> actions) {}

    /** Called from Mojang's methods by {@link ProbeAgent}. */
    public static final class Recorder {
        static BufferedWriter out;
        static Layout layout;
        static String prefix;
        static boolean ticking;
        static java.io.PrintWriter starts;
        static Object random;

        public static void axes(Object front, Object up) {
            if (out == null) return;
            starts.println(prefix + "axes " + front + " " + up);
        }

        public static void roll(Object result, Object rng) {
            if (out != null) starts.println(prefix + "roll " + ((Orientation) result).getIndex() + " " + (random == rng));
        }

        public static void fan(Object position, Object block, Object frame) {
            if (out != null) starts.println(prefix + "fan " + at((BlockPos) position) + " "
                + BuiltInRegistries.BLOCK.getKey((Block) block) + " " + (frame == null ? "-" : ((Orientation) frame).getIndex()));
        }

        static boolean inside(BlockPos pos) {
            int y = pos.getY() - layout.y();
            int[] bounds = layout.bounds();
            return y >= layout.bottom() && y <= layout.top() && pos.getX() >= bounds[0]
                && pos.getZ() >= bounds[1] && pos.getX() <= bounds[2] && pos.getZ() <= bounds[3];
        }

        static String at(BlockPos pos) {
            return pos.getX() + "," + (pos.getY() - layout.y()) + "," + pos.getZ();
        }

        static void line(String text) {
            try {
                out.write(prefix + text);
                out.newLine();
            } catch (Exception failure) {
                throw new RuntimeException(failure);
            }
        }

        public static void neighbour(Object state, Object position, Object source, Object direction) {
            if (out == null || !inside((BlockPos) position)) return;
            if (world.getBlockState((BlockPos) position) != state)
                starts.println(prefix + "stale " + at((BlockPos) position) + " " + Block.getId((BlockState) state));
            line("n " + at((BlockPos) position) + " " + BuiltInRegistries.BLOCK.getKey((Block) source)
                + " " + (direction == null ? "-" : ((Orientation) direction).getIndex()));
        }

        public static void debug(Object position, Object type, Object direction) {
            if (out == null || type != DebugSubscriptions.REDSTONE_WIRE_ORIENTATIONS) return;
            line("orientation " + at((BlockPos) position) + " "
                + (direction == null ? "-" : ((Orientation) direction).getIndex()));
        }

        public static void ticker(Object object) {
            if (out == null || !layout.name().startsWith("transfer_reload")) return;
            var pos = (BlockPos) object;
            if (inside(pos)) {
                ticking = true;
                line("ticker " + at(pos));
            }
        }

        /** Set while the layout itself runs a command. */
        static boolean ours;

        static boolean commands() {
            return out != null && !ours && layout.name().startsWith("command_");
        }

        /** Something in the world is about to run a command. */
        public static void command(Object source, Object text) {
            if (!commands()) return;
            var at = ((net.minecraft.commands.CommandSourceStack) source).getPosition();
            if (!inside(BlockPos.containing(at))) return;
            line("run " + at.x + " " + (at.y - layout.y()) + " " + at.z + " " + text);
        }

        public static void schedule(Object ticks, Object object) {
            if (!commands()) return;
            var tick = (ScheduledTick<?>) object;
            // A tick that is already queued isn't queued again.
            if (inside(tick.pos()) && tick.type() instanceof Block block
                    && !((net.minecraft.world.ticks.LevelTicks<Block>) ticks).hasScheduledTick(tick.pos(), block)) {
                line("t " + at(tick.pos()) + " " + BuiltInRegistries.BLOCK.getKey(block).getPath() + " "
                    + (tick.triggerTick() - ((ServerLevel) world).getGameTime()) + " " + tick.priority().getValue());
            }
        }

        static ServerLevel world;

        public static void spawn(Object object) {
            // Idle noises come at random and say nothing about the circuit.
            if (object instanceof Mob mob) mob.ambientSoundTime = Integer.MIN_VALUE / 2;
            if (out == null || !layout.name().startsWith("craft_") || !(object instanceof ItemEntity item)) return;
            var v = item.getDeltaMovement();
            line("eject " + item.getItem() + " " + item.getX() + " " + (item.getY() - layout.y()) + " "
                + item.getZ() + " " + v.x + " " + v.y + " " + v.z);
        }

        public static void set(Object chunk, Object position, Object state) {
            if (out == null) return;
            var pos = (BlockPos) position;
            if (inside(pos) && ((LevelChunk) chunk).getBlockState(pos) != state) {
                // Seed at the animation edge. Other forced chunks can draw
                // from the same random source earlier in this tick.
                if (layout.name().startsWith("craft_") && ((BlockState) state).is(net.minecraft.world.level.block.Blocks.CRAFTER)
                        && ((BlockState) state).getValue(net.minecraft.world.level.block.state.properties.BlockStateProperties.CRAFTING)) {
                    ((LevelChunk) chunk).getLevel().getRandom().setSeed(42);
                }
                line("s " + at(pos) + "=" + Block.getId((BlockState) state));
            }
        }

        public static void blockEvent(Object position, Object block, int type, int data) {
            if (out == null) return;
            var pos = (BlockPos) position;
            if (inside(pos)) {
                line("e " + at(pos) + " " + BuiltInRegistries.BLOCK.getKey((Block) block).getPath()
                    + " " + type + " " + data);
            }
        }

        public static void levelEvent(int type, Object position, int data) {
            if (out == null) return;
            var pos = (BlockPos) position;
            if (inside(pos)) line("l " + type + " " + at(pos) + " " + data);
        }

        @SuppressWarnings("unchecked")
        public static void sound(double x, double y, double z, Object sound, float volume, float pitch) {
            if (out == null) return;
            if (!inside(BlockPos.containing(x, y, z))) return;
            var event = ((Holder<SoundEvent>) sound).value();
            line("p " + event.location().getPath() + " " + x + " " + (y - layout.y()) + " " + z
                + " " + volume + " " + pitch);
        }

        public static void explosion(double x, double y, double z, float power) {
            if (out == null) return;
            line("x " + x + " " + (y - layout.y()) + " " + z + " " + power);
        }
    }

    public static void main(String[] args) {
        try {
            run(args);
        } catch (Throwable failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static void run(String[] args) throws Exception {
        boolean resume = args[0].equals("resume");
        boolean bench = args[0].equals("bench");
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("redstone");
        var packs = ServerPacksSource.createPackRepository(storage);
        if (args[0].equals("wires")) {
            var available = packs;
            available.reload();
            packs = new PackRepository(sink -> available.getAvailablePacks().stream()
                .filter(pack -> pack.getId().equals("vanilla") || pack.getId().equals("redstone_experiments"))
                .forEach(sink));
        }
        var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
        // Initialise the normal game-test world, then step its overworld ourselves.
        // The game-test runner would otherwise stop the server when its tests end.
        var initialise = GameTestServer.class.getDeclaredMethod("initServer");
        initialise.setAccessible(true);
        initialise.invoke(server);
        var world = server.overworld();
        if (args[0].equals("wires")) {
            var data = server.getWorldData();
            // The test world can start with trade rebalance even with a filtered repository.
            var before = FeatureFlags.VANILLA_SET;
            var experiment = packs.getPack("redstone_experiments");
            data.setDataConfiguration(WorldDataConfiguration.DEFAULT.expandFeatures(experiment.getRequestedFeatures()));
            var after = world.enabledFeatures();
            if (!after.contains(FeatureFlags.REDSTONE_EXPERIMENTS) || FeatureFlags.REGISTRY.toNames(after).size() != 2)
                throw new AssertionError("wire flags");
            var subscription = DebugSubscriptions.REDSTONE_WIRE_ORIENTATIONS;
            var subscribers = ServerDebugSubscribers.class.getDeclaredField("enabledSubscriptions");
            subscribers.setAccessible(true);
            var enabled = (java.util.Map<net.minecraft.util.debug.DebugSubscription<?>, List<ServerPlayer>>)
                subscribers.get(server.debugSubscribers());
            enabled.put(subscription, List.of(visitor(world)));
            world.debugSynchronizers().tick(server.debugSubscribers());
            if (!world.debugSynchronizers().hasAnySubscriberFor(subscription))
                throw new AssertionError("wire subscription");
            try (var facts = new java.io.PrintWriter("features.txt")) {
                facts.println(FeatureFlags.REGISTRY.toNames(after));
                facts.println("expiry " + subscription.expireAfterTicks());
                for (var item : BuiltInRegistries.ITEM)
                    if (item.isEnabled(before) != item.isEnabled(after)) facts.println("item " + item);
                for (var state : Block.BLOCK_STATE_REGISTRY)
                    if (state.getBlock().isEnabled(before) != state.getBlock().isEnabled(after))
                        facts.println("state " + state);
                var rules = new GameRules(before).availableRules().toList();
                new GameRules(after).availableRules().filter(rule -> !rules.contains(rule))
                    .forEach(rule -> facts.println("rule " + rule));
                var bytes = io.netty.buffer.Unpooled.buffer();
                try {
                    for (int i = 0; i < 48; i++) {
                        var o = Orientation.fromIndex(i);
                        Orientation.STREAM_CODEC.encode(bytes.clear(), o);
                        facts.println(i + " " + io.netty.buffer.ByteBufUtil.hexDump(bytes)
                            + " " + o + " " + o.getDirections());
                    }
                } finally {
                    bytes.release();
                }
            }
        }
        world.getGameRules().set(GameRules.RANDOM_TICK_SPEED, 0, server);
        Recorder.world = world;
        var circuits = layouts(Path.of(args[1]));
        var extra = new java.util.HashSet<net.minecraft.world.level.ChunkPos>();
        for (Layout circuit : circuits) {
            var bounds = circuit.bounds();
            for (int x = bounds[0] >> 4; x <= bounds[2] >> 4; x++)
                for (int z = bounds[1] >> 4; z <= bounds[3] >> 4; z++)
                    if (Math.abs(x) > RADIUS || Math.abs(z) > RADIUS)
                        extra.add(new net.minecraft.world.level.ChunkPos(x, z));
        }
        for (var chunk : extra) world.setChunkForced(chunk.x(), chunk.z(), true);
        for (int x = -RADIUS; x <= RADIUS; x++) {
            for (int z = -RADIUS; z <= RADIUS; z++) world.setChunkForced(x, z, true);
        }
        boolean interactions = circuits.stream().anyMatch(layout -> layout.name().startsWith("interact_"));
        var runTasks = GameTestServer.class.getDeclaredMethod("waitUntilNextTick");
        runTasks.setAccessible(true);
        var pollTask = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("pollTask");
        pollTask.setAccessible(true);
        // Queued server tasks only run once the server's own tick counter has
        // moved on, and nothing here ticks the server itself.
        var tickCount = net.minecraft.server.MinecraftServer.class.getDeclaredField("tickCount");
        tickCount.setAccessible(true);
        long deadline = System.nanoTime() + 60_000_000_000L;
        while (!resume && (!ready(world) || extra.stream().anyMatch(c -> !world.areEntitiesActuallyLoadedAndTicking(c)))) {
            runTasks.invoke(server);
            tickCount.setInt(server, tickCount.getInt(server) + 1);
            for (int task = 0; task < 256 && (boolean) pollTask.invoke(server); task++) {}
            for (int task = 0; task < 256 && world.getChunkSource().pollTask(); task++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Forced chunks did not become ready");
            Thread.sleep(1);
        }
        // Reopened chunks load on other threads too, but `transfer_reload` watches them do it.
        // Freezing the world meanwhile leaves the saved delays as they were.
        if (resume && circuits.stream().noneMatch(layout -> layout.name().startsWith("transfer_reload"))) {
            // The rate manager's own tick is what puts a change into effect.
            var rate = server.tickRateManager();
            rate.setFrozen(true);
            rate.tick();
            while (!ready(world)) {
                runTasks.invoke(server);
                tickCount.setInt(server, tickCount.getInt(server) + 1);
                for (int task = 0; task < 256 && (boolean) pollTask.invoke(server); task++) {}
                for (int task = 0; task < 256 && world.getChunkSource().pollTask(); task++) {}
                world.tick(() -> true);
                if (System.nanoTime() >= deadline) throw new IllegalStateException("Reopened chunks did not become ready");
                Thread.sleep(1);
            }
            rate.setFrozen(false);
            rate.tick();
        }
        class Viewer extends Player {
            Viewer(String name) { super(world, new GameProfile(UUID.randomUUID(), name)); }
            @Override
            public GameType gameMode() {
                return GameType.CREATIVE;
            }
        }
        Player[] viewers = { new Viewer("first"), new Viewer("second"), interactions ? visitor(world) : new Viewer("third") };
        // Match the replay builder. The initial yaw of a new player can vary.
        for (Player viewer : viewers) viewer.setYRot(0);
        String inspect = System.getenv("GLOWBERRY_PROBE_TICK_ORDER");
        try (var starts = args[0].equals("wires") ? new java.io.PrintWriter("starts.txt") : null;
             var trace = Files.newBufferedWriter(Path.of(args[2]),
                java.nio.file.StandardOpenOption.CREATE, resume ? java.nio.file.StandardOpenOption.APPEND
                    : java.nio.file.StandardOpenOption.TRUNCATE_EXISTING)) {
            Recorder.starts = starts;
            Recorder.random = world.getRandom();
            for (Layout layout : circuits) {
                Recorder.layout = layout;
                int[] bounds = layout.bounds();
                int width = bounds[2] - bounds[0] + 1;
                int depth = bounds[3] - bounds[1] + 1;
                int[] previous = new int[width * depth * (layout.top() - layout.bottom() + 1)];
                // Whatever counts game time, as a daylight detector does, starts
                // each layout on the same beat.
                while (!resume && !bench && world.getGameTime() % 20 != 0) world.tick(() -> true);
                int first = resume ? layout.actions().stream().filter(a -> a.kind().equals("restart"))
                    .findFirst().orElseThrow().tick() : 0;
                for (int tick = first; tick <= layout.ticks(); tick++) {
                    Recorder.prefix = layout.name() + " " + tick + " ";
                    // Setup is not part of the comparison: a fill is thousands of changes.
                    Recorder.out = bench || tick == 0 ? null : trace;
                    // A timing covers the actions too: wire settles inside the change that powers it.
                    long start = System.nanoTime();
                    for (Action action : layout.actions()) {
                        if (!action.due(tick)) continue;
                        if (action.kind().equals("restart")) {
                            if (!resume) {
                                Recorder.out = null;
                                server.close();
                                return;
                            }
                        } else if (action.kind().equals("unload")) {
                            var source = world.getChunkSource();
                            int x = bounds[0] >> 4, z = bounds[1] >> 4;
                            if (x != bounds[2] >> 4 || z != bounds[3] >> 4)
                                throw new IllegalArgumentException("unload requires a single chunk: " + layout.name());
                            var old = world.getChunk(x, z);
                            var witness = old.getBlockEntities().values().iterator().next();
                            source.save(true);
                            world.setChunkForced(x, z, false);
                            long end = System.nanoTime() + 60_000_000_000L;
                            while (!witness.isRemoved()) {
                                tickCount.setInt(server, tickCount.getInt(server) + 1);
                                source.tick(() -> true, false);
                                while ((boolean) pollTask.invoke(server)) {}
                                if (System.nanoTime() >= end) throw new AssertionError("chunk still resident");
                                Thread.sleep(1);
                            }
                            world.setChunkForced(x, z, true);
                        } else apply(server, world, viewers, layout, action);
                    }
                    if (tick == 0 && layout.name().startsWith("stroke_")) {
                        // Resting items move once every four ticks, phased by network id.
                        for (Entity entity : world.getAllEntities())
                            if (entity instanceof ItemEntity) entity.tickCount = -entity.getId() & 3;
                    }
                    if (tick != 0) {
                        if (layout.name().startsWith("transfer_reload")) {
                            // Observe the very first machine tick, including one that
                            // runs while the server is still loading the neighbours.
                            Recorder.ticking = false;
                            long end = System.nanoTime() + 90_000_000_000L;
                            while (!Recorder.ticking) {
                                runTasks.invoke(server);
                                tickCount.setInt(server, tickCount.getInt(server) + 1);
                                for (int i = 0; i < 256 && (boolean) pollTask.invoke(server); i++) {}
                                for (int i = 0; i < 256 && world.getChunkSource().pollTask(); i++) {}
                                world.tick(() -> true);
                                if (System.nanoTime() >= end) throw new AssertionError("no machine tick");
                                Thread.sleep(1);
                            }
                        } else world.tick(() -> true);
                        long took = System.nanoTime() - start;
                        if (bench) {
                            trace.write(layout.name() + " " + tick + " " + took);
                            trace.newLine();
                        }
                    }
                    Recorder.out = null;
                    if (bench) continue;
                    var states = new StringBuilder(Recorder.prefix + "=");
                    int index = 0;
                    for (int y = layout.bottom(); y <= layout.top(); y++) {
                        for (int z = bounds[1]; z <= bounds[3]; z++) {
                            for (int x = bounds[0]; x <= bounds[2]; x++, index++) {
                                int state = Block.getId(world.getBlockState(new BlockPos(x, layout.y() + y, z)));
                                if (previous[index] != state) {
                                    states.append(" " + x + "," + y + "," + z + "=" + state);
                                    previous[index] = state;
                                }
                            }
                        }
                    }
                    trace.write(states.toString());
                    trace.newLine();
                    Recorder.out = trace;
                    if (layout.name().equals("daylight") && tick > 0) {
                        Recorder.line("sky " + world.getSkyDarken());
                    }
                    if (layout.name().equals("interact_shelves")) {
                        for (int z = 2; z <= 12; z++) {
                            var pos = new BlockPos(1812, layout.y(), z);
                            var entity = world.getBlockEntity(pos);
                            if (entity == null) continue;
                            var saved = entity.saveWithoutMetadata(world.registryAccess());
                            var row = new StringBuilder("display ").append(z).append(" ")
                                .append(saved.getIntOr("last_interacted_slot", -1)).append(" ")
                                .append(saved.getLongOr("ticks_since_song_started", -1)).append(" ")
                                .append(saved.getIntOr("playlist_position", -1));
                            var items = saved.getListOrEmpty("Items");
                            for (int i = 0; i < items.size(); i++) {
                                var slot = items.getCompoundOrEmpty(i);
                                row.append(" ").append(slot.getByteOr("Slot", (byte)-1)).append("=")
                                    .append(slot.getStringOr("id", "?"));
                            }
                            if (saved.contains("RecordItem"))
                                row.append(" 0=").append(saved.getCompoundOrEmpty("RecordItem").getStringOr("id", "?"));
                            var above = world.getBlockEntity(pos.above());
                            if (above != null && saved.contains("playlist_position")) {
                                var queue = above.saveWithoutMetadata(world.registryAccess()).getListOrEmpty("Items");
                                for (int i = 0; i < queue.size(); i++) {
                                    var slot = queue.getCompoundOrEmpty(i);
                                    row.append(" chest").append(slot.getByteOr("Slot", (byte)-1)).append("=")
                                        .append(slot.getStringOr("id", "?"));
                                }
                            }
                            Recorder.line(row.toString());
                        }
                    }
                    if (layout.name().startsWith("brew_")) {
                        brewing(world, viewers[0], new BlockPos(bounds[0] + 3, layout.y(), 4), tick);
                    }
                    if (layout.name().startsWith("interact_cook")) {
                        var fire = world.getBlockEntity(new BlockPos(1812, layout.y(), 4));
                        if (fire != null) {
                            var data = fire.saveWithoutMetadata(world.registryAccess());
                            var row = new StringBuilder("c");
                            for (var key : List.of("CookingTimes", "CookingTotalTimes")) {
                                row.append(" ").append(java.util.Arrays.toString(data.getIntArray(key).orElseThrow()));
                            }
                            var items = data.getListOrEmpty("Items");
                            var update = fire.getUpdateTag(world.registryAccess());
                            if (!items.equals(update.getListOrEmpty("Items"))) throw new AssertionError(update);
                            for (int i = 0; i < items.size(); i++) {
                                var slot = items.getCompoundOrEmpty(i);
                                row.append(" ").append(slot.getByteOr("Slot", (byte)-1))
                                    .append("=").append(slot.getStringOr("id", "?"));
                            }
                            Recorder.line(row.toString());
                        }
                    }
                    if (layout.name().startsWith("craft_")) {
                        var pos = new BlockPos(bounds[0] + 4, layout.y(), 4);
                        var saved = world.getBlockEntity(pos).saveWithFullMetadata(world.registryAccess());
                        Recorder.line("craft " + saved.getIntOr("crafting_ticks_remaining", -1)
                            + " " + saved.getIntOr("triggered", -1) + " "
                            + java.util.Arrays.toString(saved.getIntArray("disabled_slots").orElseThrow()));
                        for (var at : List.of(pos, pos.east())) {
                            if (!(world.getBlockEntity(at) instanceof net.minecraft.world.Container grid)) continue;
                            var row = new StringBuilder("grid " + Recorder.at(at));
                            for (int i = 0; i < grid.getContainerSize(); i++) {
                                var stack = grid.getItem(i);
                                if (!stack.isEmpty()) row.append(" ").append(i).append("=")
                                    .append(stack.getItem()).append("x").append(stack.getCount());
                            }
                            Recorder.line(row.toString());
                        }
                    }
                    if (layout.name().startsWith("dispense_")) {
                        var seen = new java.util.HashSet<BlockPos>();
                        for (Action action : layout.actions()) {
                            if (!action.kind().equals("cmd") || action.min() == null || !seen.add(action.min())) continue;
                            var dispenser = (net.minecraft.world.Container) world.getBlockEntity(action.min());
                            var row = new StringBuilder("d " + Recorder.at(action.min()));
                            for (int i = 0; i < dispenser.getContainerSize(); i++) {
                                var stack = dispenser.getItem(i);
                                if (!stack.isEmpty()) row.append(" ").append(i).append("=")
                                    .append(BuiltInRegistries.ITEM.getKey(stack.getItem()).getPath())
                                    .append("x").append(stack.getCount()).append("/").append(stack.getDamageValue());
                            }
                            Recorder.line(row.toString());
                        }
                    }
                    if (layout.name().startsWith("transfer_")) {
                        if (tick == 0 && !layout.name().startsWith("transfer_reload"))
                            extraction(world, new BlockPos(bounds[2] - 1, layout.y(), 7));
                        for (int y = layout.bottom(); y <= layout.top(); y++)
                            for (int z = bounds[1]; z <= bounds[3]; z++)
                                for (int x = bounds[0]; x <= bounds[2]; x++) {
                                    var pos = new BlockPos(x, layout.y() + y, z);
                                    if (!(world.getBlockEntity(pos) instanceof net.minecraft.world.Container inv)) continue;
                                    var row = new StringBuilder();
                                    if (tick > 0 && world.getBlockState(pos).is(net.minecraft.world.level.block.Blocks.HOPPER))
                                        row.append(" delay=").append(world.getBlockEntity(pos)
                                            .saveWithoutMetadata(world.registryAccess()).getIntOr("TransferCooldown", -1));
                                    for (int i = 0; i < inv.getContainerSize(); i++) {
                                        var item = inv.getItem(i);
                                        if (!item.isEmpty()) row.append(" ").append(i).append("=")
                                            .append(item.getItem()).append("x").append(item.getCount());
                                    }
                                    if (!row.isEmpty()) Recorder.line("slots " + Recorder.at(pos) + row);
                                }
                    }
                    if (layout.name().startsWith("command_")) commandBlocks(world, layout);
                    moving(world, layout);
                    entities(world, layout);
                    Recorder.out = null;
                    if (layout.name().equals(inspect)) dumpTicks(world, layout, tick);
                }
                // Leave nothing behind for the next layout to trip over. The
                // world's own list can hand back null while it is changing.
                var leftover = new ArrayList<Entity>();
                for (Entity entity : world.getAllEntities()) if (entity != null) leftover.add(entity);
                leftover.forEach(Entity::discard);
                // Discarding a container cart can release its inventory.
                leftover.clear();
                for (Entity entity : world.getAllEntities()) if (entity instanceof ItemEntity) leftover.add(entity);
                leftover.forEach(Entity::discard);
            }
        }
        server.close();
    }

    // The last lane has a hopper under a full target. Inspect the other
    // faces too, before the first real pull changes the available slots.
    static void extraction(ServerLevel world, BlockPos pos) {
        var state = world.getBlockState(pos);
        net.minecraft.world.Container inv;
        if (state.getBlock() instanceof net.minecraft.world.WorldlyContainerHolder holder)
            inv = holder.getContainer(state, world, pos);
        else if (world.getBlockEntity(pos) instanceof net.minecraft.world.Container block)
            inv = block;
        else inv = (net.minecraft.world.Container) world.getEntities((Entity) null,
            new net.minecraft.world.phys.AABB(pos), e -> e instanceof net.minecraft.world.Container).getFirst();
        var hopper = (net.minecraft.world.Container) world.getBlockEntity(pos.below());
        for (var face : Direction.values()) {
            var row = new StringBuilder("pull " + face);
            int[] slots = inv instanceof net.minecraft.world.WorldlyContainer sided
                ? sided.getSlotsForFace(face) : java.util.stream.IntStream.range(0, inv.getContainerSize()).toArray();
            for (int i : slots) {
                var stack = inv.getItem(i);
                if (stack.isEmpty() || !inv.canTakeItem(hopper, i, stack)) continue;
                if (inv instanceof net.minecraft.world.WorldlyContainer sided
                    && !sided.canTakeItemThroughFace(i, stack, face)) continue;
                row.append(" ").append(i);
            }
            Recorder.line(row.toString());
        }
    }

    static boolean ready(ServerLevel world) {
        for (int x = -RADIUS; x <= RADIUS; x++) {
            for (int z = -RADIUS; z <= RADIUS; z++) {
                long chunk = net.minecraft.world.level.ChunkPos.pack(x, z);
                if (!world.isPositionTickingWithEntitiesLoaded(chunk)) return false;
            }
        }
        return true;
    }

    static ServerPlayer visitor(ServerLevel world) {
        var server = world.getServer();
        var player = new ServerPlayer(server, world, new GameProfile(UUID.randomUUID(), "visitor"),
            ClientInformation.createDefault());
        player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND),
            player, CommonListenerCookie.createInitial(player.getGameProfile(), false)) {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet) {
                if (Recorder.out != null && Recorder.layout.name().startsWith("stroke_")
                    && (packet instanceof net.minecraft.network.protocol.game.ClientboundPlayerPositionPacket
                        || packet instanceof net.minecraft.network.protocol.game.ClientboundSetEntityMotionPacket))
                    Recorder.line("piston_packet " + packet);
            }
            @Override public boolean hasClientLoaded() { return true; }
        };
        player.setGameMode(GameType.SURVIVAL);
        return player;
    }

    static void contact(ServerLevel world, ServerPlayer player, BlockPos pos, String action) {
        var state = world.getBlockState(pos);
        var args = action.split(":");
        player.setPos(pos.getX() + .5, pos.getY(), pos.getZ() - 2);
        player.setShiftKeyDown(args[0].equals("sneak") || action.endsWith(":sneak"));
        world.getRandom().setSeed(42);
        switch (args[0]) {
            case "attack" -> state.attack(world, pos, player);
            case "arrow", "flame" -> {
                var arrow = EntityTypes.ARROW.create(world, EntitySpawnReason.COMMAND);
                if (action.equals("flame")) arrow.setRemainingFireTicks(100);
                var hit = new BlockHitResult(Vec3.atCenterOf(pos), Direction.UP, pos, false);
                state.onProjectileHit(world, state, hit, arrow);
            }
            case "splash" -> {
                var water = PotionContents.createItemStack(Items.SPLASH_POTION, Potions.WATER);
                var centre = Vec3.atBottomCenterOf(pos.above());
                var bottle = new net.minecraft.world.entity.projectile.throwableitemprojectile.ThrownSplashPotion(
                    world, centre.x, centre.y, centre.z, water);
                try {
                    var impact = net.minecraft.world.entity.projectile.throwableitemprojectile.AbstractThrownPotion.class
                        .getDeclaredMethod("onHit", net.minecraft.world.phys.HitResult.class);
                    impact.setAccessible(true);
                    impact.invoke(bottle, new BlockHitResult(centre, Direction.UP, pos, false));
                } catch (ReflectiveOperationException failure) {
                    throw new IllegalStateException(failure);
                }
            }
            case "water" -> ((net.minecraft.world.level.block.LiquidBlockContainer) state.getBlock())
                .placeLiquid(world, pos, state, net.minecraft.world.level.material.Fluids.WATER.defaultFluidState());
            case "step", "sneak" -> state.getBlock().stepOn(world, pos, state, player);
            case "graze" -> {
                var sheep = EntityTypes.SHEEP.create(world, EntitySpawnReason.COMMAND);
                sheep.setPos(Vec3.atBottomCenterOf(pos.above()));
                var goal = new net.minecraft.world.entity.ai.goal.EatBlockGoal(sheep);
                goal.start();
                while (goal.canContinueToUse()) goal.tick();
                goal.stop();
            }
            case "mobstep" -> {
                var zombie = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
                zombie.setPos(pos.getX() + .5, pos.getY() + 1, pos.getZ() + .5);
                world.getGameRules().set(GameRules.MOB_GRIEFING, false, world.getServer());
                state.getBlock().stepOn(world, pos, state, zombie);
                world.getGameRules().set(GameRules.MOB_GRIEFING, true, world.getServer());
            }
            case "stand" -> {
                player.setPos(pos.getX() + .5, pos.getY() + .9375, pos.getZ() + .5);
                player.setOnGround(true);
                state.entityInside(world, pos, player, net.minecraft.world.entity.InsideBlockEffectApplier.NOOP, true);
            }
            case "random" -> state.randomTick(world, pos, world.getRandom());
            default -> {
                var hand = InteractionHand.MAIN_HAND;
                var inventory = player.getInventory();
                player.setGameMode(action.contains(":creative") ? GameType.CREATIVE : GameType.SURVIVAL);
                inventory.clearContent();
                inventory.setSelectedSlot(action.endsWith(":slot4") ? 4 : 0);
                var item = BuiltInRegistries.ITEM.getValue(net.minecraft.resources.Identifier.withDefaultNamespace(args[0]));
                var held = item == Items.AIR ? ItemStack.EMPTY : new ItemStack(item);
                player.setItemInHand(hand, held);
                var food = player.getFoodData();
                food.setFoodLevel(action.endsWith(":full") ? 20 : 10);
                food.setSaturation(0);
                var face = switch (args.length > 1 ? args[1] : "") {
                    case "east" -> Direction.EAST;
                    case "north" -> Direction.NORTH;
                    case "down" -> Direction.DOWN;
                    default -> Direction.UP;
                };
                double height = action.contains(":low") ? .25 : .75;
                double offset = action.contains(":edge") ? -.375 : 0;
                var hit = new BlockHitResult(Vec3.atBottomCenterOf(pos).add(offset, height, 0), face, pos, false);
                var result = player.gameMode.useItemOn(player, world, held, hand, hit);
                if (state.is(Blocks.JUKEBOX)) {
                    for (Entity entity : world.getAllEntities()) {
                        if (entity instanceof ItemEntity && entity.tickCount == 0) {
                            var cell = entity.blockPosition();
                            Recorder.line("eject " + cell.getX() + " " + cell.getY() + " " + cell.getZ());
                        }
                    }
                }
                var after = player.getItemInHand(hand);
                Recorder.line("u " + result.consumesAction() + " " + food.getFoodLevel() + " "
                    + food.getSaturationLevel() + " " + BuiltInRegistries.ITEM.getKey(after.getItem()).getPath()
                    + " " + after.getDamageValue()
                    + " " + BuiltInRegistries.ITEM.getKey(inventory.getItem(0).getItem()).getPath());
            }
        }
    }

    static void apply(net.minecraft.server.MinecraftServer server, ServerLevel world, Player[] viewers,
                      Layout layout, Action action) {
        Player player = viewers[0];
        switch (action.kind()) {
            case "walk" -> {
                var at = action.min();
                viewers[0] = visitor(world);
                double height = world.getBlockState(at).isAir() ? 0 : 0.0625;
                viewers[0].setPos(at.getX() + .5, at.getY() + height, at.getZ() + .5);
                viewers[0].setOnGround(true);
            }
            case "stride" -> player.move(net.minecraft.world.entity.MoverType.SELF, new Vec3(.25, -.08, 0));
            case "stand" -> {
                world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
                var guest = visitor(world);
                var at = action.min();
                double y = at.getY() - (world.getBlockState(at.below()).is(net.minecraft.world.level.block.Blocks.HONEY_BLOCK) ? 0.0625 : 0);
                guest.setPos(at.getX() + 0.5, y, at.getZ() + 0.5);
                guest.setOnGround(true);
                world.addNewPlayer(guest);
            }
            case "set" -> {
                for (BlockPos pos : BlockPos.betweenClosed(action.min(), action.max())) {
                    world.setBlock(pos, action.state(), Block.UPDATE_ALL);
                }
            }
            case "place" -> {
                // The state a builder would get: shaped by what is around it.
                for (BlockPos pos : BlockPos.betweenClosed(action.min(), action.max())) {
                    world.setBlock(pos, Block.updateFromNeighbourShapes(action.state(), world, pos), Block.UPDATE_ALL);
                }
            }
            case "emit" -> {
                var parts = action.text().split(":")[0].split("@");
                var name = net.minecraft.resources.Identifier.withDefaultNamespace(parts[0]);
                var event = BuiltInRegistries.GAME_EVENT.get(name).orElseThrow();
                var at = Vec3.atCenterOf(action.min());
                if (parts.length == 2) {
                    var off = parts[1].split(",");
                    at = Vec3.atLowerCornerOf(action.min()).add(Double.parseDouble(off[0]),
                        Double.parseDouble(off[1]), Double.parseDouble(off[2]));
                }
                player.setShiftKeyDown(action.text().endsWith(":sneak"));
                var context = action.text().endsWith(":affected")
                    ? net.minecraft.world.level.gameevent.GameEvent.Context.of(player, world.getBlockState(action.min()))
                    : net.minecraft.world.level.gameevent.GameEvent.Context.of(player);
                world.gameEvent(event, at, context);
                player.setShiftKeyDown(false);
            }
            case "touch" -> contact(world, (ServerPlayer) viewers[2], action.min(), action.text());
            case "use" -> {
                var pos = action.min();
                var hit = new BlockHitResult(Vec3.atCenterOf(pos), Direction.UP, pos, false);
                world.getBlockState(pos).useWithoutItem(world, player, hit);
            }
            case "open", "close" -> {
                var chest = (net.minecraft.world.Container) world.getBlockEntity(action.min());
                var viewer = viewers[Integer.parseInt(action.text())];
                if (action.kind().equals("open")) chest.startOpen(viewer);
                else chest.stopOpen(viewer);
            }
            case "book" -> {
                var pos = action.min();
                var book = new ItemStack(Items.WRITABLE_BOOK);
                var pages = java.util.Collections.nCopies(Integer.parseInt(action.text()), Filterable.passThrough("a"));
                book.set(DataComponents.WRITABLE_BOOK_CONTENT, new WritableBookContent(pages));
                LecternBlock.tryPlaceBook(player, world, pos, world.getBlockState(pos), book);
            }
            case "button" -> {
                var desk = (LecternBlockEntity) world.getBlockEntity(action.min());
                desk.createMenu(1, player.getInventory(), player).clickMenuButton(player, Integer.parseInt(action.text()));
            }
            case "reload" -> {
                var pos = action.min();
                var saved = world.getBlockEntity(pos).saveWithFullMetadata(world.registryAccess());
                world.removeBlockEntity(pos);
                world.setBlockEntity(net.minecraft.world.level.block.entity.BlockEntity.loadStatic(
                    pos, world.getBlockState(pos), saved, world.registryAccess()));
            }
            case "cmd" -> {
                Recorder.ours = true;
                server.getCommands().performPrefixedCommand(
                    server.createCommandSourceStack().withSuppressedOutput(), action.text());
                Recorder.ours = false;
            }
            default -> throw new IllegalArgumentException(action.kind());
        }
    }

    static void brewing(ServerLevel world, Player viewer, BlockPos pos, int tick) {
        var stand = world.getBlockEntity(pos);
        var saved = stand.saveWithoutMetadata(world.registryAccess());
        var row = new StringBuilder("b");
        for (var key : List.of("BrewTime", "total_brew_time", "Fuel", "total_fuel")) {
            row.append(" ").append(saved.getIntOr(key, -1));
        }
        var inventory = (net.minecraft.world.Container) stand;
        for (int i = 0; i < inventory.getContainerSize(); ++i) {
            var stack = inventory.getItem(i);
            if (stack.isEmpty()) continue;
            row.append(" ").append(i).append("=").append(stack.getItem()).append("*").append(stack.getCount());
            var contents = stack.get(DataComponents.POTION_CONTENTS);
            if (contents != null && contents.potion().isPresent()) {
                row.append("/").append(contents.potion().get().unwrapKey().orElseThrow().identifier());
            }
        }
        Recorder.line(row.toString());
        if (tick == 2) {
            var menu = ((net.minecraft.world.MenuProvider) stand).createMenu(1, viewer.getInventory(), viewer);
            for (var item : List.of(Items.DIRT, Items.STONE, Items.GLASS_BOTTLE, Items.SUGAR, Items.BLAZE_POWDER)) {
                for (int slot = 0; slot < 5; slot++) {
                    Recorder.line("slot " + item + " " + slot + " " + menu.getSlot(slot).mayPlace(new ItemStack(item)));
                }
            }
            menu.addSlotListener(new net.minecraft.world.inventory.ContainerListener() {
                public void slotChanged(net.minecraft.world.inventory.AbstractContainerMenu m, int i, ItemStack stack) {}
                public void dataChanged(net.minecraft.world.inventory.AbstractContainerMenu m, int i, int value) {
                    Recorder.line("property " + i + " " + value);
                }
            });
        }
    }

    // The same solid can be partitioned into different boxes.
    static int shapeHash(List<net.minecraft.world.phys.AABB> boxes) {
        var cells = new java.util.BitSet();
        for (var box : boxes)
            for (int x = (int)(16 * box.minX); x < 16 * box.maxX; x++)
                for (int y = (int)(16 * box.minY); y < 16 * box.maxY; y++)
                    for (int z = (int)(16 * box.minZ); z < 16 * box.maxZ; z++)
                        cells.set(((x + 16) * 48 + y + 16) * 48 + z + 16);
        return cells.stream().reduce(1, (hash, cell) -> hash * 31 + cell);
    }

    static void moving(ServerLevel world, Layout layout) {
        var found = new ArrayList<PistonMovingBlockEntity>();
        int[] bounds = layout.bounds();
        for (int x = bounds[0] >> 4; x <= (bounds[2] >> 4); x++) {
            for (int z = bounds[1] >> 4; z <= (bounds[3] >> 4); z++) {
                for (var entity : world.getChunk(x, z).getBlockEntities().values()) {
                    if (entity instanceof PistonMovingBlockEntity piston && Recorder.inside(piston.getBlockPos())) {
                        found.add(piston);
                    }
                }
            }
        }
        found.sort(Comparator.comparing((PistonMovingBlockEntity piston) -> piston.getBlockPos().getY())
            .thenComparing(piston -> piston.getBlockPos().getZ())
            .thenComparing(piston -> piston.getBlockPos().getX()));
        for (var piston : found) {
            if (layout.name().startsWith("stroke_")) {
                var pos = piston.getBlockPos();
                var shape = world.getBlockState(pos).getCollisionShape(world, pos);
                var saved = piston.saveWithoutMetadata(world.registryAccess());
                Recorder.line("b " + Recorder.at(pos) + " " + saved.getFloatOr("progress", -1f)
                    + " " + shapeHash(shape.toAabbs()));
            }
            Recorder.line("m " + Recorder.at(piston.getBlockPos()) + " " + Block.getId(piston.getMovedState())
                + " " + piston.getDirection().getName() + " " + piston.isExtending() + " "
                + piston.isSourcePiston() + " " + piston.getProgress(1.0F));
        }
    }

    /** What each command block and cart would save, without the time in its last output. */
    static void commandBlocks(ServerLevel world, Layout layout) {
        int[] bounds = layout.bounds();
        for (int y = layout.bottom(); y <= layout.top(); y++)
            for (int z = bounds[1]; z <= bounds[3]; z++)
                for (int x = bounds[0]; x <= bounds[2]; x++) {
                    var pos = new BlockPos(x, layout.y() + y, z);
                    var state = world.getBlockState(pos);
                    var entity = world.getBlockEntity(pos);
                    if (entity == null) continue;
                    var saved = entity.saveWithoutMetadata(world.registryAccess());
                    if (saved.contains("SuccessCount")) commandRow(world, Recorder.at(pos), saved);
                    else if (state.is(Blocks.COMPARATOR))
                        Recorder.line("out " + Recorder.at(pos) + " " + saved.getIntOr("OutputSignal", -1));
                }
        for (Entity entity : world.getAllEntities()) {
            if (entity.getType() != EntityTypes.COMMAND_BLOCK_MINECART) continue;
            var saved = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                net.minecraft.util.ProblemReporter.DISCARDING, world.registryAccess());
            entity.saveWithoutId(saved);
            commandRow(world, "cart", saved.buildResult());
        }
    }

    static void commandRow(ServerLevel world, String at, net.minecraft.nbt.CompoundTag saved) {
        var row = new StringBuilder("k " + at);
        for (var key : List.of("auto", "powered", "conditionMet", "TrackOutput", "UpdateLastExecution"))
            row.append(" ").append(saved.getByteOr(key, (byte) -1));
        row.append(" ").append(saved.getIntOr("SuccessCount", -1)).append(" ");
        long last = saved.getLongOr("LastExecution", -1);
        row.append(last == -1 ? "never" : world.getGameTime() - last);
        if (saved.contains("LastOutput")) {
            var ops = world.registryAccess().createSerializationContext(net.minecraft.nbt.NbtOps.INSTANCE);
            var text = net.minecraft.network.chat.ComponentSerialization.CODEC.parse(ops, saved.get("LastOutput")).getOrThrow();
            row.append(" ").append(text.getString().replaceFirst("^\\[\\d\\d:\\d\\d:\\d\\d\\]", "[time]"));
        }
        Recorder.line(row.toString());
    }

    static String contents(ItemStack stack) {
        var inventory = stack.get(DataComponents.CONTAINER);
        if (inventory == null) return "";
        var result = new StringBuilder();
        var items = inventory.itemCopies().toList();
        for (int i = 0; i < items.size(); i++) {
            var item = items.get(i);
            if (!item.isEmpty()) result.append(" ").append(i).append(":")
                .append(BuiltInRegistries.ITEM.getKey(item.getItem()).getPath()).append("x").append(item.getCount());
        }
        return result.toString();
    }

    static void entities(ServerLevel world, Layout layout) {
        var lines = new ArrayList<String>();
        for (Entity entity : world.getAllEntities()) {
            if (layout.name().startsWith("stroke_")) {
                var v = entity.getDeltaMovement();
                if (entity instanceof Player) lines.add("g " + entity.onGround());
                if (entity instanceof PrimedTnt tnt) lines.add("f " + tnt.getFuse());
                lines.add("v " + BuiltInRegistries.ENTITY_TYPE.getKey(entity.getType()).getPath()
                    + " " + entity.getX() + " " + (entity.getY() - layout.y()) + " " + entity.getZ()
                    + " " + v.x + " " + v.y + " " + v.z);
                continue;
            }
            if (entity instanceof Player) continue;
            String extra = switch (entity) {
                case PrimedTnt tnt -> " fuse=" + tnt.getFuse();
                case ItemEntity item -> " " + BuiltInRegistries.ITEM.getKey(item.getItem().getItem()).getPath()
                    + "x" + item.getItem().getCount() + contents(item.getItem());
                case FallingBlockEntity falling -> " state=" + Block.getId(falling.getBlockState());
                default -> "";
            };
            if (layout.name().equals("shulker_colours") && entity instanceof ItemEntity drop) {
                var stack = drop.getItem();
                var ops = world.registryAccess().createSerializationContext(net.minecraft.nbt.NbtOps.INSTANCE);
                var tag = (net.minecraft.nbt.CompoundTag) ItemStack.CODEC.encodeStart(ops, stack).getOrThrow();
                var components = tag.getCompoundOrEmpty("components");
                if (stack.has(DataComponents.CUSTOM_NAME)) extra += " name=" + stack.get(DataComponents.CUSTOM_NAME).getString();
                if (stack.has(DataComponents.LOCK)) extra += " lock=" + components.getCompoundOrEmpty("minecraft:lock").getStringOr("items", "?");
                if (stack.has(DataComponents.CONTAINER_LOOT)) {
                    var loot = components.getCompoundOrEmpty("minecraft:container_loot");
                    extra += " loot=" + loot.getStringOr("loot_table", "?") + "/" + loot.getLongOr("seed", 0);
                }
            }
            if (layout.name().startsWith("transfer_") || layout.name().startsWith("cart_") || layout.name().startsWith("craft_")) {
                var saved = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                    net.minecraft.util.ProblemReporter.DISCARDING, world.registryAccess());
                entity.saveWithoutId(saved);
                var nbt = saved.buildResult();
                if (nbt.contains("fuse")) extra += " fuse=" + nbt.getIntOr("fuse", -1);
                if (nbt.contains("Enabled")) extra += " enabled=" + nbt.getBooleanOr("Enabled", false);
                if (entity instanceof net.minecraft.world.Container storage) {
                    for (int slot = 0; slot < storage.getContainerSize(); slot++) {
                        var item = storage.getItem(slot);
                        if (!item.isEmpty()) extra += " " + slot + ":" + item.getItem() + "x" + item.getCount();
                    }
                }
            }
            lines.add("n " + BuiltInRegistries.ENTITY_TYPE.getKey(entity.getType()).getPath() + " "
                + entity.getX() + " " + (entity.getY() - layout.y()) + " " + entity.getZ() + extra);
        }
        lines.sort(Comparator.naturalOrder());
        lines.forEach(Recorder::line);
    }

    static void dumpTicks(ServerLevel world, Layout layout, int tick) {
        for (int x = -RADIUS; x <= RADIUS; x++) {
            for (int z = -RADIUS; z <= RADIUS; z++) {
                var ticks = (LevelChunkTicks<?>) world.getChunk(x, z).getBlockTicks();
                ticks.getAll()
                    .filter(entry -> Recorder.inside(entry.pos()))
                    .sorted(Comparator.comparingLong(ScheduledTick::subTickOrder))
                    .forEach(entry -> System.out.printf("pending %s %d %s due=%d priority=%s order=%d%n",
                        layout.name(), tick, Recorder.at(entry.pos()),
                        entry.triggerTick() - world.getGameTime(), entry.priority(), entry.subTickOrder()));
            }
        }
    }

    static List<Layout> layouts(Path path) throws Exception {
        var layouts = new ArrayList<Layout>();
        Layout layout = null;
        for (String line : Files.readAllLines(path)) {
            line = line.strip();
            if (line.isEmpty() || line.startsWith("#")) continue;
            var fields = line.split("\\s+");
            if (fields[0].equals("case")) {
                int[] bounds = {0, 0, 15, 15};
                for (int i = 0; i < 4 && fields.length == 10; i++) bounds[i] = number(fields, 6 + i);
                layout = new Layout(fields[1], number(fields, 2), number(fields, 3),
                    number(fields, 4), number(fields, 5), bounds, new ArrayList<>());
                layouts.add(layout);
                continue;
            }
            var when = fields[0].split("%");
            int tick = Integer.parseInt(when[0]);
            int period = when.length == 2 ? Integer.parseInt(when[1]) : 0;
            if (fields[1].equals("restart") || fields[1].equals("unload") || fields[1].equals("stride")) {
                layout.actions().add(new Action(tick, period, fields[1], null, null, null, null));
            } else if (fields[1].equals("walk") || fields[1].equals("stand") || fields[1].equals("use") || fields[1].equals("reload")) {
                var pos = position(fields, 2, layout.y());
                layout.actions().add(new Action(tick, period, fields[1], pos, pos, null, null));
            } else if (List.of("book", "button", "open", "close", "touch", "emit").contains(fields[1])) {
                var pos = position(fields, 2, layout.y());
                layout.actions().add(new Action(tick, period, fields[1], pos, pos, null, fields[5]));
            } else if (fields[1].equals("data")) {
                var pos = position(fields, 2, layout.y());
                String command = "data merge block " + pos.getX() + " " + pos.getY() + " " + pos.getZ() + " " + fields[5];
                layout.actions().add(new Action(tick, period, "cmd", null, null, null, command));
            } else if (fields[1].equals("items")) {
                var pos = position(fields, 2, layout.y());
                String command = "item replace block " + pos.getX() + " " + pos.getY() + " " + pos.getZ()
                    + " container." + fields[5] + " with " + fields[6] + " " + fields[7];
                layout.actions().add(new Action(tick, period, "cmd", pos, pos, null, command));
            } else if (fields[1].equals("rule")) {
                layout.actions().add(new Action(tick, period, "cmd", null, null, null,
                    "gamerule " + fields[2] + " " + fields[3]));
            } else if (fields[1].equals("run")) {
                // `~` coordinates count from the layout's corner.
                String command = "execute positioned 0.0 " + layout.y() + ".0 0.0 run " + line.split("\\s+", 3)[2];
                layout.actions().add(new Action(tick, period, "cmd", null, null, null, command));
            } else if (fields[1].equals("kill")) {
                layout.actions().add(new Action(tick, period, "cmd", null, null, null, "kill @e[type=!player]"));
            } else if (fields[1].equals("time")) {
                layout.actions().add(new Action(tick, period, "cmd", null, null, null, "time set " + fields[2]));
            } else if (fields[1].equals("weather")) {
                layout.actions().add(new Action(tick, period, "cmd", null, null, null, "weather " + fields[2]));
            } else if (fields[1].equals("summon")) {
                // The height is relative, like every other one in a layout.
                double y = layout.y() + Double.parseDouble(fields[4]);
                String rest = fields.length > 6 ? " " + String.join(" ", List.of(fields).subList(6, fields.length)) : "";
                String command = "summon " + fields[2] + " " + fields[3] + " " + y + " " + fields[5] + rest;
                layout.actions().add(new Action(tick, period, "cmd", null, null, null, command));
            } else {
                int first = fields[1].equals("place") ? 2 : 1;
                var min = position(fields, first, layout.y());
                var max = fields.length == first + 7 ? position(fields, first + 3, layout.y()) : min;
                var state = BlockStateParser.parseForBlock(BuiltInRegistries.BLOCK, fields[fields.length - 1], false)
                    .blockState();
                layout.actions().add(new Action(tick, period, first == 2 ? "place" : "set", min, max, state, null));
            }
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
