import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Optional;
import java.util.UUID;
import java.util.function.Predicate;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.ClientGamePacketListener;
import net.minecraft.network.protocol.game.ClientboundEntityPositionSyncPacket;
import net.minecraft.network.protocol.game.ClientboundMoveEntityPacket;
import net.minecraft.network.protocol.game.ClientboundTeleportEntityPacket;
import net.minecraft.network.protocol.game.VecDeltaCodec;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerEntity;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.Difficulty;
import net.minecraft.world.damagesource.DamageSource;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.UpdateInterval;
import net.minecraft.world.entity.ai.attributes.Attributes;
import net.minecraft.world.entity.ai.goal.RandomStrollGoal;
import net.minecraft.world.phys.Vec3;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.ServerLevelData;

/** Measures motion and reach on an offline vanilla game-test world. */
public final class MovementProbe {
    private static final double X = 8.5;
    private static final double Z = 8.5;

    public static void main(String[] args) {
        try {
            run(args);
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    private static void run(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("movement");
        var packs = ServerPacksSource.createPackRepository(storage);
        var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
        try (var trace = new PrintWriter(Files.newBufferedWriter(Path.of("vanilla.txt")))) {
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            var world = server.overworld();
            server.setDifficulty(Difficulty.NORMAL, true);
            world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
            world.getGameRules().set(GameRules.RANDOM_TICK_SPEED, 0, server);
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "time set midnight");
            // Give pathfinding a loaded area in every direction, including for wandering.
            for (int z = -1; z <= 2; z++) {
                for (int x = -1; x <= 1; x++) world.getChunk(x, z);
            }
            int y = world.getHeight(net.minecraft.world.level.levelgen.Heightmap.Types.MOTION_BLOCKING, 8, 8);
            var player = new StationaryPlayer(server, world, trace);
            player.setPos(X, y, Z + 20);
            player.setGameMode(GameType.SURVIVAL);
            world.addNewPlayer(player);
            if (args.length > 0 && args[0].equals("support")) {
                OffsetProbe.support(world, trace);
                if (trace.checkError()) throw new IllegalStateException("Could not write trace");
                return;
            }
            if (args.length > 0 && args[0].equals("offset")) {
                OffsetProbe.record(world, player, trace);
                if (trace.checkError()) throw new IllegalStateException("Could not write trace");
                return;
            }

            sample(world, player, "adult", EntityTypes.ZOMBIE, false, y, 20, 210);
            sample(world, player, "baby", EntityTypes.ZOMBIE, true, y, 20, 120);
            sample(world, player, "boosted", EntityTypes.ZOMBIE, false, y, 20, 1);
            sample(world, player, "skeleton", EntityTypes.SKELETON, false, y, 20, 100);
            sample(world, player, "tempt", EntityTypes.COW, false, y, 8, 100);
            sample(world, player, "stroll", EntityTypes.COW, false, y, 0, 800);
            for (int z = 0; z < 32; z++) {
                for (int x = 7; x <= 9; x++) {
                    world.setBlock(new BlockPos(x, y - 1, z), Blocks.ICE.defaultBlockState(), Block.UPDATE_ALL);
                }
            }
            sample(world, player, "ice", EntityTypes.ZOMBIE, false, y, 20, 50);
            world.removePlayerImmediately(player, Entity.RemovalReason.DISCARDED);
            if (trace.checkError()) throw new IllegalStateException("Could not write trace");
        }
    }

    private static void sample(ServerLevel world, StationaryPlayer player, String name,
                               EntityType<? extends Mob> type, boolean baby, int y, int distance, int ticks) {
        var mob = type.create(world, EntitySpawnReason.COMMAND);
        mob.setBaby(baby);
        mob.getRandom().setSeed(42);
        mob.setPos(X, y, Z);
        mob.setOnGroundWithMovement(true, new Vec3(0, -0.0784, 0));
        mob.setDeltaMovement(0, -0.0784, 0);
        player.setPos(X, y, Z + distance);
        player.setGameMode(distance == 0 ? GameType.SPECTATOR : GameType.SURVIVAL);
        player.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(name.equals("tempt") ? Items.WHEAT : Items.AIR));
        if (name.equals("boosted")) mob.getAttribute(Attributes.MOVEMENT_SPEED).setBaseValue(1.5);
        if (type == EntityTypes.SKELETON) {
            // Increase detection range so the skeleton starts outside bow range.
            mob.getAttribute(Attributes.FOLLOW_RANGE).setBaseValue(32);
            mob.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.BOW));
        }
        world.addFreshEntity(mob);
        if (type != EntityTypes.COW) {
            // Start with a target so the sample excludes the random detection delay.
            mob.setTarget(player);
        }
        if (name.equals("stroll")) {
            mob.getGoalSelector().getAvailableGoals().stream()
                .map(goal -> goal.getGoal())
                .filter(goal -> goal instanceof RandomStrollGoal)
                .map(goal -> (RandomStrollGoal) goal)
                .findFirst().orElseThrow().trigger();
        }
        player.name = name;
        var viewer = new Viewer(player, mob.position());
        player.viewer = viewer;
        var tracker = new ServerEntity(world, mob, UpdateInterval.periodic(type.updateInterval()), type.trackDeltas(), viewer);
        for (int tick = 1; tick <= ticks; tick++) {
            player.tick = tick;
            // Melee goal activation uses the level clock even when ticks are driven manually.
            ((ServerLevelData) world.getLevelData()).setGameTime(1000 + tick);
            world.tickNonPassenger(mob);
            tracker.sendChanges();
            var pos = mob.position();
            var velocity = mob.getDeltaMovement();
            player.trace.printf(java.util.Locale.ROOT, "move %s %d %.12f %.12f %.12f %.12f %.12f %.12f %b %.9f%n",
                name, tick, pos.x, pos.y, pos.z, velocity.x, velocity.y, velocity.z, mob.onGround(), mob.getSpeed());
        }
        if (name.equals("adult") || name.equals("baby")) {
            mob.setPos(X, y, Z);
            range(mob, player, name, "straight", 0, 0, 1);
            range(mob, player, name, "corner", 1, 0, 1);
            range(mob, player, name, "above", 0, 1, 0);
            range(mob, player, name, "below", 0, -1, 0);
        }
        mob.discard();
    }

    private static void range(Mob mob, StationaryPlayer player, String name, String direction,
                              int x, int y, int z) {
        double lower = 0;
        double upper = 4;
        for (int i = 0; i < 40; i++) {
            double offset = (lower + upper) / 2;
            player.setPos(mob.getX() + x * offset, mob.getY() + y * offset, mob.getZ() + z * offset);
            if (mob.isWithinMeleeAttackRange(player)) lower = offset;
            else upper = offset;
        }
        player.setPos(mob.getX() + x * lower, mob.getY() + y * lower, mob.getZ() + z * lower);
        player.trace.printf(java.util.Locale.ROOT, "reach %s %s %.12f %.12f%n",
            name, direction, lower, boxGap(mob, player));
    }

    private static double boxGap(Entity mob, Entity target) {
        var a = mob.getBoundingBox();
        var b = target.getBoundingBox();
        double x = Math.max(0, Math.max(b.minX - a.maxX, a.minX - b.maxX));
        double y = Math.max(0, Math.max(b.minY - a.maxY, a.minY - b.maxY));
        double z = Math.max(0, Math.max(b.minZ - a.maxZ, a.minZ - b.maxZ));
        return Math.hypot(Math.hypot(x, z), y);
    }

    private static final class Viewer implements ServerEntity.Synchronizer {
        final StationaryPlayer player;
        final VecDeltaCodec position = new VecDeltaCodec();

        Viewer(StationaryPlayer player, Vec3 start) {
            this.player = player;
            position.setBase(start);
        }

        @Override
        public void sendToTrackingPlayers(Packet<? super ClientGamePacketListener> packet) {
            Vec3 end;
            String kind;
            if (packet instanceof ClientboundMoveEntityPacket move && move.hasPosition()) {
                end = move.getPositionDelta().decode(position).endPosition();
                kind = "relative";
            } else if (packet instanceof ClientboundEntityPositionSyncPacket sync) {
                end = sync.position().endPosition();
                kind = "sync";
            } else if (packet instanceof ClientboundTeleportEntityPacket teleport && teleport.relatives().isEmpty()) {
                end = teleport.change().position();
                kind = "teleport";
            } else {
                return;
            }
            position.setBase(end);
            player.trace.printf(java.util.Locale.ROOT, "packet %s %d %s %.12f %.12f %.12f%n",
                player.name, player.tick, kind, end.x, end.y, end.z);
        }

        @Override
        public void sendToTrackingPlayersAndSelf(Packet<? super ClientGamePacketListener> packet) {
            sendToTrackingPlayers(packet);
        }

        @Override
        public void sendToTrackingPlayersFiltered(Packet<? super ClientGamePacketListener> packet, Predicate<ServerPlayer> filter) {
            sendToTrackingPlayers(packet);
        }
    }

    private static final class StationaryPlayer extends ServerPlayer {
        final PrintWriter trace;
        String name;
        int tick;
        Viewer viewer;

        StationaryPlayer(GameTestServer server, ServerLevel world, PrintWriter trace) {
            super(server, world, new GameProfile(new UUID(0, 1), "MovementProbe"), ClientInformation.createDefault());
            var socket = new net.minecraft.network.Connection(PacketFlow.SERVERBOUND);
            connection = new ServerGamePacketListenerImpl(server, socket, this,
                CommonListenerCookie.createInitial(getGameProfile(), false));
            this.trace = trace;
        }

        @Override
        public boolean hurtServer(ServerLevel world, DamageSource damage, float amount) {
            if (damage.getEntity() instanceof Mob source) {
                trace.printf(java.util.Locale.ROOT, "hit %s %d %.12f %.12f %.12f %.12f%n", name, tick,
                    source.getZ(), source.position().distanceTo(position()), boxGap(source, this),
                    source.position().distanceTo(viewer.position.getBase()));
            }
            return true;
        }
    }
}
