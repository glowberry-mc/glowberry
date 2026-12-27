import com.mojang.authlib.GameProfile;
import com.mojang.brigadier.CommandDispatcher;
import com.mojang.brigadier.tree.CommandNode;
import com.mojang.brigadier.tree.RootCommandNode;
import net.minecraft.commands.Commands;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.commands.CommandSourceStack;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.List;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.ListTag;
import net.minecraft.nbt.NbtIo;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.Connection;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.*;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.storage.LevelStorageSource;

/** Capture per-viewer scoreboard updates and saved data. */
public final class ScoreboardProbe {
    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var mode = args.length > 0 ? args[0] : "";
            boolean isRestart = mode.equals("time-clocks-restart");
            if (!isRestart) {
                var file = Path.of("worlds/scoreboard/data/minecraft/scoreboard.dat");
                java.nio.file.Files.createDirectories(file.getParent());
                var dangling = new CompoundTag();
                dangling.putString("Name", "orphan");
                dangling.putString("Objective", "missing");
                dangling.putInt("Score", 9);
                var scores = new ListTag();
                scores.add(dangling);
                var data = new CompoundTag();
                data.put("PlayerScores", scores);
                var root = new CompoundTag();
                root.putInt("DataVersion", SharedConstants.getCurrentVersion().dataVersion().version());
                root.put("data", data);
                NbtIo.writeCompressed(root, file);
            }
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("scoreboard");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            var outPath = isRestart ? "restart.tsv" : "vanilla.tsv";
            try (var out = new PrintWriter(outPath)) {
                var probe = new ScoreboardProbe(out, server.overworld(),
                    mode.equals("time-clocks") || mode.equals("sleep-clock") || isRestart);
                if (isRestart) {
                    probe.timeClocksAfterRestart();
                } else {
                    probe.run(mode);
                }
                if (mode.equals("time-clocks") || isRestart) {
                    server.saveEverything(false, true, true);
                    server.close();
                    dumpSavedClocks(out, isRestart ? "saved-after-restart" : "saved-before-restart");
                    server = null;
                }
            }
            if (server != null) server.close();
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    private final PrintWriter out;
    private boolean audiences, feedback, sound;
    private final ServerLevel world;
    private final RegistryFriendlyByteBuf buffer;
    private final boolean recordSetTime;

    private ScoreboardProbe(PrintWriter out, ServerLevel world, boolean recordSetTime) {
        this.out = out;
        this.world = world;
        this.recordSetTime = recordSetTime;
        buffer = new RegistryFriendlyByteBuf(Unpooled.buffer(), world.registryAccess());
    }

    private static void dumpSavedClocks(PrintWriter out, String label) throws Exception {
        var clocksFile = Path.of("worlds/scoreboard/data/minecraft/world_clocks.dat");
        if (java.nio.file.Files.exists(clocksFile)) {
            var nbt = NbtIo.readCompressed(clocksFile, net.minecraft.nbt.NbtAccounter.unlimitedHeap());
            out.println(label + "\tworld_clocks.dat\t" + nbt.get("data"));
        } else {
            out.println(label + "\tworld_clocks.dat\tMISSING");
        }
        var levelFile = Path.of("worlds/scoreboard/level.dat");
        if (java.nio.file.Files.exists(levelFile)) {
            var nbt = NbtIo.readCompressed(levelFile, net.minecraft.nbt.NbtAccounter.unlimitedHeap());
            var data = nbt.getCompoundOrEmpty("Data");
            var timeKeys = new java.util.TreeMap<String, String>();
            for (String key : data.keySet()) {
                String lower = key.toLowerCase(java.util.Locale.ROOT);
                if (lower.contains("time") || lower.contains("clock") || lower.contains("day")) {
                    timeKeys.put(key, String.valueOf(data.get(key)));
                }
            }
            out.println(label + "\tlevel.dat\t" + timeKeys);
        }
    }

    private ServerPlayer reader(String name) {
        var server = world.getServer();
        var profile = new GameProfile(new UUID(0, name.equals("witness") ? 2 : 1), name);
        var player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
        var connection = new Connection(PacketFlow.SERVERBOUND) {
            @Override public <T extends net.minecraft.network.PacketListener> void setupInboundProtocol(
                net.minecraft.network.ProtocolInfo<T> protocol, T listener) {}
            @Override public void flushChannel() {}
            @Override public boolean isConnected() { return true; }
            @Override public void send(Packet<?> packet, io.netty.channel.ChannelFutureListener listener, boolean flush) {
                if (feedback) {
                    buffer.clear();
                    if (packet instanceof ClientboundLevelParticlesPacket p) ClientboundLevelParticlesPacket.STREAM_CODEC.encode(buffer, p);
                    if (packet instanceof ClientboundStopSoundPacket p) ClientboundStopSoundPacket.STREAM_CODEC.encode(buffer, p);
                    if (sound && packet instanceof ClientboundSoundPacket p) {
                        ClientboundSoundPacket.STREAM_CODEC.encode(buffer, p);
                        buffer.writerIndex(buffer.writerIndex() - Long.BYTES); // Random sound seed.
                    }
                    if (buffer.isReadable()) {
                        out.println("wire\t" + name + "\t" + packet.type().id().getPath() + "\t" + ByteBufUtil.hexDump(buffer));
                        return;
                    }
                }
                if (audiences) {
                    var text = switch (packet) {
                        case ClientboundSystemChatPacket p -> p.content().getString();
                        case ClientboundSetTitleTextPacket p -> p.text().getString();
                        case ClientboundSetSubtitleTextPacket p -> p.text().getString();
                        case ClientboundSetActionBarTextPacket p -> p.text().getString();
                        case ClientboundClearTitlesPacket p -> Boolean.toString(p.shouldResetTimes());
                        case ClientboundSetTitlesAnimationPacket p -> "";
                        case ClientboundStopSoundPacket p -> "";
                        case ClientboundSoundPacket p -> "";
                        case ClientboundLevelParticlesPacket p -> "";
                        default -> null;
                    };
                    if (text != null) out.println("saw\t" + name + "\t" + packet.type().id().getPath() + "\t" + text);
                    return;
                }
                buffer.clear();
                if (packet instanceof ClientboundInitializeBorderPacket value) ClientboundInitializeBorderPacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundSetBorderCenterPacket value) ClientboundSetBorderCenterPacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundSetBorderSizePacket value) ClientboundSetBorderSizePacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundSetBorderLerpSizePacket value) ClientboundSetBorderLerpSizePacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundSetBorderWarningDelayPacket value) ClientboundSetBorderWarningDelayPacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundSetBorderWarningDistancePacket value) ClientboundSetBorderWarningDistancePacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundSetObjectivePacket value) ClientboundSetObjectivePacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundSetDisplayObjectivePacket value) ClientboundSetDisplayObjectivePacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundSetScorePacket value) ClientboundSetScorePacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundResetScorePacket value) ClientboundResetScorePacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundSetPlayerTeamPacket value) ClientboundSetPlayerTeamPacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundTrackedWaypointPacket value) ClientboundTrackedWaypointPacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundBossEventPacket value) ClientboundBossEventPacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundSystemChatPacket value) ClientboundSystemChatPacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundDisguisedChatPacket value) ClientboundDisguisedChatPacket.STREAM_CODEC.encode(buffer, value);
                if (recordSetTime && packet instanceof ClientboundSetTimePacket value) ClientboundSetTimePacket.STREAM_CODEC.encode(buffer, value);
                if (buffer.isReadable()) out.println(name + "\t" + packet.type() + "\t" + ByteBufUtil.hexDump(buffer));
            }
        };
        player.setPos(0.5, 140, 2.5);
        server.getPlayerList().placeNewPlayer(connection, player, CommonListenerCookie.createInitial(profile, false));
        player.setGameMode(GameType.SURVIVAL);
        player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        return player;
    }

    private void awaitChunk() throws Exception {
        world.setChunkForced(0, 0, true);
        var tasks = GameTestServer.class.getDeclaredMethod("waitUntilNextTick");
        tasks.setAccessible(true);
        var clock = net.minecraft.server.MinecraftServer.class.getDeclaredField("tickCount");
        clock.setAccessible(true);
        var poll = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        long deadline = System.nanoTime() + 90_000_000_000L;
        while (!world.areEntitiesActuallyLoadedAndTicking(new net.minecraft.world.level.ChunkPos(0, 0))) {
            tasks.invoke(world.getServer());
            clock.setInt(world.getServer(), clock.getInt(world.getServer()) + 1);
            for (int i = 0; i < 256 && (boolean)poll.invoke(world.getServer()); i++) {}
            for (int task = 0; task < 64 && world.getChunkSource().pollTask(); task++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Fixture chunk never started ticking");
        }
    }

    private void tickWholeServer(boolean record) throws Exception {
        if (record) out.println("tick");
        var server = world.getServer();
        var tick = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("tickServer", java.util.function.BooleanSupplier.class);
        tick.setAccessible(true);
        tick.invoke(server, (java.util.function.BooleanSupplier) () -> true);
    }

    private void recordDetectorsAndSky(String tag, net.minecraft.core.BlockPos normalPos, net.minecraft.core.BlockPos invPos) {
        var normal = world.getBlockState(normalPos);
        var inv = world.getBlockState(invPos);
        int np = normal.hasProperty(net.minecraft.world.level.block.DaylightDetectorBlock.POWER)
                ? normal.getValue(net.minecraft.world.level.block.DaylightDetectorBlock.POWER) : -1;
        int ip = inv.hasProperty(net.minecraft.world.level.block.DaylightDetectorBlock.POWER)
                ? inv.getValue(net.minecraft.world.level.block.DaylightDetectorBlock.POWER) : -1;
        out.printf("state\t%s\tgame=%d\tsky=%d\tnormal=%d\tinv=%d%n",
                tag, world.getGameTime(), world.getSkyDarken(), np, ip);
    }

    private void timeClocks(ServerPlayer alice, CommandSourceStack source,
                            CommandDispatcher<CommandSourceStack> dispatcher,
                            ClientboundCommandsPacket.NodeInspector<CommandSourceStack> inspector) throws Exception {
        var server = world.getServer();
        var cmds = server.getCommands();

        // 1. Command tree for /time at each permission level (0..=4) + completions.
        var root = dispatcher.getRoot();
        root.getChildren().removeIf(node -> !node.getName().equals("time"));
        int level = 0;
        for (var permissions : List.of(LevelBasedPermissionSet.ALL, LevelBasedPermissionSet.MODERATOR,
                LevelBasedPermissionSet.GAMEMASTER, LevelBasedPermissionSet.ADMIN, LevelBasedPermissionSet.OWNER)) {
            var sender = source.withPermission(permissions);
            buffer.clear();
            var visible = root.getChild("time").canUse(sender) ? root : new RootCommandNode<CommandSourceStack>();
            ClientboundCommandsPacket.STREAM_CODEC.encode(buffer, new ClientboundCommandsPacket(visible, inspector));
            out.println("time-tree\t" + level + "\t" + ByteBufUtil.hexDump(buffer));
            level++;
        }
        // Align gameTime to a multiple of 20 and reset both clocks to 0 so two
        // recordings share the exact same detector/sync beat.
        while (world.getGameTime() % 20 != 0) {
            tickWholeServer(false);
        }
        var silent = source.withSuppressedOutput().withCallback((ok, value) -> {});
        cmds.performPrefixedCommand(silent, "time of minecraft:overworld set 0");
        cmds.performPrefixedCommand(silent, "time of minecraft:the_end set 0");

        var tracked = source.withCallback((ok, value) -> out.println("outcome\t" + ok + "\t" + value));

        for (String setup : List.of(
                "gamerule advance_weather false",
                "weather clear 100000",
                "fill 2 140 2 3 160 2 air",
                "setblock 2 139 2 stone",
                "setblock 3 139 2 stone",
                "setblock 2 140 2 daylight_detector[inverted=false]",
                "setblock 3 140 2 daylight_detector[inverted=true]")) {
            out.println("setup\t" + setup);
            cmds.performPrefixedCommand(silent, setup);
        }
        var normalPos = new net.minecraft.core.BlockPos(2, 140, 2);
        var invPos = new net.minecraft.core.BlockPos(3, 140, 2);

        // 2. Commands in Overworld, Nether, End, and `of <clock>`.
        for (String command : List.of(
                // Overworld set / markers / ids / non-command markers / unknown
                "time set 0",
                "time set 0",
                "time set -1",
                "time set day",
                "time set minecraft:day",
                "time set noon",
                "time set minecraft:noon",
                "time set night",
                "time set midnight",
                "time set wake_up_from_sleep",
                "time set minecraft:wake_up_from_sleep",
                "time set roll_village_siege",
                "time set minecraft:roll_village_siege",
                "time set bogus",
                "time set minecraft:bogus",
                "time set 25000",
                "time set minecraft:day",
                "time set 25001",
                "time set minecraft:day",
                // Query all timelines + repetition(s)
                "time set 0",
                "time query time",
                "time query gametime",
                "time query day",
                "time query minecraft:day",
                "time query day repetition",
                "time query day repetitions",
                "time query minecraft:day repetition",
                "time query minecraft:day repetitions",
                "time query moon",
                "time query minecraft:moon",
                "time query moon repetition",
                "time query moon repetitions",
                "time query early_game",
                "time query minecraft:early_game",
                "time query early_game repetition",
                "time query early_game repetitions",
                "time query villager_schedule",
                "time query minecraft:villager_schedule",
                "time query villager_schedule repetition",
                "time query villager_schedule repetitions",
                "time query bogus",
                "time query minecraft:bogus",
                // Query at boundary values and > 2^31
                "time set 23999",
                "time query day",
                "time query day repetition",
                "time set 24000",
                "time query day",
                "time query day repetition",
                "time query moon",
                "time query moon repetition",
                "time set 192000",
                "time query day",
                "time query day repetition",
                "time query moon",
                "time query moon repetition",
                "time query early_game",
                "time query early_game repetition",
                "time set 2147483647",
                "time add 2147483647",
                "time query time",
                "time query day",
                "time query day repetition",
                "time query moon",
                "time query moon repetition",
                "time query early_game",
                "time query early_game repetition",
                // Add edge cases
                "time set 100",
                "time add 0",
                "time add 50",
                "time add -30",
                "time add -500",
                "time query time",
                // Pause, resume, rate
                "time set 1000",
                "time resume",
                "time pause",
                "time pause",
                "time set 2000",
                "time add 100",
                "time rate 2",
                "time rate 2.0",
                "time resume",
                "time resume",
                "time rate 1",
                "time rate 1.0",
                "time rate 0.5",
                "time rate 0",
                "time rate -1",
                "time rate 1000",
                "time rate 1000.0",
                "time rate 1001",
                "time rate 1",
                // gamerule advance_time interaction
                "gamerule advance_time false",
                "time pause",
                "time resume",
                "time rate 2",
                "time set 3000",
                "time add 50",
                "gamerule advance_time true",
                "time rate 1",
                // `time of <clock>`
                "time of minecraft:overworld query time",
                "time of overworld query time",
                "time of minecraft:overworld set 4000",
                "time of minecraft:overworld set day",
                "time of minecraft:overworld add 100",
                "time of minecraft:overworld query day",
                "time of minecraft:overworld query day repetition",
                "time of minecraft:overworld query gametime",
                "time of minecraft:overworld pause",
                "time of minecraft:overworld resume",
                "time of minecraft:overworld rate 2",
                "time of minecraft:overworld rate 1",
                "time of minecraft:the_end query time",
                "time of the_end set 500",
                "time of minecraft:the_end set 500",
                "time of minecraft:the_end add 250",
                "time of minecraft:the_end set day",
                "time of minecraft:the_end set minecraft:day",
                "time of minecraft:the_end query day",
                "time of minecraft:the_end query day repetition",
                "time of minecraft:the_end query minecraft:moon",
                "time of minecraft:the_end query gametime",
                "time of minecraft:the_end pause",
                "time of minecraft:the_end pause",
                "time of minecraft:the_end resume",
                "time of minecraft:the_end resume",
                "time of minecraft:the_end rate 3",
                "time of minecraft:the_end rate 3",
                "time of minecraft:the_end rate 1",
                "time of minecraft:bogus query time",
                "time of minecraft:bogus set 0",
                // In the Nether
                "execute in minecraft:the_nether run time set 0",
                "execute in minecraft:the_nether run time set day",
                "execute in minecraft:the_nether run time add 10",
                "execute in minecraft:the_nether run time query time",
                "execute in minecraft:the_nether run time query day",
                "execute in minecraft:the_nether run time query day repetition",
                "execute in minecraft:the_nether run time query gametime",
                "execute in minecraft:the_nether run time pause",
                "execute in minecraft:the_nether run time resume",
                "execute in minecraft:the_nether run time rate 2",
                "execute in minecraft:the_nether run time of minecraft:overworld query time",
                "execute in minecraft:the_nether run time of minecraft:overworld set 6000",
                "execute in minecraft:the_nether run time of minecraft:overworld pause",
                "execute in minecraft:the_nether run time of minecraft:overworld resume",
                "execute in minecraft:the_nether run time of minecraft:the_end query time",
                "execute in minecraft:the_nether run time of minecraft:the_end set 800",
                // In the End
                "execute in minecraft:the_end run time query time",
                "execute in minecraft:the_end run time query gametime",
                "execute in minecraft:the_end run time query day",
                "execute in minecraft:the_end run time query day repetition",
                "execute in minecraft:the_end run time set 0",
                "execute in minecraft:the_end run time set 500",
                "execute in minecraft:the_end run time set 500",
                "execute in minecraft:the_end run time set day",
                "execute in minecraft:the_end run time add 100",
                "execute in minecraft:the_end run time add -700",
                "execute in minecraft:the_end run time pause",
                "execute in minecraft:the_end run time pause",
                "execute in minecraft:the_end run time resume",
                "execute in minecraft:the_end run time resume",
                "execute in minecraft:the_end run time rate 2",
                "execute in minecraft:the_end run time rate 1",
                "execute in minecraft:the_end run time of minecraft:overworld query time",
                "execute in minecraft:the_end run time of minecraft:overworld set 6000"
        )) {
            out.println("cmd\t" + command);
            cmds.performPrefixedCommand(tracked, command);
        }

        // 3. Ticking: rate, pause, fractional rates, advance_time, sky_darken, daylight detectors.
        out.println("phase\tticking-rate-pause");
        for (String setup : List.of(
                "time of minecraft:overworld set 11900",
                "time of minecraft:the_end set 100",
                "time of minecraft:overworld rate 1",
                "time of minecraft:the_end rate 1")) {
            out.println("setup\t" + setup);
            cmds.performPrefixedCommand(silent, setup);
        }
        for (int i = 0; i < 5; i++) {
            tickWholeServer(true);
            recordDetectorsAndSky("r1_" + i, normalPos, invPos);
        }
        // Pause overworld while end keeps running
        out.println("cmd\ttime pause");
        cmds.performPrefixedCommand(tracked, "time pause");
        for (int i = 0; i < 5; i++) {
            tickWholeServer(true);
            recordDetectorsAndSky("paused_" + i, normalPos, invPos);
        }
        out.println("cmd\ttime query time");
        cmds.performPrefixedCommand(tracked, "time query time");
        out.println("cmd\ttime of minecraft:the_end query time");
        cmds.performPrefixedCommand(tracked, "time of minecraft:the_end query time");

        // Resume and run at rate 100 across sunset so sky_darken and daylight detectors change fast!
        out.println("cmd\ttime resume");
        cmds.performPrefixedCommand(tracked, "time resume");
        out.println("cmd\ttime rate 100");
        cmds.performPrefixedCommand(tracked, "time rate 100");
        for (int i = 0; i < 25; i++) {
            tickWholeServer(true);
            recordDetectorsAndSky("r100_" + i, normalPos, invPos);
        }
        out.println("cmd\ttime query time");
        cmds.performPrefixedCommand(tracked, "time query time");

        // Fractional rates: 0.3, 1.5, and verify partial_tick accumulation + reset on set/add/rate/pause.
        out.println("phase\tfractional");
        out.println("setup\ttime set 0");
        cmds.performPrefixedCommand(silent, "time set 0");
        out.println("cmd\ttime rate 0.3");
        cmds.performPrefixedCommand(tracked, "time rate 0.3");
        for (int i = 0; i < 12; i++) {
            tickWholeServer(true);
            out.println("cmd\ttime query time");
            cmds.performPrefixedCommand(tracked, "time query time");
        }
        // Check if `time set` or `time add` resets partial_tick, and edge cases when partial_tick > 0.
        out.println("cmd\ttime add 10");
        cmds.performPrefixedCommand(tracked, "time add 10");
        tickWholeServer(true);
        out.println("cmd\ttime query time");
        cmds.performPrefixedCommand(tracked, "time query time");
        // Now total_ticks=13, partial_tick=0.9f. Does `time set 13` fail or succeed?
        out.println("cmd\ttime set 13");
        cmds.performPrefixedCommand(tracked, "time set 13");
        // Does `time add -50` clamping to 0 preserve or reset partial_tick?
        out.println("cmd\ttime add -50");
        cmds.performPrefixedCommand(tracked, "time add -50");
        // Now total_ticks=0, check partial_tick via `time set day` (marker) and `time set 1000`
        out.println("cmd\ttime set day");
        cmds.performPrefixedCommand(tracked, "time set day");
        tickWholeServer(true);
        // Now total_ticks=1000, partial_tick=0.3f: does `time set day` fail (already at marker)?
        out.println("cmd\ttime set day");
        cmds.performPrefixedCommand(tracked, "time set day");
        // Check sky_darken immediately after `time set 18000` before ticking vs after 1 tick.
        out.println("cmd\ttime set 18000");
        cmds.performPrefixedCommand(tracked, "time set 18000");
        recordDetectorsAndSky("after_set_18000_no_tick", normalPos, invPos);
        tickWholeServer(true);
        recordDetectorsAndSky("after_set_18000_1_tick", normalPos, invPos);
        out.println("cmd\ttime set 50");
        cmds.performPrefixedCommand(tracked, "time set 50");
        tickWholeServer(true);
        out.println("cmd\ttime query time");
        cmds.performPrefixedCommand(tracked, "time query time");
        tickWholeServer(true);
        out.println("cmd\ttime query time");
        cmds.performPrefixedCommand(tracked, "time query time");

        // gamerule advance_time false stops both clocks
        out.println("phase\tadvance-time-false");
        for (String setup : List.of(
                "time rate 2",
                "time of minecraft:the_end rate 3")) {
            out.println("setup\t" + setup);
            cmds.performPrefixedCommand(silent, setup);
        }
        out.println("cmd\tgamerule advance_time false");
        cmds.performPrefixedCommand(tracked, "gamerule advance_time false");
        for (int i = 0; i < 4; i++) {
            tickWholeServer(true);
        }
        out.println("cmd\ttime query time");
        cmds.performPrefixedCommand(tracked, "time query time");
        out.println("cmd\ttime of minecraft:the_end query time");
        cmds.performPrefixedCommand(tracked, "time of minecraft:the_end query time");
        out.println("cmd\tgamerule advance_time true");
        cmds.performPrefixedCommand(tracked, "gamerule advance_time true");

        // 4. Prepare non-default state for restart persistence check:
        // Overworld: set 12500, rate 2.5, tick 1 (should be 12502 + partial 0.5), then pause!
        // The End: set 300, rate 0.3, tick 2 (should be 300 + partial 0.6), leave running!
        out.println("phase\tprepare-restart");
        for (String setup : List.of(
                "time of minecraft:overworld set 12500",
                "time of minecraft:overworld rate 2.5",
                "time of minecraft:the_end set 300",
                "time of minecraft:the_end rate 0.3")) {
            out.println("setup\t" + setup);
            cmds.performPrefixedCommand(silent, setup);
        }
        tickWholeServer(true);
        out.println("cmd\ttime pause");
        cmds.performPrefixedCommand(tracked, "time pause");
        tickWholeServer(true);
        out.println("cmd\ttime query time");
        cmds.performPrefixedCommand(tracked, "time query time");
        out.println("cmd\ttime of minecraft:the_end query time");
        cmds.performPrefixedCommand(tracked, "time of minecraft:the_end query time");
        recordDetectorsAndSky("before_restart", normalPos, invPos);
    }

    private void timeClocksAfterRestart() throws Exception {
        out.println("phase\tafter-restart");
        awaitChunk();
        var alice = reader("alice");
        var server = world.getServer();
        var sink = new net.minecraft.commands.CommandSource() {
            public void sendSystemMessage(net.minecraft.network.chat.Component component) {
                buffer.clear();
                ClientboundSystemChatPacket.STREAM_CODEC.encode(buffer, new ClientboundSystemChatPacket(component, false));
                out.println("packet\t" + ByteBufUtil.hexDump(buffer));
                out.println("feedback\t" + component.getString() + "\t" + component);
            }
            public boolean acceptsSuccess() { return true; }
            public boolean acceptsFailure() { return true; }
            public boolean shouldInformAdmins() { return false; }
        };
        var tracked = server.createCommandSourceStack().withSource(sink).withEntity(alice)
                .withPosition(alice.position())
                .withCallback((ok, value) -> out.println("outcome\t" + ok + "\t" + value));
        var cmds = server.getCommands();
        var normalPos = new net.minecraft.core.BlockPos(2, 140, 2);
        var invPos = new net.minecraft.core.BlockPos(3, 140, 2);
        recordDetectorsAndSky("restarted", normalPos, invPos);
        for (String command : List.of(
                "time query time",
                "time of minecraft:the_end query time",
                "time pause",
                "time rate 2.5",
                "time of minecraft:the_end resume",
                "time of minecraft:the_end rate 0.3")) {
            out.println("cmd\t" + command);
            cmds.performPrefixedCommand(tracked, command);
        }
        // Tick twice while overworld still paused and end running at 0.3
        for (int i = 0; i < 3; i++) {
            tickWholeServer(true);
            out.println("cmd\ttime query time");
            cmds.performPrefixedCommand(tracked, "time query time");
            out.println("cmd\ttime of minecraft:the_end query time");
            cmds.performPrefixedCommand(tracked, "time of minecraft:the_end query time");
        }
        // Resume overworld and tick twice (checks if rate 2.5 and partial_tick survived!)
        out.println("cmd\ttime resume");
        cmds.performPrefixedCommand(tracked, "time resume");
        for (int i = 0; i < 3; i++) {
            tickWholeServer(true);
            out.println("cmd\ttime query time");
            cmds.performPrefixedCommand(tracked, "time query time");
            recordDetectorsAndSky("resumed_" + i, normalPos, invPos);
        }
        server.getPlayerList().remove(alice);
    }

    private void timeData(ServerPlayer alice, CommandSourceStack source) {
        var cmds = world.getServer().getCommands();
        var silent = source.withSuppressedOutput().withCallback((ok, value) -> {});
        source = source.withCallback((ok, value) -> out.println("outcome\t" + ok + "\t" + value));

        // Time commands: set (named markers, ticks, units, repeats), add, query,
        // values past 2^31 ticks, and execute store.
        for (String setup : List.of("scoreboard objectives add t dummy")) {
            out.println("setup\t" + setup);
            cmds.performPrefixedCommand(silent, setup);
        }
        for (String command : List.of(
                "time set 0",
                "time set 0",
                "time set day",
                "time set day",
                "time set 1000",
                "time set day",
                "time set noon",
                "time set noon",
                "time set night",
                "time set night",
                "time set midnight",
                "time set midnight",
                "time set 500",
                "time set 500t",
                "time set 10s",
                "time set 10s",
                "time set 2d",
                "time set 2d",
                "time set 0.5d",
                "time set 25000",
                "time set day",
                "time set 25000",
                "time set noon",
                "time query day",
                "time query time",
                "time query gametime",
                "time add 0",
                "time add 100",
                "time add 10s",
                "time add 1d",
                "time add -50",
                "time query day",
                "time query time",
                "time set 0",
                "time query day",
                "time query time",
                "time set 18000",
                "time set day",
                "time query time",
                "time set 1001",
                "time set day",
                "time query time",
                "time set 10",
                "time add -50",
                "time query time",
                "time add -1",
                "time set 2147483647",
                "time query time",
                "time query day",
                "time add 2147483647",
                "time query time",
                "time query day",
                "time set day",
                "time query time",
                "time add -2147483648",
                "time query time",
                "time set 0",
                "time set 1.5",
                "time add 0.5d",
                "time add 0.1",
                "execute store result score alice t run time set 5000",
                "scoreboard players get alice t",
                "execute store result score alice t run time set 5000",
                "scoreboard players get alice t",
                "execute store success score alice t run time set 6000",
                "scoreboard players get alice t",
                "execute store result score alice t run time add 7",
                "scoreboard players get alice t",
                "execute store result score alice t run time query day",
                "scoreboard players get alice t",
                "execute store result score alice t run time set noon",
                "scoreboard players get alice t"
        )) {
            out.println("cmd\t" + command);
            cmds.performPrefixedCommand(source, command);
        }

        // Data get entity: players and non-player entities.
        for (String setup : List.of(
                "summon pig 1 140 2 {NoAI:1b,Tags:[\"probe_pig\"],Health:7.5f}",
                "summon pig 3 140 2 {NoAI:1b,Tags:[\"probe_pig2\"],CustomName:'\"Porky\"'}",
                "summon cow 2 140 2 {NoAI:1b,Tags:[\"probe_cow\"],Age:-120}",
                "summon item_frame 4 140 2 {Tags:[\"probe_frame\"],Facing:1b}",
                "summon pig 6 140 2 {NoAI:1b,Tags:[\"rider\"],Passengers:[{id:\"minecraft:chicken\",NoAI:1b,Tags:[\"seat\"]}]}",
                "summon item 7 140 2 {Item:{id:\"minecraft:stone\",count:3},Tags:[\"drop\"],PickupDelay:32767s,NoGravity:1b}",
                "summon cow 9 140 2 {NoAI:1b,Tags:[\"named\"],CustomName:\"Daisy\"}"
        )) {
            out.println("setup\t" + setup);
            cmds.performPrefixedCommand(silent, setup);
        }
        alice.setPos(0.5, 140.0, 2.5);
        alice.setDeltaMovement(0.0, -0.5, 0.25);
        alice.setOnGround(true);
        alice.setItemInHand(net.minecraft.world.InteractionHand.MAIN_HAND, net.minecraft.world.item.ItemStack.EMPTY);

        out.println("phase\tplayer-empty");
        for (String command : List.of(
                "data get entity @s",
                "data get entity @s SelectedItem",
                "data get entity @s OnGround",
                "data get entity @s Pos",
                "data get entity @s Pos[0]",
                "data get entity @s Pos[1]",
                "data get entity @s Pos[-1]",
                "data get entity @s Pos[5]",
                "data get entity @s Pos[1] 2",
                "data get entity @s Pos[1] 0.5",
                "data get entity @s Motion",
                "data get entity @s Motion[1]",
                "data get entity @s Motion[1] 1",
                "data get entity @s Motion[1] 3",
                "data get entity @s Motion[2] 10",
                "data get entity @s UUID",
                "data get entity @s UUID[0]",
                "data get entity @s UUID[3]",
                "execute if data entity @s UUID[3]",
                "execute if data entity @s UUID[5]",
                "execute if data entity @s {OnGround:1b}",
                "data get entity @s Inventory",
                "data get entity @s abilities.walkSpeed 100",
                "data get entity @s abilities",
                "data get entity @s foodLevel",
                "data get entity @s Health 1.005",
                "data get entity @s Health 0.285",
                "data get entity @s Health -0.001",
                "data get entity @s Health -0",
                "data get entity @s Health 2.675",
                "data get entity @s Health 0.005",
                "data get entity @s Health 1000000000000",
                "data get entity @s Dimension",
                "data get entity @s Air",
                "data get entity @s Fire",
                "data get entity @s playerGameType",
                "data get entity @s DataVersion",
                "data get entity @s EnderItems",
                "data get entity @s SleepTimer",
                "data get entity @s seenCredits",
                "data get entity @s HurtTime",
                "data get entity @s SelectedItemSlot",
                "data get entity @s equipment",
                "data get entity witness Pos",
                "data get entity @s {OnGround:1b}",
                "data get entity @s {OnGround:0b}",
                "data get entity @p Pos[0]",
                "data get entity 00000000-0000-0000-0000-000000000001 Pos[0]",
                "data get entity Notch Pos",
                "data get entity nobody",
                "data get entity @s MissingField",
                "data get entity @s Pos 2",
                "data get entity @s Pos[]",
                "data get entity @s Pos[] 1",
                "data get entity alice OnGround"
        )) {
            out.println("cmd\t" + command);
            cmds.performPrefixedCommand(source, command);
        }

        // Give alice a diamond sword in main hand
        out.println("phase\tplayer-sword");
        alice.setItemInHand(
                net.minecraft.world.InteractionHand.MAIN_HAND,
                new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.DIAMOND_SWORD, 1));
        for (String command : List.of(
                "data get entity @s SelectedItem",
                "data get entity @s SelectedItem.id",
                "data get entity @s SelectedItem.count",
                "data get entity @s SelectedItem.count 5",
                "data get entity @s SelectedItem.id 2",
                "data get entity @s SelectedItem{id:\"minecraft:diamond_sword\"}",
                "data get entity @s SelectedItem{id:\"minecraft:stone\"}",
                "data get entity @s Inventory[{Slot:0b}].id",
                "data get entity @s Inventory[0].count",
                "data get entity @s Inventory[{Slot:0b}]"
        )) {
            out.println("cmd\t" + command);
            cmds.performPrefixedCommand(source, command);
        }

        // Non-player entities, passengers, execute store and selector edge cases
        out.println("phase\tentities");
        for (String command : List.of(
                "data get entity @e[tag=probe_pig,limit=1]",
                "data get entity @e[tag=probe_pig,limit=1] id",
                "data get entity @e[tag=probe_pig,limit=1] Health",
                "data get entity @e[tag=probe_pig,limit=1] Health 2",
                "data get entity @e[tag=probe_pig,limit=1] Health 0.1",
                "data get entity @e[tag=probe_pig,limit=1] Health 0.125",
                "data get entity @e[tag=probe_pig,limit=1] Health 0.126",
                "data get entity @e[tag=probe_pig,limit=1] Health -2",
                "data get entity @e[tag=probe_pig,limit=1] UUID",
                "data get entity @e[tag=probe_pig2,limit=1] Health",
                "data get entity @e[tag=probe_frame,limit=1] Facing",
                "data get entity @e[tag=probe_pig,limit=1] NoAI",
                "data get entity @e[tag=probe_pig,limit=1] Pos",
                "data get entity @e[tag=probe_pig,limit=1] Pos[0]",
                "data get entity @e[tag=probe_pig,limit=1] Pos[0] 10",
                "data get entity @e[tag=probe_pig,limit=1] Tags",
                "data get entity @e[tag=probe_pig,limit=1] Tags[0]",
                "data get entity @e[tag=probe_pig,limit=1] Tags[0] 2",
                "data get entity @e[tag=probe_pig,limit=1] MissingTag",
                "data get entity @e[tag=probe_pig,limit=1] Pos[]",
                "data get entity @e[tag=probe_pig,limit=1] Pos[] 1",
                "data get entity @e[tag=probe_pig,limit=1] {NoAI:1b}",
                "data get entity @e[tag=probe_pig,limit=1] {NoAI:0b}",
                "data get entity @e[tag=probe_cow,limit=1] Age",
                "data get entity @e[tag=probe_cow,limit=1] Age 0.5",
                "data get entity @e[tag=probe_cow,limit=1] Age 0.01",
                "data get entity @e[tag=rider,limit=1] Passengers",
                "data get entity @e[tag=rider,limit=1] Passengers[0].id",
                "data get entity @e[tag=rider,limit=1] Passengers[0].Tags[0]",
                "data get entity @e[tag=seat,limit=1] Pos[1]",
                "data get entity @e[tag=seat,limit=1] Tags",
                "data get entity @e[tag=seat,limit=1]",
                "data get entity @e[tag=drop,limit=1] Item",
                "data get entity @e[tag=drop,limit=1] Item.count",
                "data get entity @e[tag=drop,limit=1] Item.count 0.5",
                "data get entity @e[tag=drop,limit=1] PickupDelay",
                "data get entity @e[tag=drop,limit=1]",
                "data get entity @e[tag=named,limit=1] Health",
                "data get entity @e[tag=named,limit=1] CustomName",
                "execute store result score alice t run data get entity @s Pos[1] 2",
                "scoreboard players get alice t",
                "execute store result score alice t run data get entity @e[tag=rider,limit=1] Passengers",
                "scoreboard players get alice t",
                "execute store result score alice t run data get entity @s Missing",
                "scoreboard players get alice t",
                "execute store result score alice t run data get entity @s",
                "scoreboard players get alice t",
                "execute store success score alice t run data get entity @s Pos",
                "scoreboard players get alice t",
                "execute as @e[tag=rider] run data get entity @s Tags",
                "execute as @e[tag=seat] run data get entity @s Tags",
                "data get entity @e[tag=probe_pig]",
                "data get entity @e[tag=does_not_exist,limit=1]",
                "data get entity @e[type=pig]",
                "data get entity @a"
        )) {
            out.println("cmd\t" + command);
            cmds.performPrefixedCommand(source, command);
        }
    }

    private void execute(ServerPlayer alice, CommandSourceStack source, CommandDispatcher<CommandSourceStack> dispatcher,
                         ClientboundCommandsPacket.NodeInspector<CommandSourceStack> inspector) {
        var root = dispatcher.getRoot();
        root.getChildren().removeIf(node -> !node.getName().equals("execute"));
        int level = 0;
        for (var permissions : List.of(LevelBasedPermissionSet.ALL, LevelBasedPermissionSet.MODERATOR,
                LevelBasedPermissionSet.GAMEMASTER, LevelBasedPermissionSet.ADMIN, LevelBasedPermissionSet.OWNER)) {
            var sender = source.withPermission(permissions);
            buffer.clear();
            var visible = root.getChild("execute").canUse(sender) ? root : new RootCommandNode<CommandSourceStack>();
            ClientboundCommandsPacket.STREAM_CODEC.encode(buffer, new ClientboundCommandsPacket(visible, inspector));
            out.println("execute-tree\t" + level + "\t" + ByteBufUtil.hexDump(buffer));
            for (String input : List.of("execute ", "execute on ", "execute if ", "execute store result ")) {
                var suggestions = dispatcher.getCompletionSuggestions(dispatcher.parse(input, sender)).join();
                out.println("complete\t" + level + "\t" + input + "\t" +
                    String.join(",", suggestions.getList().stream().map(s -> s.getText()).toList()));
            }
            level++;
        }
        world.getServer().getCommands().performPrefixedCommand(source, "fillbiome 0 136 0 3 143 3 minecraft:plains");
        source = source.withCallback((ok, value) -> out.println("outcome\t" + ok + "\t" + value));
        for (String command : List.of(
                "scoreboard objectives add probe dummy",
                "summon pig 1 140 2 {NoAI:1b}", "summon pig 3 140 2 {NoAI:1b}",
                "execute as @e[type=pig] at @s run summon cow ~ ~1 ~",
                "execute if entity @e[type=cow]", "execute unless entity @e[type=cow]",
                "execute store result score count probe if entity @e[type=cow]",
                "scoreboard players get count probe",
                "execute store success score passed probe if score count probe matches 2 run execute if entity @a",
                "scoreboard players get passed probe",
                "execute in minecraft:the_nether if dimension minecraft:the_nether",
                "execute store result storage demo:values tests.cows int 3 if entity @e[type=cow]",
                "execute if data storage demo:values tests.cows",
                "bossbar add probe 'Probe'",
                "execute store result bossbar probe value if entity @e[type=cow]",
                "bossbar get probe value",
                "setblock 4 140 2 furnace",
                "execute store result block 4 140 2 lit_time_remaining short 10 if entity @e[type=pig]",
                "execute if data block 4 140 2 lit_time_remaining",
                "execute as @e[type=cow] store result entity @s Health float 2 if entity @e[type=pig]",
                "tag @e[type=cow] add fork", "execute if entity @e[tag=fork]",
                "execute if entity @e[tag=!fork,type=pig]",
                "execute if blocks 1 140 2 1 140 2 3 140 2 all",
                "execute if slots entity @s hotbar.*",
                "execute if slots entity @s weapon.mainhand",
                "execute if items entity @s weapon.mainhand *",
                "execute if slots block 4 140 2 container.*",
                "execute if items block 4 140 2 container.* *",
                "execute if predicate block/fast_cooking","execute if predicate tool/can_shear",
                "execute if predicate demo:absent", "execute if function demo:absent run say invalid",
                "execute if stopwatch demo:absent 1..",
                "execute if predicate {type:'minecraft:random_chance',chance:1.0f}",
                "execute unless entity @e[type=sheep]",
                "execute if entity @e[type=sheep]",
                "execute as @e[type=pig] at @s anchored eyes positioned ^ ^ ^ run summon sheep ~ ~ ~ {NoAI:1b}",
                "execute positioned 1 140 2 facing 3 140 2 run summon chicken ^ ^ ^2 {NoAI:1b}",
                "execute positioned 1.7 140 2.5 align xz rotated 0 0 positioned ^ ^ ^1 run setblock ~ ~ ~ stone",
                "execute if block 1 140 3 stone", "execute align xx run say bad",
                "execute summon pig at @s if entity @s",
                "execute as @a on vehicle run say riding",
                "summon pig 5 140 3 {NoAI:1b,Rotation:[90f,0f],Tags:[mount],Passengers:[{id:'minecraft:chicken',NoAI:1b}]}",
                "execute as @e[tag=mount] on passengers if entity @s[type=chicken]",
                "execute as @e[type=chicken] on vehicle if entity @s[tag=mount]",
                "execute positioned as @e[tag=mount] rotated as @e[tag=mount] run summon sheep ^ ^ ^1 {NoAI:1b}",
                "execute positioned 1 140 3 facing entity @e[tag=mount] feet run summon chicken ^ ^ ^2 {NoAI:1b}",
                "execute store success score zero probe if entity @e[type=cod]",
                "scoreboard players get zero probe",
                "execute store result score outer probe run execute store success score inner probe if entity @e[type=cow]",
                "scoreboard players get outer probe", "scoreboard players get inner probe",
                "execute as @e[type=pig] run scoreboard players add @s probe 1",
                "execute as @e[type=pig] store result score @s nosuch if entity @s",
                "execute store result score @s nosuch if entity @s",
                "execute if score count probe = count probe",
                "execute if score count probe < passed probe",
                "execute if score count probe >= passed probe",
                "execute unless score count probe matches 5",
                "execute unless score nobody probe matches 0..",
                "execute if data entity @e[tag=mount,limit=1] Tags",
                "execute if data entity @e[tag=mount,limit=1] Rotation[0]",
                "execute as @e[tag=mount] on controller if entity @s",
                "execute as @e[tag=mount] on target if entity @s",
                "execute as @e[tag=mount] on owner if entity @s",
                "execute positioned 12 140 12 in minecraft:the_nether align xz in minecraft:overworld run summon chicken ~ ~ ~ {NoAI:1b}",
                "setblock 1 120 2 stone",
                "execute positioned 1 150 2 positioned over world_surface run summon chicken ~ ~ ~ {NoAI:1b}",
                "execute positioned 1 150 2 positioned over motion_blocking_no_leaves run summon chicken ~ 145 ~ {NoAI:1b}",
                "execute positioned 900 150 900 positioned over world_surface if entity @s",
                "execute in minecraft:the_nether run setblock 0 64 0 stone",
                "execute in minecraft:the_nether if loaded 0 64 0",
                "execute in minecraft:the_nether run summon chicken 0 64 0 {NoAI:1b}",
                "execute store result entity @s Health float 1 if entity @s",
                "execute store result score big probe run execute as @e[type=pig] if entity @s",
                "scoreboard players get big probe",
                "execute facing entity @e[tag=mount] eyes run summon chicken ^ ^ ^1 {NoAI:1b}",
                "execute anchored eyes positioned ^ ^ ^1 run summon chicken ~ ~ ~ {NoAI:1b}",
                "execute rotated as @e[tag=mount] if entity @s",
                "execute as @e[type=pig] as @e[type=cow] if entity @s",
                "execute if entity @e[type=pig,sort=nearest,limit=1]",
                "execute unless function demo:absent run say invalid",
                "execute if biome 1 140 2 minecraft:plains",
                "execute if biome 1 140 2 #minecraft:is_overworld",
                "execute unless blocks 1 140 2 1 140 2 3 140 2 all",
                "execute if loaded 900 0 900",
                "execute if block 900 0 900 stone",
                "execute as @e[type=sheep] run tag @s add woolly",
                "tag @e[type=sheep] list",
                "execute if entity @e[tag=]",
                "execute store success storage demo:values flag byte 1 if entity @e[type=sheep]",
                "execute if data storage demo:values flag",
                "execute store result score @e[type=pig] probe if entity @e[type=cow]",
                "scoreboard players get @e[tag=mount,limit=1] probe",
                "execute as @e[type=pig] run scoreboard players set @s nosuch 1",
                "execute as @e[type=pig] run tag @s remove absent",
                "execute as @e[tag=mount] run tag @s remove absent",
                "execute as @e[type=cow] on origin if entity @s",
                "execute as @e[type=cow] store result entity @s Rotation[0] float 15 if entity @s",
                "execute as @e[type=cow] store result entity @s Motion[1] double 0.25 if entity @s",
                "execute as @e[type=cow] store result entity @s Pos[2] double 7 if entity @s",
                "execute facing 2.5 140 3.5 run summon chicken ^ ^ ^1 {NoAI:1b}",
                "execute facing 1.5 140 5.5 run summon chicken ^ ^ ^1 {NoAI:1b}",
                "execute facing -0.5 140 4.5 run summon chicken ^ ^ ^1 {NoAI:1b}",
                "execute facing -2.5 140 1.5 run summon chicken ^ ^ ^1 {NoAI:1b}",
                "execute facing 4.5 140 1.5 run summon chicken ^ ^ ^1 {NoAI:1b}",
                "execute facing 7.5 140 5.5 run summon chicken ^ ^ ^1 {NoAI:1b}",
                "summon oak_chest_boat 6 140 2 {Items:[{Slot:0b,id:\"minecraft:diamond\",count:2}]}",
                "execute if slots entity @e[type=oak_chest_boat] container.*",
                "execute if items entity @e[type=oak_chest_boat] container.* diamond[count=2]",
                "summon chest_minecart 7 140 2 {Items:[{Slot:0b,id:\"minecraft:diamond\",count:2}]}",
                "execute if slots entity @e[type=chest_minecart] container.*",
                "execute if items entity @e[type=chest_minecart] container.* diamond[count=2]",
                "summon villager 8 140 2 {Inventory:[{id:\"minecraft:diamond\",count:2}]}",
                "execute if slots entity @e[type=villager] inventory.*",
                "execute if items entity @e[type=villager] inventory.* diamond[count=2]",
                "summon donkey 9 140 2 {ChestedHorse:1b,Items:[{Slot:0b,id:\"minecraft:diamond\",count:2}]}",
                "execute if slots entity @e[type=donkey] horse.*",
                "execute if items entity @e[type=donkey] horse.* diamond[count=2]",
                "summon item_frame 10 140 2 {block_pos:[I;10,140,2],Facing:3b,Item:{id:\"minecraft:diamond\",count:2}}",
                "execute if slots entity @e[type=item_frame] contents",
                "execute if items entity @e[type=item_frame] contents diamond[count=2]",
                "execute if items entity @e[type=chest_minecart] container.* diamond[count=3]",
                "execute if slots entity @e[type=villager] container.*",
                "execute if slots entity @e[type=villager] mob.inventory.*",
                "execute if items entity @e[type=villager] mob.inventory.* diamond[count=2]",
                "execute if items entity @e[type=item_frame] contents diamond[count=1]",
                "execute if slots entity @e[type=pig] saddle",
                "execute if slots entity @s armor.*",
                "execute if slots entity @e[type=donkey] horse.chest",
                "execute if slots entity @e[type=pig] armor.*",
                "setblock 6 139 2 brewing_stand",
                "execute if slots block 6 139 2 container.*",
                "setblock 7 139 2 crafter",
                "execute if slots block 7 139 2 container.*",
                "setblock 8 139 2 oak_shelf",
                "execute if slots block 8 139 2 container.*",
                "setblock 9 139 2 campfire",
                "execute if slots block 9 139 2 container.*",
                "setblock 10 139 2 lectern",
                "execute if slots block 10 139 2 container.*",
                "summon area_effect_cloud 2 140 5",
                "summon evoker_fangs 2 140 5",
                "tag @e[type=area_effect_cloud] add mist",
                "tag @e[type=evoker_fangs] add bite",
                "execute if entity @e[tag=mist]",
                "execute if entity @e[tag=bite]",
                "summon pig 3 140 6 {UUID:[I;1,2,3,4],Tags:[\"keeper\"]}",
                "summon horse 4 140 6 {Tame:1b,Owner:[I;1,2,3,4]}",
                "execute as @e[type=horse] on owner if entity @s[tag=keeper]",
                "summon snowball 5 140 6 {Owner:[I;1,2,3,4]}",
                "execute as @e[type=snowball] on origin if entity @s[tag=keeper]",
                "summon area_effect_cloud 2 140 4 {Owner:[I;1,2,3,4]}",
                "summon evoker_fangs 3 140 4 {Owner:[I;1,2,3,4]}",
                "execute as @e[type=area_effect_cloud] on origin if entity @s[tag=keeper]",
                "execute as @e[type=evoker_fangs] on origin if entity @s[tag=keeper]",
                "execute at @e[tag=keeper] run tag @s remove absent",
                "execute as @e[tag=mount] on passengers run tag @s remove absent",
                "execute summon chicken run tag @s remove absent",
                "execute summon chicken run scoreboard players set @s nosuch 1",
                "execute as @e[tag=keeper] summon chicken run tag @s remove absent",
                "execute positioned as @e[tag=keeper] run tag @s remove absent",
                "execute rotated as @e[tag=keeper] run tag @s remove absent",
                "execute facing entity @e[tag=keeper] eyes run tag @s remove absent",
                "execute if items entity @e[type=chest_minecart] container.* *[damage=0]",
                "execute as @e[tag=keeper] on attacker if entity @s[type=player]",
                "tag @e[type=fishing_bobber] add cast",
                "execute if entity @e[tag=cast]",
                "execute as @e[tag=cast] on origin if entity @s[type=player]",
                "execute if items entity @s weapon.mainhand *[damage=0]",
                "execute positioned 8.5 140 8.5 rotated 37.3 0 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "execute positioned 8.5 140 8.5 rotated 12.34 0 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "execute positioned 8.5 140 8.5 rotated 101.7 0 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "execute positioned 8.5 140 8.5 rotated -63.21 0 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "execute positioned 8.5 140 8.5 rotated 200.55 0 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "execute positioned 8.5 140 8.5 rotated 133.333 0 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "execute positioned 8.5 140 8.5 rotated 271.828 0 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "execute positioned 8.5 140 8.5 rotated -17.77 0 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "execute positioned 8.5 140 8.5 rotated 58.9 0 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "execute positioned 8.5 140 8.5 rotated 163.4 0 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "execute positioned 8.5 140 8.5 rotated 0 33.3 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "execute positioned 8.5 140 8.5 rotated 0 -71.17 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "execute positioned 8.5 140 8.5 rotated 0 12.5 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "execute positioned 8.5 140 8.5 facing 13.37 143.21 11.11 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "execute positioned 8.5 140 8.5 facing 4.2 139.1 12.9 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "execute positioned 8.5 140 8.5 facing 11.9 141.3 3.3 run summon chicken ^ ^ ^5 {NoAI:1b}",
                "summon pig 12 140 12 {Tags:[aip],Passengers:[{id:\"minecraft:chicken\",NoAI:1b,Tags:[aic]}]}",
                "execute as @e[tag=aip] on controller if entity @s",
                "summon pig 13 140 12 {Tags:[aip2],Passengers:[{id:\"minecraft:chicken\",Tags:[aic2]}]}",
                "execute as @e[tag=aip2] on controller if entity @s",
                "summon pig 14 140 12 {NoAI:1b,Tags:[aip3],Passengers:[{id:\"minecraft:chicken\",Tags:[aic3]}]}",
                "execute as @e[tag=aip3] on controller if entity @s",
                "execute if data storage demo:values tests{}",
                "execute if data storage demo:values {tests:{}}",
                "execute if data entity @e[tag=mount,limit=1] {Tags:[\"mount\"]}",
                "execute if data entity @e[tag=mount,limit=1] Tags[{}]",
                "execute store result storage demo:values filt{}.n int 1 if entity @s",
                "execute store result score nobody nosuch run scoreboard players set x probe 1",
                "execute as @e[type=pig] store result score @s nosuch run scoreboard players set x probe 1",
                "execute if entity @e[type=pig] run scoreboard players set @s nosuch 1",
                "execute positioned 0 140 0 run tag @s remove absent",
                "execute in minecraft:overworld run tag @s remove absent",
                "execute as @s run tag @s remove absent",
                "execute as @e[tag=nobodyhasthis] run tag @s remove absent",
                "execute summon chicken summon cow run tag @s remove absent",
                "execute at @s run scoreboard players set @s nosuch 1",
                "execute anchored eyes run tag @s remove absent",
                "execute align xyz run tag @s remove absent",
                "execute as @e[type=cow,limit=1] store result entity @s Fuse int 1 if entity @s",
                "execute store result entity @e[tag=mount,limit=1] Invulnerable byte 1 if entity @s",
                "execute store result score x probe run tag @s remove absent",
                "execute store success score x probe run tag @s remove absent",
                "execute if score nobody nosuch matches 1 run scoreboard players set x probe 1",
                "execute if score nobody nosuch matches 1",
                "execute store result score nobody nosuch as @s run scoreboard players set x probe 1",
                "execute positioned 0 140 0 as @s run tag @s remove absent",
                "execute unless entity @e[tag=nobodyhasthis] run tag @s remove absent",
                "execute if data storage demo:values tests run tag @s remove absent",
                "execute if dimension minecraft:overworld run tag @s remove absent",
                "execute if loaded 0 140 0 run tag @s remove absent",
                "execute if block 1 140 3 stone run tag @s remove absent",
                "execute unless items entity @s weapon.mainhand stone run tag @s remove absent",
                "execute if entity @s positioned 0 140 0 run tag @s remove absent",
                "execute if data storage demo:values nosuchkey run tag @s remove absent",
                "summon item_frame 11 141 5 {Tags:[ff]}",
                "data get entity @e[tag=ff,limit=1] Facing",
                "data get entity @e[tag=ff,limit=1] block_pos",
                "summon item_frame 12 141 5 {Tags:[ff2],block_pos:[I;3,141,3]}",
                "data get entity @e[tag=ff2,limit=1] block_pos",
                "summon zombie 13 140 5 {NoAI:1b,Tags:[zb]}",
                "execute store result entity @e[tag=zb,limit=1] Age int -5 if entity @s",
                "data get entity @e[tag=zb,limit=1] IsBaby",
                "summon iron_golem 14 140 7 {NoAI:1b,Tags:[ig]}",
                "execute store result entity @e[tag=ig,limit=1] Age int -5 if entity @s",
                "data get entity @e[tag=ig,limit=1] Age",
                "summon allay 3 140 9 {NoAI:1b,Inventory:[{id:\"minecraft:diamond\",count:2}]}",
                "execute if slots entity @e[type=allay] mob.inventory.*",
                "execute if items entity @e[type=allay] mob.inventory.* diamond",
                "summon piglin 5 140 9 {NoAI:1b,Inventory:[{id:\"minecraft:diamond\",count:2}]}",
                "execute if slots entity @e[type=piglin] mob.inventory.*",
                "execute if items entity @e[type=piglin] mob.inventory.* diamond",
                "summon fox 7 140 9 {NoAI:1b,equipment:{mainhand:{id:\"minecraft:diamond\",count:1}}}",
                "execute if items entity @e[type=fox] weapon.mainhand diamond",
                "summon chicken 8 140 8 {Tags:[chicken_mount],Passengers:[{id:\"minecraft:zombie\"}]}",
                "execute as @e[tag=chicken_mount] on controller if entity @s[type=zombie]",
                "summon spider 8 140 8 {Tags:[spider_mount],Passengers:[{id:\"minecraft:skeleton\"}]}",
                "execute as @e[tag=spider_mount] on controller if entity @s[type=skeleton]",
                "summon strider 8 140 8 {Tags:[strider_mount],Passengers:[{id:\"minecraft:zombified_piglin\"}]}",
                "execute as @e[tag=strider_mount] on controller if entity @s[type=zombified_piglin]",
                "summon skeleton_horse 8 140 8 {Tags:[skeleton_horse_mount],Passengers:[{id:\"minecraft:skeleton\"}]}",
                "execute as @e[tag=skeleton_horse_mount] on controller if entity @s[type=skeleton]",
                "summon pillager 5 140 9 {NoAI:1b,Inventory:[{id:\"minecraft:diamond\",count:2}]}",
                "execute if slots entity @e[type=pillager] mob.inventory.*",
                "execute if items entity @e[type=pillager] mob.inventory.* diamond",
                "execute store result storage demo:values filt{n:1}.ok int 2 if entity @s",
                "execute store result storage demo:values filt{n:9}.wrong int 3 if entity @s",
                "execute store result storage demo:values {filt:{ok:2}}.root int 4 if entity @s",
                "execute store result storage demo:values init{x:5}.n int 6 if entity @s",
                "execute if data storage demo:values filt{n:1, ok:2}",
                "execute if data storage demo:values filt{n:7}",
                "execute if data entity @e[tag=zb,limit=1] {IsBaby:0b}",
                "execute if data entity @e[tag=ig,limit=1] Age",
                "execute if data entity @e[tag=ff,limit=1] {Facing:0b,block_pos:[I;11,141,5]}",
                "execute if data entity @e[tag=ff2,limit=1] {block_pos:[I;12,141,5]}",
                "summon wandering_trader 5 140 9 {NoAI:1b,Tags:[wandering_trader_probe],Inventory:[{id:\"minecraft:diamond\",count:2}]}",
                "execute if slots entity @e[tag=wandering_trader_probe] mob.inventory.*",
                "execute if items entity @e[tag=wandering_trader_probe] mob.inventory.* diamond",
                "execute store result entity @e[tag=wandering_trader_probe,limit=1] Age int -5 if entity @s",
                "execute if data entity @e[tag=wandering_trader_probe,limit=1] {Age:-5}",
                "summon piglin_brute 5 140 9 {NoAI:1b,Tags:[piglin_brute_probe],Inventory:[{id:\"minecraft:diamond\",count:2}]}",
                "execute if slots entity @e[tag=piglin_brute_probe] mob.inventory.*",
                "execute if items entity @e[tag=piglin_brute_probe] mob.inventory.* diamond",
                "execute store result entity @e[tag=piglin_brute_probe,limit=1] Age int -5 if entity @s",
                "execute if data entity @e[tag=piglin_brute_probe,limit=1] {Age:-5}",
                "summon cow 5 140 9 {NoAI:1b,Tags:[cow_probe],Inventory:[{id:\"minecraft:diamond\",count:2}]}",
                "execute if slots entity @e[tag=cow_probe] mob.inventory.*",
                "execute if items entity @e[tag=cow_probe] mob.inventory.* diamond",
                "execute store result entity @e[tag=cow_probe,limit=1] Age int -5 if entity @s",
                "execute if data entity @e[tag=cow_probe,limit=1] {Age:-5}",
                "summon copper_golem 5 140 9 {NoAI:1b,Tags:[copper_golem_probe],Inventory:[{id:\"minecraft:diamond\",count:2}]}",
                "execute if slots entity @e[tag=copper_golem_probe] mob.inventory.*",
                "execute if items entity @e[tag=copper_golem_probe] mob.inventory.* diamond",
                "execute store result entity @e[tag=copper_golem_probe,limit=1] Age int -5 if entity @s",
                "execute if data entity @e[tag=copper_golem_probe,limit=1] {Age:-5}",
                "execute if data entity @e[tag=wandering_trader_probe,limit=1] Age",
                "execute if data entity @e[tag=wandering_trader_probe,limit=1] {Age:0}",
                "execute store result entity @e[tag=wandering_trader_probe,limit=1] Age int 5 if entity @s",
                "execute if data entity @e[tag=wandering_trader_probe,limit=1] {Age:5}",
                "difficulty",
                "execute summon lightning_bolt if dimension minecraft:overworld")) {
            if (command.startsWith("tag @e[type=fishing_bobber]")) {
                out.println("cast");
                var rod = new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.FISHING_ROD);
                var hand = net.minecraft.world.InteractionHand.MAIN_HAND;
                alice.setItemInHand(hand, rod);
                alice.gameMode.useItem(alice, world, rod, hand);
            }
            if (command.contains("on attacker")) {
                out.println("hit\tkeeper");
                world.getServer().getCommands().performPrefixedCommand(source.withCallback((ok, value) -> {}),
                    "damage @e[tag=keeper,limit=1] 1 player_attack by alice");
            }
            out.println("execute-command\t" + command);
            world.getServer().getCommands().performPrefixedCommand(source, command);
        }
        for (var entity : world.getAllEntities()) {
            if (entity instanceof net.minecraft.world.entity.Mob mob) {
                out.println("effect\t" + mob.getType() + "\t" + mob.position() + "\t" + mob.getHealth()
                    + "\t" + mob.getYRot() + "\t" + mob.getDeltaMovement().y);
            }
        }
        var furnace = world.getBlockEntity(new net.minecraft.core.BlockPos(4, 140, 2));
        out.println("furnace\t" + furnace.saveWithoutMetadata(world.registryAccess()).getIntOr("lit_time_remaining", -1));
        out.println("storage\t" + world.getServer().getCommandStorage().get(net.minecraft.resources.Identifier.parse("demo:values")));
        out.println("block\t" + world.getBlockState(new net.minecraft.core.BlockPos(1, 140, 3)));
    }

    /** The nodes of each named command that every permission level is sent. */
    private void trees(CommandSourceStack source, CommandDispatcher<CommandSourceStack> dispatcher,
                       ClientboundCommandsPacket.NodeInspector<CommandSourceStack> inspector, List<String> names) throws Exception {
        int level = 0;
        for (var permissions : List.of(LevelBasedPermissionSet.ALL, LevelBasedPermissionSet.MODERATOR,
                LevelBasedPermissionSet.GAMEMASTER, LevelBasedPermissionSet.ADMIN, LevelBasedPermissionSet.OWNER)) {
            var sender = source.withPermission(permissions);
            for (var name : names) {
                var root = new RootCommandNode<CommandSourceStack>();
                var node = dispatcher.getRoot().getChild(name);
                if (node.canUse(sender)) root.addChild(node);
                buffer.clear();
                ClientboundCommandsPacket.STREAM_CODEC.encode(buffer, new ClientboundCommandsPacket(root, inspector));
                out.println("tree\t" + level + "\t" + name + "\t" + ByteBufUtil.hexDump(buffer));
            }
            level++;
        }
    }

    /** Trees of the location commands, and the block states behind each point of interest. */
    private void locations(CommandSourceStack source, CommandDispatcher<CommandSourceStack> dispatcher,
                           ClientboundCommandsPacket.NodeInspector<CommandSourceStack> inspector) throws Exception {
        trees(source, dispatcher, inspector, List.of("forceload", "locate", "spreadplayers"));
        for (var block : net.minecraft.core.registries.BuiltInRegistries.BLOCK) {
            for (var state : block.getStateDefinition().getPossibleStates()) {
                net.minecraft.world.entity.ai.village.poi.PoiTypes.forState(state).ifPresent(kind ->
                    out.println("poi\t" + net.minecraft.world.level.block.Block.getId(state) + "\t"
                        + kind.unwrapKey().orElseThrow().identifier()));
            }
        }
    }

    private void borderEdges(ServerPlayer alice) throws Exception {
        var server = world.getServer();
        try (var x = new PrintWriter("extra.tsv")) {
            var b = new net.minecraft.world.level.border.WorldBorder();
            b.setCenter(0.25, 0.25);
            b.setSize(5);
            for (int i = -4; i <= 4; i++) x.printf("within\t%d\t%b%n", i, b.isWithinBounds(new net.minecraft.core.BlockPos(i, 64, 0)));
            for (double d : new double[]{-2.3, -2.25, -2.2, 2.7, 2.75, 2.8}) x.printf("clampf\t%s\t%s%n", d, b.clampToBounds(d, 64, 0).getX());
            for (double d : new double[]{-2.3, 0, 2.7, 2.8}) x.printf("dist\t%s\t%s%n", d, b.getDistanceToBorder(d, 0));
            var cmds = server.getCommands();
            var src = server.createCommandSourceStack().withCallback((ok, value) -> x.println("result\t" + ok + "\t" + value));
            for (String c : List.of("worldborder set 60", "forceload add 16 0 63 31", "fill 20 139 0 40 139 20 stone", "fill 20 140 0 40 145 20 air")) cmds.performPrefixedCommand(src, c);
            alice.setGameMode(GameType.CREATIVE);
            alice.setPos(28.5, 140, 0.5);
            alice.setItemInHand(net.minecraft.world.InteractionHand.MAIN_HAND, new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.STONE, 64));
            var pending = alice.connection.getClass().getDeclaredField("awaitingPositionFromClient");
            pending.setAccessible(true);
            pending.set(alice.connection, null);
            int seq = 10;
            int[][] cases = {{28, 7, 1}, {29, 1, 1}, {30, 3, 0}, {30, 5, 2}};
            for (int[] c : cases) {
                var at = new net.minecraft.core.BlockPos(c[0], 140, c[1]);
                world.setBlockAndUpdate(at, net.minecraft.world.level.block.Blocks.STONE.defaultBlockState());
                var face = c[2] == 1 ? net.minecraft.core.Direction.EAST : c[2] == 0 ? net.minecraft.core.Direction.WEST : net.minecraft.core.Direction.UP;
                var hit = new net.minecraft.world.phys.BlockHitResult(net.minecraft.world.phys.Vec3.atCenterOf(at).relative(face, 0.5), face, at, false);
                alice.connection.handleUseItemOn(new ServerboundUseItemOnPacket(net.minecraft.world.InteractionHand.MAIN_HAND, hit, seq++));
                var target = at.relative(face);
                x.printf("place\t%d\t%d\t%s\t%s%n", c[0], c[1], face, world.getBlockState(target));
            }
            alice.setPos(28.5, 140, 12.5);
            alice.setGameMode(GameType.SURVIVAL);
            var ents = new java.util.ArrayList<net.minecraft.world.entity.Entity>();
            record Shot(net.minecraft.world.entity.EntityType<?> type, double x, double y, double z, double speed, boolean floating) {}
            Shot[] specs = {
                new Shot(net.minecraft.world.entity.EntityTypes.ITEM, 29.0, 140.0, 6.5, 0.6, false),
                new Shot(net.minecraft.world.entity.EntityTypes.ARROW, 26.5, 141.5, 8.5, 1.5, true),
                new Shot(net.minecraft.world.entity.EntityTypes.PIG, 29.5, 140.0, 10.5, 0.8, false),
                new Shot(net.minecraft.world.entity.EntityTypes.SNOWBALL, 26.5, 141.5, 4.5, 1.5, true),
                new Shot(net.minecraft.world.entity.EntityTypes.ENDER_PEARL, 26.5, 141.5, 18.5, 1.5, true),
                new Shot(net.minecraft.world.entity.EntityTypes.ITEM, 31.5, 140.0, 14.5, -0.6, false),
                new Shot(net.minecraft.world.entity.EntityTypes.FALLING_BLOCK, 29.5, 141.0, 16.5, 0.9, false),
            };
            for (var spec : specs) {
                var e = spec.type().create(world, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
                if (e instanceof net.minecraft.world.entity.item.ItemEntity item) { item.setItem(new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.STONE)); item.setPickUpDelay(100); }
                e.setPos(spec.x(), spec.y(), spec.z());
                e.setDeltaMovement(spec.speed(), 0, 0);
                e.setNoGravity(spec.floating());
                if (e instanceof net.minecraft.world.entity.projectile.Projectile projectile
                        && spec.type() == net.minecraft.world.entity.EntityTypes.ENDER_PEARL) projectile.setOwner(alice);
                ents.add(e);
            }
            for (String c : List.of("worldborder center 0.25 0.25", "worldborder set 5", "fill -6 139 -1 6 139 6 stone", "fill -6 140 -1 6 142 6 air")) cmds.performPrefixedCommand(src, c);
            double[][] frac = {{1.5, 2.5, 0.6}, {-1.0, 1.5, -0.6}, {1.5, 4.5, 0.6}};
            for (var f : frac) {
                var e = net.minecraft.world.entity.EntityTypes.ITEM.create(world, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
                ((net.minecraft.world.entity.item.ItemEntity) e).setItem(new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.STONE));
                e.setPos(f[0], 140, f[1]);
                for (int t = 0; t < 6; t++) {
                    if (t == 0) e.setDeltaMovement(f[2], 0, f[2] * (f[1] == 4.5 ? 1 : 0));
                    world.tickNonPassenger(e);
                    x.printf("frac\t%s\t%s\t%d\t%.12f\t%.12f%n", f[0], f[1], t, e.getX(), e.getZ());
                }
            }
            for (String c : List.of("worldborder center 0.0 0.0", "worldborder set 60")) cmds.performPrefixedCommand(src, c);
            for (int t = 0; t < 8; t++) {
                for (var e : ents) {
                    if (e.isRemoved()) continue;
                    world.tickNonPassenger(e);
                    x.printf("ent\t%s\t%d\t%.12f\t%.12f\t%.12f%n", e.getType().builtInRegistryHolder().key().identifier(), t, e.getX(), e.getZ(), e.getDeltaMovement().x);
                }
            }
            x.printf("owner\t%s\t%s\t%s%n", alice.getX(), alice.getY(), alice.getZ());
            awaitChunk();
            cmds.performPrefixedCommand(src, "gamerule command_blocks_work true");
            cmds.performPrefixedCommand(src, "execute in minecraft:the_nether run worldborder set 60");
            for (int i = 0; i < 2; i++) {
                String prefix = i == 0 ? "" : "execute in minecraft:the_nether run ";
                cmds.performPrefixedCommand(src, "setblock " + i + " 145 0 command_block{auto:1b,Command:'" + prefix + "worldborder set 15 5s'}");
            }
            var nether = server.getLevel(net.minecraft.world.level.Level.NETHER);
            world.tick(() -> true);
            x.printf("during\t%s\t%s%n", world.getWorldBorder().getSize(), nether.getWorldBorder().getSize());
            nether.tick(() -> true);
            for (int tick = 0; tick <= 101; tick++) {
                for (var level : List.of(world, server.getLevel(net.minecraft.world.level.Level.NETHER))) {
                    var edge = level.getWorldBorder();
                    if (tick > 0) edge.tick();
                    x.printf("size\t%d\t%s\t%s%n", tick, level == world ? "overworld" : "nether", edge.getSize());
                    cmds.performPrefixedCommand(src.withLevel(level), "worldborder get");
                }
            }
        }
    }

    private void borderShots(ServerPlayer alice) throws Exception {
        var server = world.getServer();
        try (var x = new PrintWriter("shots.tsv")) {
            var cmds = server.getCommands();
            var src = server.createCommandSourceStack();
            for (String c : List.of("forceload add -16 -16 63 47", "gamerule mob_griefing true", "fill -8 139 -8 40 139 40 stone", "fill -8 140 -8 40 150 40 air")) cmds.performPrefixedCommand(src, c);
            alice.setPos(0.5, 200, 30.5);
            record Shot(String label, net.minecraft.world.entity.EntityType<?> type, double x, double z, double speed) {}
            java.util.function.BiConsumer<List<Shot>, Integer> fly = (shots, ticks) -> {
                var ents = new java.util.ArrayList<net.minecraft.world.entity.Entity>();
                for (var s : shots) {
                    var e = s.type().create(world, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
                    e.setPos(s.x(), 141.5, s.z());
                    if (s.label().endsWith("_north")) e.setDeltaMovement(0, 0, s.speed());
                    else e.setDeltaMovement(s.speed(), 0, 0);
                    e.setNoGravity(true);
                    if (e instanceof net.minecraft.world.entity.projectile.hurtingprojectile.AbstractHurtingProjectile h) h.accelerationPower = 0;
                    ents.add(e);
                }
                for (int t = 0; t < ticks; t++) {
                    for (int i = 0; i < ents.size(); i++) {
                        var e = ents.get(i);
                        if (e.isRemoved()) continue;
                        world.tickNonPassenger(e);
                        x.printf("shot\t%s\t%d\t%.12f\t%.12f\t%.12f\t%b%n", shots.get(i).label(), t, e.getX(), e.getZ(), shots.get(i).label().endsWith("_north") ? e.getDeltaMovement().z : e.getDeltaMovement().x, e.isRemoved());
                    }
                }
            };
            // Fractional border, edges -2.25 and 2.75.
            for (String c : List.of("worldborder center 0.25 0.25", "worldborder set 5")) cmds.performPrefixedCommand(src, c);

            fly.accept(List.of(
                new Shot("frac_arrow", net.minecraft.world.entity.EntityTypes.ARROW, 0.5, -1.5, 1.5),
                new Shot("frac_snow", net.minecraft.world.entity.EntityTypes.SNOWBALL, 0.5, -0.5, 1.5),
                new Shot("frac_arrow_north", net.minecraft.world.entity.EntityTypes.ARROW, 1.5, 0.5, -1.5),
                new Shot("frac_arrow_west", net.minecraft.world.entity.EntityTypes.ARROW, 0.5, 0.5, -1.5),
                new Shot("frac_snow_west", net.minecraft.world.entity.EntityTypes.SNOWBALL, 0.5, 1.5, -1.5)), 4);
            for (String c : List.of("worldborder center 0 0", "worldborder set 60")) cmds.performPrefixedCommand(src, c);
            fly.accept(List.of(
                new Shot("small_fireball", net.minecraft.world.entity.EntityTypes.SMALL_FIREBALL, 26.5, 0.5, 1.5),
                new Shot("wind_charge", net.minecraft.world.entity.EntityTypes.WIND_CHARGE, 26.5, 8.5, 1.5),
                new Shot("egg", net.minecraft.world.entity.EntityTypes.EGG, 26.5, 12.5, 1.5),
                new Shot("trident", net.minecraft.world.entity.EntityTypes.TRIDENT, 26.5, 16.5, 1.5),
                new Shot("spectral", net.minecraft.world.entity.EntityTypes.SPECTRAL_ARROW, 26.5, 20.5, 1.5),
                new Shot("out_snow", net.minecraft.world.entity.EntityTypes.SNOWBALL, 33.5, 24.5, -1.5),
                new Shot("out_arrow", net.minecraft.world.entity.EntityTypes.ARROW, 33.5, 26.5, -1.5)), 6);
            for (int bx = 25; bx <= 34; bx++) for (int bz = -2; bz <= 3; bz++) for (int by = 139; by <= 143; by++) {
                var st = world.getBlockState(new net.minecraft.core.BlockPos(bx, by, bz));
                if (!st.isAir() && !st.is(net.minecraft.world.level.block.Blocks.STONE)) x.printf("block\t%d\t%d\t%d\t%s%n", bx, by, bz, st);
            }
            cmds.performPrefixedCommand(src, "fill 28 139 2 33 139 7 dirt");
            var pigs = new java.util.ArrayList<net.minecraft.world.entity.Entity>();
            cmds.performPrefixedCommand(src, "setblock 9 141 -11 stone");
            for (String c : List.of("setblock 30 143 4 tnt", "setblock 30 143 20 tnt", "setblock 8 143 -11 tnt", "setblock 8 143 -21 tnt", "setblock 29 140 4 glass", "setblock 8 140 -11 glass"))
                cmds.performPrefixedCommand(src.withCallback((ok, v) -> x.println("cmd\t" + c + "\t" + ok)), c);
            cmds.performPrefixedCommand(src.withCallback((ok, v) -> x.println("griefing\t" + ok + "\t" + v)), "gamerule mob_griefing");
            cmds.performPrefixedCommand(src, "setblock 9 141 -21 stone");
            for (double[] pp : new double[][]{{30.0, 5.6}, {30.0, 21.6}, {8.0, -9.4}, {8.0, -19.4}}) { double pz = pp[1];
                var pig = net.minecraft.world.entity.EntityTypes.PIG.create(world, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
                pig.setPos(pp[0], 141.0, pz);
                ((net.minecraft.world.entity.Mob) pig).setNoAi(true);
                world.addFreshEntity(pig);
                pigs.add(pig);
            }
            fly.accept(List.of(new Shot("large_fireball", net.minecraft.world.entity.EntityTypes.FIREBALL, 26.5, 4.5, 1.5),
                new Shot("wind_charge2", net.minecraft.world.entity.EntityTypes.WIND_CHARGE, 26.5, 20.5, 1.5),
                new Shot("control_fireball", net.minecraft.world.entity.EntityTypes.FIREBALL, 5.5, -10.5, 1.5),
                new Shot("control_wind", net.minecraft.world.entity.EntityTypes.WIND_CHARGE, 5.5, -20.5, 1.5)), 6);
            for (var pig : pigs) x.printf("pig\t%s\t%s\t%s\t%s%n", pig.getX(), pig.getZ(), ((net.minecraft.world.entity.LivingEntity) pig).getHealth(), pig.getDeltaMovement());
            int holes = 0;
            for (int bx = 20; bx <= 34; bx++) for (int bz = 0; bz <= 9; bz++) if (world.getBlockState(new net.minecraft.core.BlockPos(bx, 139, bz)).isAir()) holes++;
            x.printf("holes\t%d%n", holes);
            for (int[] b : new int[][]{{30,143,4},{30,143,20},{8,143,-11},{8,143,-21},{29,140,4},{8,140,-11}}) x.printf("after\t%d %d %d\t%s%n", b[0], b[1], b[2], world.getBlockState(new net.minecraft.core.BlockPos(b[0], b[1], b[2])));
        }
    }

    /**
     * Sleep through the night on whole server ticks, recording the game time,
     * the overworld clock, sky darkening and weather after every tick, and the
     * SetTime packets in between, with the clock running, paused and stopped by
     * the game rule, and with a storm to clear.
     */
    private void sleepClock() throws Exception {
        awaitChunk();
        var server = world.getServer();
        var count = net.minecraft.server.MinecraftServer.class.getDeclaredField("tickCount");
        count.setAccessible(true);
        out.printf("join\t%d\t%d%n", world.getGameTime(), count.getInt(server));
        var alice = reader("alice");
        var cmds = server.getCommands();
        var silent = server.createCommandSourceStack().withSuppressedOutput()
            .withCallback((ok, value) -> { if (!ok) out.println("failed"); });
        for (String dimension : List.of("the_nether", "overworld")) {
            out.println("travel\t" + dimension);
            cmds.performPrefixedCommand(silent, "execute in " + dimension + " run tp alice 8 140 8");
        }
        var site = new net.minecraft.core.BlockPos(8, 140, 8);
        var bed = net.minecraft.world.level.block.Blocks.BED.red().defaultBlockState()
            .setValue(net.minecraft.world.level.block.state.properties.BlockStateProperties.HORIZONTAL_FACING,
                net.minecraft.core.Direction.NORTH);
        var part = net.minecraft.world.level.block.state.properties.BlockStateProperties.BED_PART;
        var weather = world.getWeatherData();
        for (String scenario : List.of("running", "paused", "rule-off", "storm")) {
            out.println("scenario\t" + scenario);
            var setup = new java.util.ArrayList<>(List.of("gamerule spawn_mobs false", "gamerule advance_time true",
                "time resume", "gamerule advance_weather " + scenario.equals("storm"), "weather clear 1"));
            if (scenario.equals("storm")) setup.add("weather thunder 6000");
            setup.add("time set 17990");
            for (String command : setup) {
                out.println("setup\t" + command);
                cmds.performPrefixedCommand(silent, command);
            }
            // Let the storm reach full strength first.
            int warmup = scenario.equals("storm") ? 110 : 10;
            out.println("warmup\t" + warmup);
            for (int tick = 0; tick < warmup; tick++) tickWholeServer(false);
            for (String command : switch (scenario) {
                case "paused" -> List.of("time pause");
                case "rule-off" -> List.of("gamerule advance_time false");
                default -> List.<String>of();
            }) {
                out.println("setup\t" + command);
                cmds.performPrefixedCommand(silent, command);
            }
            world.setBlock(site, bed.setValue(part, net.minecraft.world.level.block.state.properties.BedPart.HEAD),
                net.minecraft.world.level.block.Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
            world.setBlock(site.south(), bed.setValue(part, net.minecraft.world.level.block.state.properties.BedPart.FOOT),
                net.minecraft.world.level.block.Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
            alice.setPos(9.5, 140, 8.5);
            var click = new net.minecraft.world.phys.BlockHitResult(net.minecraft.world.phys.Vec3.atCenterOf(site),
                net.minecraft.core.Direction.UP, site, false);
            world.getBlockState(site).useWithoutItem(world, alice, click);
            out.println("sleeping\t" + alice.isSleeping());
            for (int tick = 1; tick <= 104; tick++) {
                tickWholeServer(true);
                // Players tick with their connections, after the levels.
                alice.doTick();
                out.printf("state\t%d\tgame=%d\tclock=%d\tsky=%d\train=%s\tthunder=%s\training=%b\tthundering=%b\tsleeping=%b%n",
                    tick, world.getGameTime(), world.getOverworldClockTime(), world.getSkyDarken(),
                    world.getRainLevel(1), world.getThunderLevel(1), weather.isRaining(), weather.isThundering(),
                    alice.isSleeping());
            }
            if (alice.isSleeping()) alice.stopSleepInBed(true, true);
        }
        server.getPlayerList().remove(alice);
    }

    private void audiences(CommandSourceStack console, ServerPlayer alice, ServerPlayer witness) {
        var commands = world.getServer().getCommands();
        var silent = console.withSuppressedOutput();
        commands.performPrefixedCommand(silent, "execute in the_nether run tp witness 0.5 140 2.5");
        if (witness.level() == world) throw new AssertionError("witness stayed in the overworld");
        commands.performPrefixedCommand(silent, "scoreboard objectives add points dummy");
        commands.performPrefixedCommand(silent, "scoreboard players set alice points 11");
        commands.performPrefixedCommand(silent, "scoreboard players set witness points 22");
        audiences = true;
        var text = " [{\"selector\":\"@s\"},{\"text\":\"/\"},{\"score\":{\"name\":\"*\",\"objective\":\"points\"}}]";
        for (var sender : List.of(console, console.withEntity(alice).withPosition(alice.position()))) {
            var source = sender
                .withCallback((ok, value) -> out.println("result\t" + ok + "\t" + value));
            for (var command : List.of(
                    "tellraw @a" + text, "title @a title" + text, "title @a subtitle" + text,
                    "title @a actionbar" + text, "title @a times 1 2 3", "title @a clear", "title @a reset",
                    "title witness clear", "title @a[distance=0..] clear", "title @a[x=0,y=140,z=2,dx=1] clear",
                    "stopsound @a", "playsound test:bell master @a 0 140 2",
                    "playsound test:bell master witness 0 140 2 1 1 1",
                    "particle flame 0 140 2 0 0 0 0 1 normal @a",
                    "particle flame 0 140 2 0 0 0 0 1 force witness",
                    "effect give @s :speed", "effect clear @s :speed")) {
                out.println("send\t" + (sender == console ? "console" : "alice") + "\t" + command);
                commands.performPrefixedCommand(source, command);
            }
        }
        audiences = false;
    }

    private void helmet(CommandSourceStack source, ServerPlayer alice, ServerPlayer witness, String wearer) {
        var server = world.getServer();
        var entry = server.getAdvancements().get(net.minecraft.resources.Identifier.parse("test:helmet"));
        if (entry == null) throw new AssertionError("helmet pack missing");
        var commands = server.getCommands();
        commands.performPrefixedCommand(source, "gamerule keep_inventory true");
        commands.performPrefixedCommand(source, "item replace entity " + wearer + " armor.head with iron_helmet");
        commands.performPrefixedCommand(source, "damage witness 100 player_attack by alice");
        if (witness.isAlive()) throw new AssertionError("witness survived");
        var progress = alice.getAdvancements().getOrStartProgress(entry);
        for (var key : List.of("hurt", "kill", "source", "blow")) {
            out.println("criterion\t" + wearer + "\t" + key + "\t" + progress.getCriterion(key).isDone());
        }
    }

    private void run(String mode) throws Exception {
        if (mode.equals("sleep-clock")) {
            sleepClock();
            return;
        }
        boolean execution = mode.equals("execute");
        boolean timeData = mode.equals("time-data");
        boolean timeClocks = mode.equals("time-clocks");
        if (execution || timeData || timeClocks || mode.equals("feedback") || mode.equals("locator") || mode.equals("body")) awaitChunk();
        var alice = reader("alice");
        var bob = reader("witness");
        var server = world.getServer();
        var sink = new net.minecraft.commands.CommandSource() {
            public void sendSystemMessage(net.minecraft.network.chat.Component component) {
                if (timeData || timeClocks || mode.equals("locator")) {
                    buffer.clear();
                    ClientboundSystemChatPacket.STREAM_CODEC.encode(buffer, new ClientboundSystemChatPacket(component, false));
                    out.println("packet\t" + ByteBufUtil.hexDump(buffer));
                }
                out.println("feedback\t" + component.getString() + "\t" + component);
            }
            public boolean acceptsSuccess() { return true; }
            public boolean acceptsFailure() { return true; }
            public boolean shouldInformAdmins() { return false; }
        };
        if (mode.equals("audiences") || mode.startsWith("helmet-")) {
            var console = server.createCommandSourceStack().withSource(sink);
            if (mode.equals("audiences")) audiences(console, alice, bob);
            else helmet(console, alice, bob, mode.substring(7));
            server.getPlayerList().remove(bob);
            server.getPlayerList().remove(alice);
            return;
        }
        var source = server.createCommandSourceStack().withSource(sink).withEntity(alice);
        alice.setNoGravity(true);
        bob.setNoGravity(true);
        var dispatcher = new CommandDispatcher<CommandSourceStack>();
        Commands.registerVanillaCommands(dispatcher, Commands.CommandSelection.ALL, Commands.createValidationContext());
        var roots = new RootCommandNode<CommandSourceStack>();
        for (String root : List.of("scoreboard", "trigger", "team", "bossbar", "waypoint")) {
            roots.addChild(dispatcher.getRoot().getChild(root));
        }
        var inspector = new ClientboundCommandsPacket.NodeInspector<CommandSourceStack>() {
            public boolean isExecutable(CommandNode<? extends CommandSourceStack> node) {
                return node.getCommand() != null;
            }
            @SuppressWarnings("unchecked")
            public boolean isRestricted(CommandNode<? extends CommandSourceStack> node) {
                return !((CommandNode<CommandSourceStack>) node).canUse(bob.createCommandSourceStack());
            }
        };
        if (mode.equals("body")) {
            server.getCommands().performPrefixedCommand(source.withSuppressedOutput(), "gamerule spawn_mobs false");
            server.getCommands().performPrefixedCommand(source.withSuppressedOutput(), "kill witness");
            for (int time = 0; time <= 23; time++) {
                if (time != 0) bob.doTick();
                out.printf("body\t%d\t%b\t%b%n", time, bob.isDeadOrDying(), bob.isRemoved());
            }
            server.getPlayerList().remove(bob);
            server.getPlayerList().remove(alice);
            return;
        }
        if (mode.equals("locator")) {
            var commands = server.getCommands();
            commands.performPrefixedCommand(source.withSuppressedOutput(), "gamerule spawn_mobs false");
            var info = ClientInformation.createDefault();
            for (int view : new int[]{2, 10, 24}) {
                bob.updateOptions(new ClientInformation(info.language(), view, info.chatVisibility(), info.chatColors(),
                    info.modelCustomisation(), info.mainHand(), info.textFilteringEnabled(), info.allowsListing(), info.particleStatus()));
                server.getPlayerList().setViewDistance(view);
                bob.setPos(0.5, 140, 2.5);
                world.getChunkSource().move(bob);
                out.println("view\t" + view);
                for (int start : new int[]{1, 220, 450}) {
                    out.println("reset");
                    alice.setPos(-2048, 140, 2.5);
                    alice.doTick();
                    bob.doTick();
                    out.println("start");
                    for (int x : new int[]{start, start + 1, 8, 32, 48, 49, 64, 160, 176, 192, 280, 317, 331, 332, 333, 334,
                            335, 350, 380, 412, 480, 520, 600, 750, 900, 999, 1000, 1001, 1200, 1500, 600, 350, 333, 332, 299, 260,
                            170, 155, 75, 48, 36, 14, 12}) {
                        out.println("walk\t" + x);
                        alice.setPos(x + 0.5, 140, 2.5);
                        alice.doTick();
                        bob.doTick();
                    }
                }
                for (int[] delta : new int[][]{{1,1}, {2,1}, {2,2}, {1,1}, {2,1}, {3,1}, {4,1}, {5,1}, {6,1}, {7,1},
                        {24,17}, {32,33}, {48,49}, {64,65}, {80,81}, {300,0}, {320,16}, {336,32}, {352,48}, {500,0},
                        {500,1}, {500,2}, {500,3}, {500,4}, {500,5}, {500,10}, {500,20}, {500,50}, {500,100},
                        {500,200}, {500,500}, {300,300}, {235,235}, {230,230}, {16,0}, {12,0}}) {
                    out.println("walk\t" + delta[0] + "\t" + delta[1]);
                    alice.setPos(delta[0] + 0.5, 140, 2.5 + delta[1]);
                    alice.doTick();
                    bob.doTick();
                }
                for (double x : new double[]{0, 331.99, 0, 332, 0, 332.01, 0, 332.49, 0, 332.5, 0, 332.75,
                        0, 332.99, 0, 333, 332.75, 332.5, 332.25, 332, 331.99, 331.75, 331.5, 0, -332.01, 0, -332.75}) {
                    out.println("walk\t" + x);
                    alice.setPos(x + 0.5, 140, 2.5);
                    alice.doTick();
                    bob.doTick();
                }
                for (var block : List.of(net.minecraft.world.level.block.Blocks.STONE, net.minecraft.world.level.block.Blocks.AIR)) {
                    for (int y = 139; y < 145; y++) world.setBlockAndUpdate(new net.minecraft.core.BlockPos(4, y, 2), block.defaultBlockState());
                    out.println("wall\t" + block);
                    for (int x : new int[]{11, 10, 9, 8, 7, 6, 3, 100, 300, 500, 20, 10, 3}) {
                        out.println("walk\t" + x);
                        alice.setPos(x + 0.5, 140, 2.5);
                        alice.doTick();
                        bob.doTick();
                    }
                }
            }
            for (String command : List.of(
                    "team add red", "team modify red color red", "team modify red prefix '[Red]'", "team join red alice",
                    "scoreboard objectives add test dummy", "scoreboard objectives setdisplay sidebar test",
                    "scoreboard objectives modify test displayautoupdate true",
                    "scoreboard players set alice test 4", "scoreboard players set Nobody test 3",
                    "summon pig 3 140 2 {NoAI:1b,CustomName:'Peach',UUID:[I;0,0,0,33]}",
                    "scoreboard players set @e[type=pig,limit=1] test 2",
                    "scoreboard players get alice test", "scoreboard players list alice", "scoreboard objectives list",
                    "team list red", "bossbar add test 'Test'", "bossbar set test players alice", "bossbar list",
                    "waypoint modify alice color red")) {
                out.println("command\t" + command);
                commands.performPrefixedCommand(source, command);
            }
            server.getPlayerList().remove(bob);
            server.getPlayerList().remove(alice);
            return;
        }
        if (mode.equals("feedback")) {
            trees(source, dispatcher, inspector, List.of("help", "title", "tellraw", "playsound", "stopsound", "particle",
                "teleport", "tp", "kill", "summon", "effect", "give"));
            var commands = server.getCommands();
            commands.performPrefixedCommand(source.withSuppressedOutput(), "gamerule spawn_mobs false");
            var sender = source.withPosition(alice.position())
                .withCallback((ok, value) -> out.println("result\t" + ok + "\t" + value));
            audiences = feedback = true;
            int level = 0;
            for (var permissions : List.of(LevelBasedPermissionSet.ALL, LevelBasedPermissionSet.MODERATOR,
                    LevelBasedPermissionSet.GAMEMASTER, LevelBasedPermissionSet.ADMIN, LevelBasedPermissionSet.OWNER)) {
                for (var command : List.of("help", "help help", "help particle", "help playsound", "help title @a",
                        "help tellraw", "help stopsound", "help kick", "help stop", "help missing")) {
                    out.println("send\t" + level + "\t" + command);
                    commands.performPrefixedCommand(sender.withPermission(permissions), command);
                }
                level++;
            }
            for (var command : java.nio.file.Files.readAllLines(Path.of("commands.txt"))) {
                sound = command.contains("playsound ");
                out.println("send\t4\t" + command);
                commands.performPrefixedCommand(sender, command);
            }
            commands.performPrefixedCommand(source.withSuppressedOutput(), "execute in the_nether run tp witness 0.5 140 2.5");
            if (bob.level() == world) throw new AssertionError("witness stayed in the overworld");
            out.println("travel\twitness");
            for (var command : List.of("give @a carrot", "effect give @a luck", "effect clear @a luck",
                    "give witness apple", "effect give witness speed", "effect clear @a",
                    "effect clear @a", "effect give @a[distance=0..] strength")) {
                out.println("send\t4\t" + command);
                commands.performPrefixedCommand(sender, command);
            }
            audiences = feedback = false;
            server.getPlayerList().remove(bob);
            server.getPlayerList().remove(alice);
            return;
        }
        if (mode.equals("border-shots")) {
            borderShots(alice);
            server.getPlayerList().remove(bob);
            server.getPlayerList().remove(alice);
            return;
        }
        if (mode.equals("border-extra")) {
            borderEdges(alice);
            server.getPlayerList().remove(bob);
            server.getPlayerList().remove(alice);
            return;
        }
        if (mode.equals("border")) {
            var border = new RootCommandNode<CommandSourceStack>();
            border.addChild(dispatcher.getRoot().getChild("worldborder"));
            buffer.clear();
            ClientboundCommandsPacket.STREAM_CODEC.encode(buffer, new ClientboundCommandsPacket(border, inspector));
            out.println("tree\t" + ByteBufUtil.hexDump(buffer));
            var sender = source.withPosition(alice.position()).withCallback((ok, value) -> out.println("outcome\t" + ok + "\t" + value));
            for (String tail : List.of("get", "center ~ ~", "center 29999984.0 -29999984.0",
                    "center 29999984.1 0", "center 0 -29999984.1", "damage amount -1",
                    "damage buffer -1", "warning distance -1", "warning time -1", "set 10 -1", "set 0", "set 59999969", "set 100", "set 100",
                    "set 2.5", "get", "set 3.25", "set 100",
                    "center 0 0", "center 0 0", "center 24.1 -12.2", "center 30000000 1", "center 0.0 0.0",
                    "damage amount 0.2", "damage amount 1.5", "damage amount 1.5", "damage buffer 2.5", "damage buffer 2.5",
                    "warning distance 8", "warning distance 8", "warning time 20", "warning time 20",
                    "add 59999968", "set 50 20", "add 10", "set 99.75", "get", "set 100", "add -40", "get", "set 20 10", "add 10 2", "get", "set 15 5s")) {
                out.println("command\tworldborder " + tail);
                server.getCommands().performPrefixedCommand(sender, "worldborder " + tail);
            }
            out.println("plot");
            var edge = world.getWorldBorder();
            for (int input : new int[]{-3, 0, 1, 12, 30000000}) {
                var settings = new java.util.Properties();
                settings.setProperty("max-world-size", Integer.toString(input));
                var limit = new net.minecraft.server.dedicated.DedicatedServerProperties(settings).maxWorldSize;
                edge.setAbsoluteMaxSize(limit);
                out.printf("limit\t%d\t%d\t%s%n", input, limit, edge.getDistanceToBorder(0, 0));
            }
            for (double x : new double[]{-32, -30, -29.9, 29, 29.9, 30, 32}) {
                out.printf("clamp\t%s\t%d%n", x, edge.clampToBounds(x, 140, 0).getX());
            }
            alice.setGameMode(GameType.CREATIVE);
            alice.setPos(29.5, 140, 0.5);
            for (int x : new int[]{29, 30}) {
                var pos = new net.minecraft.core.BlockPos(x, 140, 1);
                world.setBlockAndUpdate(pos, net.minecraft.world.level.block.Blocks.STONE.defaultBlockState());
                alice.connection.handlePlayerAction(new ServerboundPlayerActionPacket(
                    ServerboundPlayerActionPacket.Action.START_DESTROY_BLOCK, pos, net.minecraft.core.Direction.UP));
                out.printf("dig\t%d\t%b%n", x, world.getBlockState(pos).isAir());
            }
            alice.setGameMode(GameType.SURVIVAL);
            for (double x : new double[]{29.5, 30.5, 32.5, 32.6, 34.5}) {
                alice.setPos(x, 140, 0);
                alice.setHealth(20);
                alice.setInvulnerableTime(0);
                alice.getFoodData().setFoodLevel(10);
                for (int tick = 0; tick < 12; tick++) {
                    world.tickNonPassenger(alice);
                    alice.doTick();
                    out.println("health\t" + x + "\t" + tick + "\t" + alice.getHealth());
                }
                alice.move(net.minecraft.world.entity.MoverType.SELF, new net.minecraft.world.phys.Vec3(0.9, 0, 0));
                out.println("move\t" + x + "\t" + alice.getX());
            }
            for (int tick = 0; tick < 25; tick++) world.getWorldBorder().tick();
            out.println("elapsed\t25");
            for (String command : List.of("execute in minecraft:the_nether run worldborder get",
                    "execute in minecraft:the_nether run worldborder set 42", "worldborder get",
                    "execute in minecraft:the_nether run tp @s 0 100 0",
                    "execute in minecraft:overworld run tp @s 0 140 0")) {
                out.println("extra\t" + command);
                server.getCommands().performPrefixedCommand(sender, command);
            }
            server.getPlayerList().remove(bob);
            server.getPlayerList().remove(alice);
            return;
        }
        if (List.of("functions", "data", "entities").contains(mode)) {
            List<String> names = switch (mode) {
                case "data" -> List.of("clear", "data", "item");
                case "entities" -> List.of("attribute", "damage", "ride", "rotate", "enchant", "swing", "compute");
                default -> List.of("function", "return", "schedule");
            };
            trees(source.withPosition(alice.position()), dispatcher, inspector, names);
            server.getPlayerList().remove(bob);
            server.getPlayerList().remove(alice);
            return;
        }
        if (mode.equals("edits")) {
            trees(source.withPosition(alice.position()), dispatcher, inspector, List.of("setblock", "fill", "clone", "fillbiome", "place"));
            server.getPlayerList().remove(bob);
            server.getPlayerList().remove(alice);
            return;
        }
        if (mode.equals("ticks")) {
            trees(source.withPosition(alice.position()), dispatcher, inspector, List.of("tick", "stopwatch", "random", "time", "version", "debug", "perf"));
            server.getPlayerList().remove(bob);
            server.getPlayerList().remove(alice);
            return;
        }
        if (mode.equals("locations")) {
            locations(source.withPosition(alice.position()), dispatcher, inspector);
            server.getPlayerList().remove(bob);
            server.getPlayerList().remove(alice);
            return;
        }
        if (execution) {
            execute(alice, source.withPosition(alice.position()), dispatcher, inspector);
            server.getPlayerList().remove(bob);
            server.getPlayerList().remove(alice);
            return;
        }
        if (timeData) {
            timeData(alice, source.withPosition(alice.position()));
            server.getPlayerList().remove(bob);
            server.getPlayerList().remove(alice);
            return;
        }
        if (timeClocks) {
            timeClocks(alice, source.withPosition(alice.position()), dispatcher, inspector);
            server.getPlayerList().remove(bob);
            server.getPlayerList().remove(alice);
            return;
        }
        buffer.clear();
        ClientboundCommandsPacket.STREAM_CODEC.encode(buffer, new ClientboundCommandsPacket(roots, inspector));
        out.println("tree\t" + ByteBufUtil.hexDump(buffer));
        var info = ClientInformation.createDefault();
        for (int view : new int[]{2, 3, 6, 10, 12, 16, 24, 32}) {
            bob.updateOptions(new ClientInformation(info.language(), view, info.chatVisibility(), info.chatColors(),
                info.modelCustomisation(), info.mainHand(), info.textFilteringEnabled(), info.allowsListing(), info.particleStatus()));
            server.getPlayerList().setViewDistance(view);
            bob.setPos(0.5, 140, 2.5);
            world.getChunkSource().move(bob);
            out.println("view\t" + view);
            for (int distance = 1; distance <= 520; distance++) {
                if (distance % 16 > 1 && distance % 16 != 15 && (distance < 328 || distance > 340)) continue;
                out.println("reset");
                alice.setPos(-2048, 140, 2.5);
                alice.doTick();
                bob.doTick();
                out.println("distance\t" + distance);
                alice.setPos(distance + 0.5, 140, 2.5);
                alice.doTick();
                bob.doTick();
            }
        }
        out.println("reset");
        alice.setPos(1.5, 140, 2.5);
        alice.doTick();
        bob.doTick();
        var commands = server.getCommands();
        commands.performPrefixedCommand(source, "scoreboard objectives add calc dummy");
        for (int a : new int[]{5, -5, 0}) {
            for (int b : new int[]{3, -3, 0}) {
                commands.performPrefixedCommand(source, "scoreboard players set a calc " + a);
                commands.performPrefixedCommand(source, "scoreboard players set b calc " + b);
                out.println("operation\t" + a + "\t" + b);
                commands.performPrefixedCommand(source, "scoreboard players operation a calc %= b calc");
            }
        }
        for (String command : List.of(
            "item replace entity alice armor.head with carved_pumpkin",
            "item replace entity alice armor.head with air",
            "item replace entity alice armor.head with zombie_head",
            "item replace entity alice armor.head with air",
            "scoreboard objectives add kills totalKillCount", "scoreboard objectives add kills dummy",
            "scoreboard objectives setdisplay sidebar kills", "scoreboard players set alice kills 2",
            "scoreboard objectives modify kills numberformat blank", "scoreboard players reset alice kills",
            "scoreboard objectives add hp health", "scoreboard objectives add jumps minecraft.custom:minecraft.jump",
            "scoreboard objectives add deaths deathCount", "scoreboard objectives add button trigger",
            "scoreboard players enable alice button", "trigger button", "trigger button",
            "team add red", "team join red @a", "team modify red friendlyFire false",
            "team modify red prefix '[Red]'", "team modify red nametagVisibility never", "team modify red collisionRule pushOtherTeams", "team modify red seeFriendlyInvisibles false", "team modify red deathMessageVisibility hideForOwnTeam",
            "scoreboard players display name alice kills 'abc'", "scoreboard players display numberformat alice kills fixed 'xyz'", "scoreboard objectives modify kills displayautoupdate true",
            "team modify red color red", "teammsg hello", "waypoint list", "waypoint modify alice color red",
            "bossbar add test 'Test'", "bossbar set test players alice", "bossbar set test value 45",
            "bossbar set test style notched_6", "bossbar set test visible false", "bossbar set test visible true",
            "summon zombie 1 140 2 {NoAI:1b,Tags:[first]}", "team join red @e[tag=first]",
            "damage @e[tag=first,name=Zombie,limit=1] 100 player_attack by alice",
            "summon zombie 1 140 2 {NoAI:1b,Tags:[second]}", "team join red @e[tag=second]",
            "kill @e[tag=second,name=Zombie,limit=1]",
            "damage alice 3", "kill witness",
            "summon pig 1 140 2 {NoAI:1b}", "damage @e[type=pig,limit=1] 30 player_attack by alice")) {
            out.println("command\t" + command);
            server.getCommands().performPrefixedCommand(source, command);
            alice.doTick();
        }
        alice.awardStat(net.minecraft.stats.Stats.JUMP);
        server.saveEverything(false, true, true);
        server.getPlayerList().remove(bob);
        server.getPlayerList().remove(alice);
    }
}
