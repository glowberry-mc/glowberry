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
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("scoreboard");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            try (var out = new PrintWriter("vanilla.tsv")) {
                var probe = new ScoreboardProbe(out, server.overworld());
                probe.run(args.length > 0 && args[0].equals("execute"));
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

    private void execute(CommandSourceStack source, CommandDispatcher<CommandSourceStack> dispatcher,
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
                "scoreboard players get outer probe", "scoreboard players get inner probe")) {
            out.println("execute-command\t" + command);
            world.getServer().getCommands().performPrefixedCommand(source, command);
        }
        for (var entity : world.getAllEntities()) {
            if (!(entity instanceof ServerPlayer)) out.println("effect\t" + entity.getType() + "\t" + entity.position());
        }
        out.println("storage\t" + world.getServer().getCommandStorage().get(net.minecraft.resources.Identifier.parse("demo:values")));
        out.println("block\t" + world.getBlockState(new net.minecraft.core.BlockPos(1, 140, 3)));
    }

    private void run(boolean execution) throws Exception {
        if (execution) awaitChunk();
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
        if (execution) {
            execute(source.withPosition(alice.position()), dispatcher, inspector);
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
