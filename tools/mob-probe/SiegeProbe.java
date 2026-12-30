import net.minecraft.core.BlockPos;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.Difficulty;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.ai.village.VillageSiege;
import net.minecraft.world.entity.ai.village.poi.PoiTypes;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.phys.AABB;

final class SiegeProbe {
    static final AABB area = new AABB(-96, -64, -96, 96, 200, 96);

    static int collect(ServerLevel world, int tick, boolean show) {
        var group = world.getEntities(EntityTypes.ZOMBIE, area, e -> true);
        for (var mob : group) {
            if (show) MobProbe.dump.printf("spawn %d %s %s %s %s%n", tick, mob.getX(), mob.getY(), mob.getZ(), mob.getYRot());
            mob.discard();
        }
        return group.size();
    }

    static void claim(ServerLevel world, BlockPos site) {
        var poi = world.getPoiManager();
        poi.add(site, PoiTypes.HOME);
        poi.take(h -> h.equals(PoiTypes.HOME), (h,p) -> p.equals(site), site, 1).orElseThrow();
        poi.tick(() -> true);
    }

    static void time(ServerLevel world, int tick) {
        var server = world.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(),
            "time set " + (tick - 1));
        world.clockManager().tick();
        world.updateSkyBrightness();
    }

    // Seed each night separately so a failed placement cannot shift the next night's roll.
    static void rate(ServerLevel world, String label, int nights) {
        int hits = 0;
        for (int seed = 0; seed < nights; seed++) {
            world.getRandom().setSeed(seed);
            new VillageSiege().tick(world, true);
            hits += collect(world, 0, false);
        }
        MobProbe.dump.printf("rate %s %d %d%n", label, nights, hits);
    }

    static void run(ServerLevel world) throws Exception {
        var server = world.getServer();
        var rules = world.getGameRules();
        rules.set(GameRules.SPAWN_MOBS, false, server);
        server.setDifficulty(Difficulty.NORMAL, true);
        world.setSpawnSettings(true);
        MobProbe.forceArea(world, 4);
        var player = new MobProbe.CombatClient().join(world, "Watcher");
        player.setGameMode(GameType.CREATIVE);
        player.teleportTo(8.5, -60, 8.5);
        MobProbe.tickN(world, 30);
        var home = player.blockPosition();
        var out = MobProbe.dump;
        if (System.getenv("SIEGE_LIFE") != null) {
            life(world, player);
            return;
        }
        time(world, 18000);
        rate(world, "empty", 256);
        claim(world, home);
        for (int x : new int[]{-17, -16, 31, 32})
            out.println("edge " + x + " " + world.isVillage(new BlockPos(x, -60, 8)));
        for (int tick : new int[]{17999, 18000, 18001}) {
            time(world, tick);
            rate(world, "clock" + tick, 4096);
        }
        for (int x = -2; x <= 2; x++) for (int z = -2; z <= 2; z++)
            if (x != 0 || z != 0) claim(world, home.offset(16*x, 0, 16*z));
        time(world, 18000);
        rate(world, "many", 4096);
        int rolls = 0;
        for (int seed = 0; seed < 4096; seed++) {
            var siege = new VillageSiege();
            time(world, 18000);
            world.getRandom().setSeed(seed);
            for (int i = 0; i < 60; i++) {
                siege.tick(world, true);
                if (collect(world, i, false) != 0) { rolls++; break; }
                world.clockManager().tick();
            }
        }
        out.println("nights 4096 " + rolls);
        time(world, 18001);
        MobProbe.cmd(world, "time set midnight");
        rate(world, "set", 256);
        var frozen = new VillageSiege();
        for (int i = 0; i < 8; i++) {
            world.getRandom().setSeed(i == 0 ? 0 : 1);
            frozen.tick(world, true);
            collect(world, i, true);
        }
        MobProbe.cmd(world, "gamerule advance_time false");
        world.clockManager().tick();
        rate(world, "paused", 256);
        MobProbe.cmd(world, "gamerule advance_time true");
        time(world, 18000);
        MobProbe.cmd(world, "fillbiome 8 -60 8 11 -57 11 mushroom_fields");
        rate(world, "mushroom", 256);
        MobProbe.cmd(world, "fillbiome 8 -60 8 11 -57 11 plains");
        player.setGameMode(GameType.SPECTATOR);
        rate(world, "spectator", 256);
        player.setGameMode(GameType.CREATIVE);
        for (String scenario : new String[]{"steady", "leave", "late", "disabled", "dawn", "save"}) {
            var wave = new VillageSiege();
            time(world, 18000);
            if (scenario.equals("late")) player.setPos(200, 80, 200);
            out.println("wave " + scenario);
            for (int i = 0; i < 84; i++) {
                if (i == 8) {
                    if (scenario.equals("leave")) player.setPos(200, 80, 200);
                    if (scenario.equals("dawn")) time(world, 6000);
                    if (scenario.equals("save")) server.saveAllChunks(false, true, false);
                }
                if (i == 20) {
                    player.setPos(8.5, -60, 8.5);
                    if (scenario.equals("dawn")) time(world, 18050);
                }
                // Hold placement draws fixed independently of the previous zombie's gear.
                world.getRandom().setSeed(0);
                wave.tick(world, !scenario.equals("disabled") || i < 8 || i >= 20);
                collect(world, i, true);
                world.clockManager().tick();
            }
        }
        server.tickRateManager().setFrozen(false);
        server.tickRateManager().tick();
        rules.set(GameRules.SPAWN_MOBS, true, server);
        rules.set(GameRules.SPAWN_MONSTERS, true, server);
        // Hold the ordinary monster cap full while testing the level tick.
        for (int i = 0; i < 80; i++) {
            var husk = EntityTypes.HUSK.create(world, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
            husk.setNoAi(true);
            husk.setPos(i % 10, -60, i / 10);
            world.addFreshEntity(husk);
        }
        for (String label : new String[]{"normal", "spectator", "monsters", "mobs", "peaceful"}) {
            server.setDifficulty(label.equals("peaceful") ? Difficulty.PEACEFUL : Difficulty.NORMAL, true);
            world.setSpawnSettings(!label.equals("peaceful"));
            player.setGameMode(label.equals("spectator") ? GameType.SPECTATOR : GameType.CREATIVE);
            rules.set(GameRules.SPAWN_MONSTERS, !label.equals("monsters"), server);
            rules.set(GameRules.SPAWN_MOBS, !label.equals("mobs"), server);
            int hits = 0;
            for (int i = 0; i < 128; i++) {
                time(world, 6000);
                MobProbe.tickN(world, 2);
                collect(world, 0, false);
                time(world, 18000);
                world.getRandom().setSeed(i * 1234567L);
                world.tick(() -> true);
                world.clockManager().tick();
                MobProbe.tickN(world, 4);
                if (collect(world, 0, false) > 0) hits++;
            }
            out.println("whole " + label + " 128 " + hits);
            out.flush();
        }
        server.setDifficulty(Difficulty.NORMAL, true);
        world.setSpawnSettings(true);
        rules.set(GameRules.SPAWN_MOBS, false, server);
        collect(world, 0, false);
        MobProbe.cmd(world, "fill -48 -61 -48 63 -61 63 sea_lantern");
        var light = world.getChunkSource().getLightEngine();
        for (int x = -3; x <= 3; x++) for (int z = -3; z <= 3; z++) {
            var ready = light.waitForPendingTasks(x, z);
            while (!ready.isDone()) {
                light.tryScheduleUpdate();
                world.getChunkSource().pollTask();
            }
        }
        time(world, 18000);
        out.println("light " + world.getBrightness(net.minecraft.world.level.LightLayer.BLOCK, home));
        rate(world, "lit", 1024);
        server.getPlayerList().remove(player);
    }

    static class Viewer extends MobProbe.CombatClient {
        int adds, removes, bars;
        final java.util.Set<Integer> seen = new java.util.HashSet<>();
        @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                io.netty.channel.ChannelFutureListener listener, boolean flush) {
            if (packet instanceof net.minecraft.network.protocol.game.ClientboundAddEntityPacket p && p.getType() == EntityTypes.ZOMBIE) {
                adds++;
                seen.add(p.getId());
            }
            if (packet instanceof net.minecraft.network.protocol.game.ClientboundRemoveEntitiesPacket p)
                for (int id : p.entityIds()) if (seen.remove(id)) removes++;
            if (packet instanceof net.minecraft.network.protocol.game.ClientboundBossEventPacket) bars++;
            super.send(packet, listener, flush);
        }
    }

    static void life(ServerLevel world, net.minecraft.server.level.ServerPlayer player) throws Exception {
        var server = world.getServer();
        var out = MobProbe.dump;
        var home = player.blockPosition();
        server.tickRateManager().setFrozen(false);
        server.tickRateManager().tick();
        time(world, 18010);
        if (System.getenv("SIEGE_LIFE").equals("reload")) {
            for (int x = -2; x <= 2; x++) for (int z = -2; z <= 2; z++)
                if (!world.getPoiManager().existsAtPosition(PoiTypes.HOME.unwrapKey().orElseThrow(), home.offset(16*x, 0, 16*z))) claim(world, home.offset(16*x, 0, 16*z));
            out.println("restored " + world.getEntities(EntityTypes.ZOMBIE, area, e -> true).size());
            for (int i = 0; i < 60; i++) world.tickCustomSpawners(true);
            out.println("later " + collect(world, 0, false));
            server.getPlayerList().remove(player);
            return;
        }
        for (int x = -2; x <= 2; x++) for (int z = -2; z <= 2; z++)
            claim(world, home.offset(16*x, 0, 16*z));
        time(world, 6000);
        world.tickCustomSpawners(true);
        time(world, 18000);
        for (int i = 0; i < 10; i++) {
            world.getRandom().setSeed(0);
            world.tickCustomSpawners(true);
            world.clockManager().tick();
        }
        out.println("before " + world.getEntities(EntityTypes.ZOMBIE, area, e -> true).size());
        var client = new Viewer();
        var late = client.join(world, "Late");
        late.setGameMode(GameType.CREATIVE);
        for (int step = 0; step < 5; step++) {
            var level = step == 3 ? server.getLevel(net.minecraft.world.level.Level.NETHER) : world;
            double x = step == 1 ? 500 : 8;
            late.teleportTo(level, x, -60, -20, java.util.Set.of(), 0, 0, true);
            late.connection.handleAcceptPlayerLoad(new net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket());
            StandProbe.accept(late);
            MobProbe.tickN(level, 2);
            level.getChunkSource().move(late);
            for (int i = 0; i < 40; i++) {
                if (i % 5 == 0) { level.tick(() -> true); level.getChunkSource().move(late); }
                late.connection.chunkSender.sendNextChunks(late);
                late.connection.chunkSender.onChunkBatchReceivedByClient(64);
            }
            MobProbe.tickN(world, 5);
            out.printf("view %.0f %d %d %d%n", x, client.adds, client.removes, client.bars);
        }
        server.getPlayerList().remove(late);
        server.getPlayerList().remove(player);
        server.saveAllChunks(false, true, false);
        if (System.getenv("SIEGE_LIFE").equals("save")) return;
        for (int x = -4; x <= 4; x++) for (int z = -4; z <= 4; z++) world.setChunkForced(x, z, false);
        for (int i = 0; i < 500 && world.hasChunk(1, -2); i++) {
            world.tick(() -> true);
            for (int j = 0; j < 256 && world.getChunkSource().pollTask(); j++) {}
        }
        out.println("loaded " + world.hasChunk(1, -2));
        for (int i = 0; i < 9; i++) world.tickCustomSpawners(true);
        out.println("ticking " + world.hasChunk(1, -2));
        MobProbe.forceArea(world, 4);
        out.println("back " + world.getEntities(EntityTypes.ZOMBIE, area, e -> true).size());
        for (int i = 0; i < 60; i++) world.tickCustomSpawners(true);
        out.println("end " + world.getEntities(EntityTypes.ZOMBIE, area, e -> true).size());
    }
}
