import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.server.Bootstrap;
import net.minecraft.stats.Stats;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.properties.BedPart;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.storage.LevelData;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.phys.BlockHitResult;
import net.minecraft.world.phys.Vec3;

/** Ask a server player for a complete transition, including rotation and block cost. */
public final class RespawnProbe {
    static final BlockPos SITE = new BlockPos(8, 160, 8);

    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("respawn");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            try (var out = new PrintWriter("respawn.txt");
                 var binding = new PrintWriter("bind.txt")) {
                for (var key : java.util.List.of(Level.OVERWORLD, Level.NETHER)) {
                    var world = server.getLevel(key);
                    var player = player(world, "Sleeper", GameType.SURVIVAL);
                    for (String layout : new String[]{"open", "side", "boxed", "sealed", "missing"}) {
                        for (int yaw : new int[]{-90, 0, 90, 180}) {
                            sample(out, world, player, layout, yaw, false, true);
                        }
                    }
                    sample(out, world, player, "open", 45, true, true);
                    sample(out, world, player, "open", 45, false, false);
                    bind(binding, world, player);
                    sample(out, world, player, "missing", 45, true, true);
                    if (key == Level.OVERWORLD) {
                        try (var log = new PrintWriter("sleep.txt")) {
                            interactions(log, world, player);
                        }
                        try (var log = new PrintWriter("group.txt")) {
                            group(log, world, player);
                        }
                        try (var log = new PrintWriter("radius.txt")) {
                            radius(log, world, player);
                        }
                    } else {
                        sample(out, world, player, "empty", 45, false, false);
                        sample(out, world, player, "empty", 45, true, true);
                    }
                }
            }
            server.close();
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static ServerPlayer player(ServerLevel world, String name, GameType mode) {
        var server = world.getServer();
        var profile = new GameProfile(UUID.randomUUID(), name);
        var player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
        player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND),
            player, CommonListenerCookie.createInitial(profile, false)) {
            @Override public void send(Packet<?> packet) {}
        };
        player.setGameMode(mode);
        return player;
    }

    static void bind(PrintWriter log, ServerLevel world, ServerPlayer player) {
        var click = new BlockHitResult(Vec3.atCenterOf(SITE), Direction.UP, SITE, false);
        var point = LevelData.RespawnData.of(world.dimension(), SITE, 30, 40);
        player.setPos(9.5, 160, 8.5);
        player.setYRot(90);
        player.setXRot(35);
        for (String prior : new String[]{"none", "regular", "forced"}) {
            player.setRespawnPosition(prior.equals("none") ? null : new ServerPlayer.RespawnConfig(point, prior.equals("forced")), false);
            world.getBlockState(SITE).useWithoutItem(world, player, click);
            var home = player.getRespawnConfig();
            log.printf("%s %s %b %s %s%n", world.dimension().identifier(), prior, home.forced(),
                home.respawnData().yaw(), home.respawnData().pitch());
            if (player.isSleeping()) player.stopSleepInBed(true, true);
        }
    }

    static void group(PrintWriter log, ServerLevel world, ServerPlayer sleeper) {
        var server = world.getServer();
        var rules = world.getGameRules();
        var awake = player(world, "Awake", GameType.SURVIVAL);
        var observer = player(world, "Observer", GameType.SPECTATOR);
        var nether = server.getLevel(Level.NETHER);
        nether.addNewPlayer(player(nether, "Away", GameType.SURVIVAL));
        world.addNewPlayer(awake);
        world.addNewPlayer(observer);
        awake.setPos(10.5, 160, 8.5);
        observer.setPos(10.5, 160, 8.5);
        sleeper.setPos(9.5, 160, 8.5);
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(), "time set 6000");
        rules.set(GameRules.ADVANCE_TIME, true, server);
        rules.set(GameRules.ADVANCE_WEATHER, true, server);
        rules.set(GameRules.SPAWN_MOBS, false, server);
        rules.set(GameRules.PLAYERS_SLEEPING_PERCENTAGE, 51, server);
        var weather = world.getWeatherData();
        weather.setRainTime(1200);
        weather.setThunderTime(1200);
        weather.setRaining(true);
        weather.setThundering(true);
        world.setRainLevel(1);
        world.setThunderLevel(1);
        world.updateSkyBrightness();
        var click = new BlockHitResult(Vec3.atCenterOf(SITE), Direction.UP, SITE, false);
        var bed = Blocks.BED.red().defaultBlockState().setValue(BlockStateProperties.HORIZONTAL_FACING, Direction.NORTH);
        world.setBlock(SITE, bed.setValue(BlockStateProperties.BED_PART, BedPart.HEAD), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
        world.setBlock(SITE.south(), bed.setValue(BlockStateProperties.BED_PART, BedPart.FOOT), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
        world.getBlockState(SITE).useWithoutItem(world, sleeper, click);
        for (int tick = 1; tick <= 102; tick++) {
            if (tick == 102) rules.set(GameRules.PLAYERS_SLEEPING_PERCENTAGE, 50, server);
            world.tick(() -> true);
            for (var p : world.players()) p.doTick();
            if (tick == 1 || tick >= 99) {
                log.printf("%d %b %d %b %b", tick, sleeper.isSleeping(), world.getOverworldClockTime(),
                    weather.isRaining(), weather.isThundering());
                for (var p : java.util.List.of(sleeper, awake, observer)) {
                    log.printf(" %d", p.getStats().getValue(Stats.CUSTOM, Stats.TIME_SINCE_REST));
                }
                log.println();
            }
        }
    }

    // Put a single dry column at the edge of each square, then flood it too.
    static void radius(PrintWriter log, ServerLevel world, ServerPlayer player) {
        world.setRespawnData(LevelData.RespawnData.of(Level.OVERWORLD, SITE.above(30), 71, 24));
        player.setRespawnPosition(null, false);
        for (int radius : new int[]{0, 1, 2}) {
            world.getGameRules().set(GameRules.RESPAWN_RADIUS, radius, world.getServer());
            for (boolean flooded : new boolean[]{false, true}) {
                for (var pos : BlockPos.betweenClosed(SITE.offset(-2, 0, -2), SITE.offset(2, 0, 2))) {
                    var material = !flooded && pos.equals(SITE.offset(radius, 0, -radius)) ? Blocks.STONE : Blocks.WATER;
                    world.setBlock(pos, material.defaultBlockState(), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                }
                var result = player.findRespawnPositionAndUseSpawnBlock(true, entity -> {});
                log.printf("%d %b %s %s %s %s %s%n", radius, flooded, result.position().x, result.position().y,
                    result.position().z, result.yRot(), result.xRot());
            }
        }
    }

    static void interactions(PrintWriter log, ServerLevel world, ServerPlayer player) {
        world.addNewPlayer(player);
        var server = world.getServer();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        for (var kind : java.util.List.of(Blocks.BED.red(), Blocks.STRAW_BED)) {
            for (int ticks : new int[]{6000, 12521, 12522, 12523, 12540, 18000, 23477, 23478, 23479}) {
                server.getCommands().performPrefixedCommand(source, "time set " + ticks);
                world.updateSkyBrightness();
                var bed = kind.defaultBlockState().setValue(BlockStateProperties.HORIZONTAL_FACING, Direction.NORTH);
                world.setBlock(SITE, bed.setValue(BlockStateProperties.BED_PART, BedPart.HEAD), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                world.setBlock(SITE.south(), bed.setValue(BlockStateProperties.BED_PART, BedPart.FOOT), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                player.setRespawnPosition(null, false);
                player.setPos(9.5, 160, 8.5);
                player.setYRot(90);
                player.setXRot(35);
                var click = new BlockHitResult(Vec3.atCenterOf(SITE), Direction.UP, SITE, false);
                player.awardStat(Stats.CUSTOM.get(Stats.TIME_SINCE_REST), 20);
                world.getBlockState(SITE).useWithoutItem(world, player, click);
                var stats = player.getStats();
                log.printf("%s %d %b %b %s %d %d %d", kind.getDescriptionId(), ticks, player.getRespawnConfig() != null,
                    player.isSleeping(), player.getY(), stats.getValue(Stats.CUSTOM, Stats.SLEEP_IN_BED),
                    stats.getValue(Stats.CUSTOM, Stats.SLEEP_IN_STRAW_BED), stats.getValue(Stats.CUSTOM, Stats.TIME_SINCE_REST));
                if (player.isSleeping()) {
                    player.stopSleepInBed(true, true);
                }
                log.printf(" %b %s %s %s %s %s%n", world.getBlockState(SITE).isAir(), player.getX(), player.getY(),
                    player.getZ(), player.getYRot(), player.getXRot());
            }
        }
    }

    static void sample(PrintWriter out, ServerLevel world, ServerPlayer player, String layout, int yaw,
                       boolean forced, boolean death) {
        boolean anchor = world.dimension() == Level.NETHER;
        var charges = BlockStateProperties.RESPAWN_ANCHOR_CHARGES;
        for (var pos : BlockPos.betweenClosed(SITE.offset(-3, -1, -3), SITE.offset(3, 3, 3))) {
            boolean wall = switch (layout) {
                case "side" -> pos.getX() > SITE.getX() || pos.getZ() < SITE.getZ();
                case "boxed" -> !pos.equals(SITE) && !pos.equals(SITE.above()) && !pos.equals(SITE.above(2));
                case "sealed" -> true;
                default -> false;
            };
            var material = pos.getY() < SITE.getY() || wall ? Blocks.STONE : Blocks.AIR;
            world.setBlock(pos, material.defaultBlockState(), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
        }
        if (!layout.equals("missing")) {
            if (anchor) {
                var state = Blocks.RESPAWN_ANCHOR.defaultBlockState().setValue(charges, layout.equals("empty") ? 0 : 2);
                world.setBlock(SITE, state, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
            } else {
                var bed = Blocks.BED.red().defaultBlockState().setValue(BlockStateProperties.HORIZONTAL_FACING, Direction.NORTH);
                world.setBlock(SITE, bed.setValue(BlockStateProperties.BED_PART, BedPart.HEAD), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                world.setBlock(SITE.south(), bed.setValue(BlockStateProperties.BED_PART, BedPart.FOOT), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
            }
        }
        var point = LevelData.RespawnData.of(world.dimension(), SITE, yaw, 35);
        player.setRespawnPosition(new ServerPlayer.RespawnConfig(point, forced), false);
        var result = player.findRespawnPositionAndUseSpawnBlock(death, entity -> {});
        var pos = result.position();
        out.printf("%s %s %d %b %b %s %s %s %s %s %s %d%n", anchor ? "anchor" : "bed", layout, yaw,
            forced, death, result.missingRespawnBlock(), pos.x, pos.y, pos.z, result.yRot(), result.xRot(),
            world.getBlockState(SITE).getOptionalValue(charges).orElse(-1));
    }
}
