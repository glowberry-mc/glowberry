import com.mojang.authlib.GameProfile;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.List;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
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
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("scoreboard");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            try (var out = new PrintWriter("vanilla.tsv")) {
                var probe = new ScoreboardProbe(out, server.overworld());
                probe.run();
            }
            server.close();
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    private final PrintWriter out;
    private final ServerLevel world;
    private final RegistryFriendlyByteBuf buffer;

    private ScoreboardProbe(PrintWriter out, ServerLevel world) {
        this.out = out;
        this.world = world;
        buffer = new RegistryFriendlyByteBuf(Unpooled.buffer(), world.registryAccess());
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
                buffer.clear();
                if (packet instanceof ClientboundSetObjectivePacket value) ClientboundSetObjectivePacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundSetDisplayObjectivePacket value) ClientboundSetDisplayObjectivePacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundSetScorePacket value) ClientboundSetScorePacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundResetScorePacket value) ClientboundResetScorePacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundSetPlayerTeamPacket value) ClientboundSetPlayerTeamPacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundTrackedWaypointPacket value) ClientboundTrackedWaypointPacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundBossEventPacket value) ClientboundBossEventPacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundSystemChatPacket value) ClientboundSystemChatPacket.STREAM_CODEC.encode(buffer, value);
                if (packet instanceof ClientboundDisguisedChatPacket value) ClientboundDisguisedChatPacket.STREAM_CODEC.encode(buffer, value);
                if (buffer.isReadable()) out.println(name + "\t" + packet.type() + "\t" + ByteBufUtil.hexDump(buffer));
            }
        };
        player.setPos(0.5, 140, 2.5);
        server.getPlayerList().placeNewPlayer(connection, player, CommonListenerCookie.createInitial(profile, false));
        player.setGameMode(GameType.SURVIVAL);
        player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        return player;
    }

    private void run() {
        var alice = reader("alice");
        var bob = reader("witness");
        var server = world.getServer();
        var sink = new net.minecraft.commands.CommandSource() {
            public void sendSystemMessage(net.minecraft.network.chat.Component component) {
                out.println("feedback\t" + component.getString() + "\t" + component);
            }
            public boolean acceptsSuccess() { return true; }
            public boolean acceptsFailure() { return true; }
            public boolean shouldInformAdmins() { return false; }
        };
        var source = server.createCommandSourceStack().withSource(sink).withEntity(alice);
        alice.setNoGravity(true);
        bob.setNoGravity(true);
        for (int distance : new int[]{1, 2, 5, 9, 10, 11, 15, 16, 20, 24, 31, 32, 40, 41, 42, 43, 44, 45, 46, 47, 48, 63, 64, 128, 200, 240, 255, 256, 257, 300, 319, 320, 321, 333, 336, 340, 350, 351, 352, 360, 380, 399, 400, 500, 1000, 1}) {
            out.println("distance\t" + distance);
            alice.setPos(distance + 0.5, 140, 2.5);
            alice.doTick();
            bob.doTick();
        }
        for (String command : List.of(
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
