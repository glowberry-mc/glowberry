import java.util.List;
import net.minecraft.core.BlockPos;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.Difficulty;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.phys.Vec3;

/** Observe head metadata and freshly launched skulls without ticking the projectiles. */
final class WitherProbe {
    static void record(ServerLevel world) throws Exception {
        MobProbe.flatGround(world);
        world.getServer().setDifficulty(Difficulty.NORMAL, true);
        roses(world);
        rubble(world);
        for (int hits : new int[]{0, 1, 2}) {
            for (int seed = 0; seed < 128; seed++) idle(world, hits, seed);
        }
        var player = MobProbe.anchor(world, 54, 8.5, 100, 16.5, false);
        player.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);
        heads(world, "player", 0);
        player.setGameMode(net.minecraft.world.level.GameType.CREATIVE);
        heads(world, "creative", 0);
        player.setGameMode(net.minecraft.world.level.GameType.SPECTATOR);
        heads(world, "spectator", 0);
        for (var plot : List.of("single", "pair", "undead", "high", "above", "up", "down", "diagonal",
                "side", "far", "long", "edge", "late", "closer", "outside", "lost", "wall", "chase")) {
            int runs = switch (plot) {
                case "single", "pair" -> 256;
                case "chase" -> 16;
                default -> 4;
            };
            for (int seed = 0; seed < runs; seed++) heads(world, plot, seed);
        }
    }

    static Mob boss(ServerLevel world, int seed) {
        var boss = EntityTypes.WITHER.create(world, EntitySpawnReason.COMMAND);
        boss.setPos(8.5, 100, 8.5);
        boss.getRandom().setSeed(seed * 7919L + 17);
        world.addFreshEntity(boss);
        return boss;
    }

    static void roses(ServerLevel world) {
        var at = new BlockPos(12, 100, 8);
        var rules = world.getGameRules();
        for (var plot : List.of("dirt", "rock", "occupied", "grief", "drops", "neither", "skull")) {
            rules.set(GameRules.MOB_GRIEFING, !plot.equals("grief") && !plot.equals("neither"), world.getServer());
            rules.set(GameRules.MOB_DROPS, !plot.equals("drops") && !plot.equals("neither"), world.getServer());
            world.setBlockAndUpdate(at.below(), (plot.equals("rock") ? Blocks.STONE : Blocks.DIRT).defaultBlockState());
            world.setBlockAndUpdate(at, (plot.equals("occupied") ? Blocks.SHORT_GRASS : Blocks.AIR).defaultBlockState());
            var boss = boss(world, 1);
            boss.setHealth(180);
            var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
            pig.setPos(12.5, 100, 8.5);
            pig.setHealth(1);
            world.addFreshEntity(pig);
            if (plot.equals("skull")) {
                var shot = EntityTypes.WITHER_SKULL.create(world, EntitySpawnReason.COMMAND);
                shot.setOwner(boss);
                shot.setPos(11.5, 100.4, 8.5);
                shot.setDeltaMovement(1, 0, 0);
                world.addFreshEntity(shot);
                world.tickNonPassenger(shot);
            } else pig.hurtServer(world, world.damageSources().mobAttack(boss), 8);
            int count = 0;
            for (var item : world.getEntitiesOfClass(ItemEntity.class, pig.getBoundingBox().inflate(5))) {
                if (item.getItem().is(Items.WITHER_ROSE)) count += item.getItem().getCount();
                item.discard();
            }
            MobProbe.dump.printf("rose %s %s %d %.1f%n", plot, world.getBlockState(at).is(Blocks.WITHER_ROSE), count, boss.getHealth());
            pig.discard();
            boss.discard();
            world.setBlockAndUpdate(at, Blocks.AIR.defaultBlockState());
            world.setBlockAndUpdate(at.below(), Blocks.AIR.defaultBlockState());
        }
    }

    static void rubble(ServerLevel world) {
        var at = new BlockPos(8, 100, 8);
        for (var plot : List.of("plain", "repeat", "off", "late", "immune")) {
            var rules = world.getGameRules();
            rules.set(GameRules.MOB_GRIEFING, !plot.equals("late"), world.getServer());
            var boss = boss(world, 1);
            for (var pos : BlockPos.betweenClosed(at.offset(-2, -1, -2), at.offset(2, 4, 2))) {
                if (pos.getX() == 8 && pos.getZ() == 8 && pos.getY() >= 100) continue;
                world.setBlockAndUpdate(pos, (pos.equals(at.east()) ? Blocks.BEDROCK : Blocks.OBSIDIAN).defaultBlockState());
            }
            var source = plot.equals("immune") ? world.damageSources().drown() : world.damageSources().generic();
            boss.hurtServer(world, source, 3);
            int first = 0;
            for (int tick = 1; tick <= 32; tick++) {
                if (tick == 12) {
                    if (plot.equals("repeat")) boss.hurtServer(world, source, 3);
                    rules.set(GameRules.MOB_GRIEFING, !plot.equals("off"), world.getServer());
                }
                boss.setPos(8.5, 100, 8.5);
                boss.setDeltaMovement(Vec3.ZERO);
                world.tickNonPassenger(boss);
                if (first == 0 && world.isEmptyBlock(at.west())) first = tick;
            }
            var holes = new StringBuilder();
            for (var pos : BlockPos.betweenClosed(at.offset(-2, -1, -2), at.offset(2, 4, 2))) {
                if (pos.getX() == 8 && pos.getZ() == 8 && pos.getY() >= 100) continue;
                if (world.isEmptyBlock(pos)) holes.append(pos.getX()-6).append(pos.getY()-99).append(pos.getZ()-6);
                world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
            }
            int count = 0;
            for (var item : world.getEntitiesOfClass(ItemEntity.class, boss.getBoundingBox().inflate(6))) {
                if (item.getItem().is(Items.OBSIDIAN)) count += item.getItem().getCount();
                item.discard();
            }
            MobProbe.dump.printf("break %s %d %d -%s%n", plot, first, count, holes);
            boss.discard();
        }
    }

    // No targets. Compare how quickly a side fires after the boss takes damage.
    static void idle(ServerLevel world, int hits, int seed) {
        var boss = boss(world, seed);
        int first = 0, second = 0;
        for (int t = 1; t <= 400 && second == 0; t++) {
            boss.setPos(8.5, 100, 8.5);
            boss.setDeltaMovement(Vec3.ZERO);
            if (t == 1 && hits > 0 || t == 15 && hits > 1)
                boss.hurtServer(world, world.damageSources().generic(), 1);
            world.tickNonPassenger(boss);
            for (var shot : world.getEntities(boss, boss.getBoundingBox().inflate(6), e -> e.getType() == EntityTypes.WITHER_SKULL)) {
                if (first == 0) first = t;
                else second = t;
                shot.discard();
            }
        }
        MobProbe.dump.printf("idle %d %d %d %d%n", hits, seed, first, second);
        boss.discard();
    }

    static void heads(ServerLevel world, String plot, int seed) {
        var boss = boss(world, seed);
        Mob target = plot.equals("undead") ? EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND)
            : EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
        double distance = switch (plot) {
            case "side" -> 20;
            case "far" -> 21;
            case "long" -> 30;
            case "edge" -> 40;
            case "outside" -> 41;
            case "chase" -> 30;
            default -> 6;
        };
        int altitude = switch (plot) {
            case "high" -> 110;
            case "above" -> 115;
            case "up" -> 112;
            case "down" -> 90;
            default -> 100;
        };
        target.setPos(8.5, altitude, 8.5 + distance);
        if (plot.equals("diagonal")) target.setPos(24.5, 100, 24.5);
        if (!plot.equals("late")) world.addFreshEntity(target);
        var other = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
        if (plot.equals("pair")) {
            other.setPos(8.5, 100, 0.5);
            world.addFreshEntity(other);
        }
        String last = "";
        double speed = 0;
        int ticks = plot.equals("chase") ? 600 : plot.equals("wall") ? 300 : 140;
        for (int t = 1; t <= ticks; t++) {
            if (plot.equals("chase")) {
                if (t == 201) boss.setHealth(140);
                if (t % 100 == 0) target.setPos(8.5, 100, target.getZ() > 10 ? 4.5 : 38.5);
            } else {
                boss.setPos(8.5, 100, 8.5);
                boss.setDeltaMovement(Vec3.ZERO);
            }
            if (t == 25 && plot.equals("late")) world.addFreshEntity(target);
            if (t == 25 && plot.equals("closer")) {
                other.setPos(8.5, 100, 5.5);
                world.addFreshEntity(other);
            }
            if (t == 50 && plot.equals("lost")) target.discard();
            if (t == 50 && plot.equals("wall")) for (int y = 99; y <= 105; y++)
                world.setBlockAndUpdate(new BlockPos(8, y, 11), Blocks.STONE.defaultBlockState());
            world.tickNonPassenger(boss);
            speed = Math.max(speed, boss.getDeltaMovement().length());
            int[] ids = new int[3];
            var data = boss.getEntityData().getNonDefaultValues();
            if (data != null) for (var value : data) if (value.id() >= 16 && value.id() <= 18) {
                int id = (int)value.value();
                ids[value.id()-16] = id == target.getId() ? 1 : id == other.getId() ? 2 : 3;
            }
            String now = "" + ids[0] + ids[1] + ids[2];
            if (!plot.equals("chase") && !last.equals(now)) MobProbe.dump.printf("heads %s %d %d %s%n", plot, seed, t, now);
            last = now;
            for (var shot : world.getEntities(boss, boss.getBoundingBox().inflate(6), e -> e.getType() == EntityTypes.WITHER_SKULL)) {
                var v = shot.getDeltaMovement();
                if (!plot.equals("chase")) MobProbe.dump.printf("shot %s %d %d %.3f %.3f %.3f %.6f %.6f %.6f%n", plot, seed, t,
                    shot.getX()-8.5, shot.getY()-100, shot.getZ()-8.5, v.x, v.y, v.z);
                shot.discard();
            }
        }
        if (plot.equals("chase")) MobProbe.dump.printf("chase %d %.6f %.1f%n", seed, speed, target.getHealth());
        if (plot.equals("wall")) for (int y = 99; y <= 105; y++)
            world.setBlockAndUpdate(new BlockPos(8, y, 11), Blocks.AIR.defaultBlockState());
        target.discard();
        if (plot.equals("pair") || plot.equals("closer")) other.discard();
        boss.discard();
    }
}
