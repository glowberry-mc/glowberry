import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.lang.reflect.Method;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.NbtOps;
import net.minecraft.network.Connection;
import net.minecraft.network.chat.Component;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.*;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.WorldLoader;
import net.minecraft.server.WorldStem;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.permissions.PermissionSet;
import net.minecraft.util.ProblemReporter;
import net.minecraft.util.Util;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.world.BossEvent;
import net.minecraft.world.Difficulty;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.boss.enderdragon.EndCrystal;
import net.minecraft.world.entity.boss.enderdragon.EnderDragon;
import net.minecraft.world.entity.boss.enderdragon.phases.EnderDragonPhase;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LevelSettings;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.dimension.end.EnderDragonFight;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.levelgen.LegacyRandomSource;
import net.minecraft.world.level.levelgen.WorldGenSettings;
import net.minecraft.world.level.levelgen.WorldOptions;
import net.minecraft.world.level.levelgen.presets.WorldPresets;
import net.minecraft.world.level.storage.LevelDataAndDimensions.WorldDataAndGenSettings;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.PlayerDataStorage;
import net.minecraft.world.level.storage.PrimaryLevelData;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.phys.Vec3;

/**
 * Runs the dragon fight on whole vanilla ticks in a real End and records what two
 * players see, the saved fight and the dragon's own state. No network listener.
 */
public final class DragonProbe {
    static PrintWriter out;
    static MinecraftServer server;
    static ServerLevel end, overworld;
    static LegacyRandomSource random;
    static final List<ServerPlayer> players = new ArrayList<>();
    static final List<Recorder> recorders = new ArrayList<>();
    /** Where players are put back before every tick, or null for one left to move. */
    static final Vec3[] spots = new Vec3[8];
    static final Map<Integer, String> kinds = new HashMap<>();
    static int beat;
    /** Players get their health back before every tick. */
    static boolean hardy = true;

    static final class Recorder extends Connection {
        final List<Packet<?>> packets = new ArrayList<>();
        Recorder() { super(PacketFlow.SERVERBOUND); }
        @Override public <T extends net.minecraft.network.PacketListener> void setupInboundProtocol(
            net.minecraft.network.ProtocolInfo<T> protocol, T listener) {}
        @Override public void send(Packet<?> packet, io.netty.channel.ChannelFutureListener listener, boolean flush) {
            if (packet instanceof ClientboundBundlePacket bundle) bundle.subPackets().forEach(this::send);
            else packets.add(packet);
        }
        @Override public boolean isConnected() { return true; }
        @Override public void flushChannel() {}
    }

    public static void main(String[] args) {
        try {
            var mode = args[0];
            out = new PrintWriter(new java.io.FileWriter(mode + ".txt"), true);
            Method scene = DragonProbe.class.getDeclaredMethod(mode.replace('-', '_'), String[].class);
            scene.invoke(null, (Object) java.util.Arrays.copyOfRange(args, 1, args.length));
            out.close();
        } catch (Throwable failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    // ---- the server ----

    static void boot(String name, long seed) throws Exception {
        if (server == null) {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
        }
        var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess(name);
        server = create(storage, seed);
        var initialise = MinecraftServer.class.getDeclaredMethod("createLevels");
        initialise.setAccessible(true);
        initialise.invoke(server);
        overworld = server.overworld();
        end = server.getLevel(Level.END);
        server.setDifficulty(Difficulty.NORMAL, true);
        var rules = overworld.getGameRules();
        rules.set(GameRules.RANDOM_TICK_SPEED, 0, server);
        rules.set(GameRules.ADVANCE_WEATHER, false, server);
        rules.set(GameRules.ADVANCE_TIME, false, server);
        rules.set(GameRules.SPAWN_MOBS, false, server);
        server.getPlayerList().setViewDistance(10);
        server.getPlayerList().setSimulationDistance(10);
        var field = Level.class.getDeclaredField("random");
        field.setAccessible(true);
        random = new LegacyRandomSource(seed);
        field.set(end, random);
    }

    /** A flat overworld beside vanilla's usual End. */
    static MinecraftServer create(LevelStorageSource.LevelStorageAccess storage, long seed) throws Exception {
        var packs = ServerPacksSource.createPackRepository(storage);
        var packConfig = new WorldLoader.PackConfig(packs, WorldDataConfiguration.DEFAULT, false, true);
        var config = new WorldLoader.InitConfig(packConfig, Commands.CommandSelection.DEDICATED, PermissionSet.ALL_PERMISSIONS);
        var stem = Util.blockUntilDone(executor -> WorldLoader.load(config, context -> {
            var dimensions = context.datapackWorldRegistries().lookupOrThrow(Registries.WORLD_PRESET)
                .getOrThrow(WorldPresets.FLAT).value().createWorldDimensions();
            var baked = dimensions.bake(context.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM));
            var settings = new LevelSettings("Dragon Probe", GameType.SURVIVAL,
                new LevelSettings.DifficultySettings(Difficulty.NORMAL, false, false), true, context.dataConfiguration());
            var data = new PrimaryLevelData(settings, baked.specialWorldProperty(), com.mojang.serialization.Lifecycle.stable());
            data.setInitialized(true);
            var generation = new WorldGenSettings(new WorldOptions(seed, false, false), dimensions);
            return new WorldLoader.DataLoadOutput<>(new WorldDataAndGenSettings(data, generation),
                baked.dimensionsRegistryAccess());
        }, WorldStem::new, Util.backgroundExecutor(), executor)).get();
        var constructor = GameTestServer.class.getDeclaredConstructor(Thread.class, LevelStorageSource.LevelStorageAccess.class,
            net.minecraft.server.packs.repository.PackRepository.class, WorldStem.class, Optional.class, boolean.class, int.class);
        constructor.setAccessible(true);
        var made = constructor.newInstance(Thread.currentThread(), storage, packs, stem, Optional.empty(), false, 1);
        made.setPlayerList(new net.minecraft.server.players.PlayerList(made, made.registries(),
            new PlayerDataStorage(storage, DataFixers.getDataFixer()), made.notificationManager()) {});
        return made;
    }

    static void command(String text) {
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(), text);
    }

    static void inEnd(String text) { command("execute in minecraft:the_end run " + text); }

    /** Joins the server and goes to the End, in the given game mode. */
    static ServerPlayer join(int index, GameType mode, Vec3 spot) {
        var profile = new GameProfile(new UUID(0, index + 1), "P" + index);
        var recorder = new Recorder();
        var player = new ServerPlayer(server, end, profile, ClientInformation.createDefault());
        player.setPos(spot);
        player.snapTo(spot.x, spot.y, spot.z, 0, 0);
        server.getPlayerList().placeNewPlayer(recorder, player, CommonListenerCookie.createInitial(profile, false));
        player.setGameMode(mode);
        player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        while (players.size() <= index) { players.add(null); recorders.add(null); }
        players.set(index, player);
        recorders.set(index, recorder);
        spots[index] = spot;
        return player;
    }

    static void pump() throws Exception {
        var clock = MinecraftServer.class.getDeclaredField("tickCount");
        clock.setAccessible(true);
        clock.setInt(server, clock.getInt(server) + 1);
        var poll = MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        for (int i = 0; i < 256 && (boolean) poll.invoke(server); i++) {}
        for (int i = 0; i < 256 && end.getChunkSource().pollTask(); i++) {}
    }

    static void step() throws Exception {
        pump();
        for (int i = 0; i < players.size(); i++) {
            var player = players.get(i);
            if (player == null || spots[i] == null || player.isPassenger()) continue;
            player.setPos(spots[i]);
            player.setDeltaMovement(Vec3.ZERO);
            player.resetFallDistance();
            end.getChunkSource().move(player);
            if (hardy && !player.isDeadOrDying()) player.setHealth(20);
        }
        overworld.tick(() -> true);
        end.tick(() -> true);
        for (var player : players) {
            if (player == null) continue;
            player.connection.chunkSender.sendNextChunks(player);
            player.connection.chunkSender.onChunkBatchReceivedByClient(64);
            player.doTick();
        }
        beat++;
    }

    static void forget() { for (var recorder : recorders) if (recorder != null) recorder.packets.clear(); }

    // ---- what there is to see ----

    static List<Entity> entities() {
        var found = new ArrayList<Entity>();
        for (var entity : end.getAllEntities()) if (!(entity instanceof Player)) found.add(entity);
        found.sort(Comparator.comparingInt(Entity::getId));
        return found;
    }

    static EnderDragon dragon() {
        for (var entity : end.getAllEntities()) if (entity instanceof EnderDragon dragon) return dragon;
        return null;
    }

    static CompoundTag save(Entity entity) {
        var saved = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, entity.level().registryAccess());
        entity.saveWithoutId(saved);
        return saved.buildResult();
    }

    static String fight() {
        var fight = end.getDragonFight();
        if (fight == null) return "none";
        return EnderDragonFight.CODEC.encodeStart(end.registryAccess().createSerializationContext(NbtOps.INSTANCE), fight)
            .getOrThrow().toString().replace(" ", "");
    }

    static String at(Vec3 v) { return v == null ? "-" : v.x + " " + v.y + " " + v.z; }
    static String at(BlockPos p) { return p == null ? "-" : p.getX() + " " + p.getY() + " " + p.getZ(); }

    static int phase(EnderDragon dragon) { return dragon.getPhaseManager().getCurrentPhase().getPhase().getId(); }

    static String who(int id) {
        for (int i = 0; i < players.size(); i++) if (players.get(i) != null && players.get(i).getId() == id) return "P" + i;
        return kinds.getOrDefault(id, "#" + id);
    }

    static String describe(Packet<?> packet) {
        if (packet instanceof ClientboundBossEventPacket p) {
            var text = new String[1];
            p.dispatch(new ClientboundBossEventPacket.Handler() {
                @Override public void add(UUID id, Component name, float progress, BossEvent.BossBarColor colour,
                        BossEvent.BossBarOverlay overlay, boolean dark, boolean music, boolean fog) {
                    text[0] = "bar add " + name.getContents() + " " + progress + " " + colour + " " + overlay + " " + dark + " " + music + " " + fog;
                }
                @Override public void remove(UUID id) { text[0] = "bar remove"; }
                @Override public void updateProgress(UUID id, float progress) { text[0] = "bar progress " + progress; }
                @Override public void updateName(UUID id, Component name) { text[0] = "bar name " + name; }
                @Override public void updateStyle(UUID id, BossEvent.BossBarColor colour, BossEvent.BossBarOverlay overlay) { text[0] = "bar style " + colour + " " + overlay; }
                @Override public void updateProperties(UUID id, boolean dark, boolean music, boolean fog) { text[0] = "bar flags " + dark + " " + music + " " + fog; }
            });
            return text[0];
        }
        if (packet instanceof ClientboundLevelEventPacket p)
            return "event " + p.getType() + " " + at(p.getPos()) + " " + p.getData() + " " + p.isGlobalEvent();
        if (packet instanceof ClientboundSoundPacket p)
            return "sound " + p.getSound().getRegisteredName() + " " + p.getSource().getName() + " " + p.getX() + " " + p.getY() + " " + p.getZ()
                + " " + p.getVolume() + " " + p.getPitch();
        if (packet instanceof ClientboundSoundEntityPacket p)
            return "voice " + p.getSound().getRegisteredName() + " " + p.getSource().getName() + " " + who(p.getId()) + " " + p.getVolume() + " " + p.getPitch();
        if (packet instanceof ClientboundBlockEventPacket p) return "action " + at(p.getPos()) + " " + p.getB0() + " " + p.getB1();
        if (packet instanceof ClientboundBlockUpdatePacket p) return "block " + at(p.getPos()) + " " + Block.getId(p.getBlockState());
        if (packet instanceof ClientboundSectionBlocksUpdatePacket p) {
            var text = new StringBuilder("blocks");
            p.runUpdates((pos, state) -> text.append(" ").append(at(pos).replace(' ', ',')).append("=").append(Block.getId(state)));
            return text.toString();
        }
        if (packet instanceof ClientboundBlockEntityDataPacket p) return "data " + at(p.getPos()) + " " + p.getTag().toString().replace(" ", "");
        if (packet instanceof ClientboundExplodePacket p)
            return "blast " + at(p.center()) + " " + p.radius() + " " + p.blockCount();
        if (packet instanceof ClientboundLevelParticlesPacket p)
            return "particles " + BuiltInRegistries.PARTICLE_TYPE.getKey(p.particle().getType()) + " " + at(new Vec3(p.x(), p.y(), p.z()))
                + " " + p.count() + " " + p.xDist() + " " + p.yDist() + " " + p.zDist() + " " + p.xMaxSpeed();
        if (packet instanceof ClientboundAddEntityPacket p) {
            kinds.put(p.getId(), EntityType.getKey(p.getType()).getPath() + "#" + p.getId());
            return "add " + who(p.getId()) + " " + at(new Vec3(p.getX(), p.getY(), p.getZ())) + " " + p.getYRot() + " " + p.getXRot() + " " + who(p.getData());
        }
        if (packet instanceof ClientboundSetEntityDataPacket p) {
            var text = new StringBuilder("metadata " + who(p.id()));
            for (var value : p.packedItems()) text.append(" ").append(value.id()).append("=").append(value.value().toString().replace(" ", ""));
            return text.toString();
        }
        if (packet instanceof ClientboundRemoveEntitiesPacket p) {
            var text = new StringBuilder("remove");
            p.entityIds().forEach(id -> text.append(" ").append(who(id)));
            return text.toString();
        }
        if (packet instanceof ClientboundDamageEventPacket p)
            return "hurt " + who(p.entityId()) + " " + p.sourceType().getRegisteredName() + " " + who(p.sourceCauseId() ) + " " + who(p.sourceDirectId());
        if (packet instanceof ClientboundAddEntityMotionPacket p) return "push " + who(p.id()) + " " + at(p.impulse());
        if (packet instanceof ClientboundSetEntityMotionPacket p && who(p.id()).startsWith("P")) return "motion " + who(p.id()) + " " + at(p.movement());
        if (packet instanceof ClientboundGameEventPacket p) return "game " + (p.getEvent() == ClientboundGameEventPacket.WIN_GAME ? "win" : "other") + " " + p.getParam();
        if (packet instanceof ClientboundPlayerPositionPacket p) return "moved " + at(p.change().position()) + " " + at(p.change().deltaMovement()) + " " + p.change().yRot() + " " + p.change().xRot() + " " + p.relatives();
        if (packet instanceof ClientboundEntityEventPacket p) return "status " + p.getEventId() + " " + (p.getEntity(end) == null ? "-" : who(p.getEntity(end).getId()));
        if (packet instanceof ClientboundRespawnPacket) return "respawn";
        if (packet instanceof ClientboundSystemChatPacket p) return "chat " + p.content().getString().replace(' ', '_');
        if (packet instanceof ClientboundUpdateAdvancementsPacket p) {
            var text = new StringBuilder();
            p.progress().forEach((id, progress) -> { if (progress.isDone() && !id.getPath().startsWith("recipes/")) text.append(" ").append(id.getPath()); });
            return text.isEmpty() ? null : "earned" + text;
        }
        return null;
    }

    static List<String> seen(int index) {
        var lines = new ArrayList<String>();
        for (var packet : recorders.get(index).packets) {
            var text = describe(packet);
            if (text != null) lines.add(text);
        }
        recorders.get(index).packets.clear();
        return lines;
    }

    static void say(String line) { out.println(line); }

    static void report(int tick, String... skip) {
        for (int i = 0; i < players.size(); i++) {
            if (players.get(i) == null) continue;
            for (var line : seen(i)) {
                boolean kept = true;
                for (var word : skip) if (line.startsWith(word)) kept = false;
                if (kept) say(tick + " see " + i + " " + line);
            }
        }
    }

    // ---- scenes ----

    /** From an empty End to the first dragon, for a player who walks in at the platform. */
    static void visit(String[] args) throws Exception {
        boot("visit", 42);
        say("saved " + fight());
        join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        String last = "";
        var known = new java.util.HashSet<Integer>();
        for (int tick = 0; tick < Integer.parseInt(args.length > 0 ? args[0] : "400"); tick++) {
            step();
            var now = fight();
            if (!now.equals(last)) say(tick + " fight " + now);
            last = now;
            for (var entity : entities()) if (known.add(entity.getId())) {
                kinds.put(entity.getId(), EntityType.getKey(entity.getType()).getPath() + "#" + entity.getId());
                say(tick + " new " + who(entity.getId()) + " " + at(entity.position()) + " " + entity.getYRot() + " " + (entity instanceof EnderDragon ? save(entity).toString() : ""));
            }
            report(tick, "metadata P", "game", "moved");
        }
    }

    /** found <what>: where the fight puts its exit over an odd middle: "void", "tower", "bedrock", "water" or "inactive". */
    static void found(String[] args) throws Exception {
        boot("found", 42);
        var air = net.minecraft.world.level.block.Blocks.AIR.defaultBlockState();
        for (int x = -16; x < 16; x++) for (int z = -16; z < 16; z++) {
            var pos = new BlockPos(x, 0, z);
            if (args[0].equals("void")) for (int y = 0; y < 128; y++) end.setBlock(pos.atY(y), air, 18);
        }
        var above = switch (args[0]) {
            case "tower" -> net.minecraft.world.level.block.Blocks.STONE;
            case "bedrock" -> net.minecraft.world.level.block.Blocks.BEDROCK;
            case "water" -> net.minecraft.world.level.block.Blocks.WATER;
            case "leaves" -> net.minecraft.world.level.block.Blocks.OAK_LEAVES;
            default -> null;
        };
        end.getChunk(0, 0);
        int top = end.getHeight(net.minecraft.world.level.levelgen.Heightmap.Types.MOTION_BLOCKING, 0, 0);
        say("top " + top);
        if (above != null) for (int y = top; y < top + 9; y++) end.setBlock(new BlockPos(0, y, 0), above.defaultBlockState(), 18);
        join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        arrive();
        say("fight " + fight().replaceAll("gateways:\\[[^\\]]*\\],", ""));
        for (int y = 0; y < 128; y++) {
            var row = new StringBuilder();
            for (int x = -4; x <= 4; x++) row.append(" ").append(net.minecraft.core.registries.BuiltInRegistries.BLOCK.getKey(end.getBlockState(new BlockPos(x, y, 0)).getBlock()).getPath());
            if (row.toString().contains("bedrock") || row.toString().contains("torch")) say(y + row.toString());
        }
    }

    /** Whom a dragon goes for on Peaceful. */
    static void peace(String[] args) throws Exception {
        boot("peace", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(10.5, 66, 0.5));
        var dragon = arrive();
        server.setDifficulty(Difficulty.PEACEFUL, true);
        hold(dragon, new Vec3(0.5, 65, 0.5), 6);
        for (int tick = 0; tick < 160; tick++) {
            say(tick + " " + state(dragon));
            step();
        }
        var crystal = new EndCrystal(end, 20.5, 150, 0.5);
        end.addFreshEntity(crystal);
        hold(dragon, new Vec3(0.5, 150, 0.5), 0);
        crystal.hurtServer(end, source("player", player), 1);
        for (int tick = 0; tick < 3; tick++) {
            say("lost " + state(dragon));
            step();
        }
        for (int i = 0; i < 40; i++) {
            hold(dragon, player.position().add(6.5, 0, 0), 10);
            step();
        }
        say("health " + player.getHealth());
    }

    /** Ticks until the first dragon is about and its island is loaded. */
    static EnderDragon arrive() throws Exception {
        for (int i = 0; i < 2000; i++) {
            if (dragon() != null) return dragon();
            step();
        }
        throw new IllegalStateException("No dragon came");
    }

    static String state(EnderDragon dragon) {
        var phase = dragon.getPhaseManager().getCurrentPhase();
        return phase.getPhase().getId() + " " + at(dragon.position()) + " " + at(dragon.getDeltaMovement()) + " " + dragon.getYRot() + " " + dragon.getXRot()
            + " " + dragon.yRotA + " " + dragon.inWall + " " + dragon.getHealth() + " " + at(phase.getFlyTargetLocation());
    }

    static void reseed(EnderDragon dragon, long seed) throws Exception {
        dragon.getRandom().setSeed(seed);
        random.setSeed(seed ^ 0x5bd1e995);
    }

    // A dragon already at the last waypoint can go from circling through
    // approach to landing in one tick. Landing has no target of its own yet.
    static String flightState(EnderDragon dragon) {
        var text = state(dragon);
        if (phase(dragon) == 3 && text.endsWith(" -"))
            return text + " " + at(dragon.getPhaseManager().getPhase(EnderDragonPhase.getById(2)).getFlyTargetLocation());
        return text;
    }

    /** flight <ticks> <seed>: the dragon on its own, with a spectator far below to keep the island loaded. */
    static void flight(String[] args) throws Exception {
        boot("flight", 42);
        join(0, GameType.SPECTATOR, new Vec3(100.5, 49, 0.5));
        var dragon = arrive();
        reseed(dragon, Long.parseLong(args[1]));
        for (int tick = 0; tick < Integer.parseInt(args[0]); tick++) {
            say(tick + " " + flightState(dragon));
            step();
        }
    }

    static String route(EnderDragon dragon, int from, int to, net.minecraft.world.level.pathfinder.Node last) {
        var path = dragon.findPath(from, to, last);
        if (path == null) return "none";
        var text = new StringBuilder();
        for (int i = 0; i < path.getNodeCount(); i++) {
            var node = path.getNode(i);
            text.append(text.isEmpty() ? "" : " ").append(node.x).append(",").append(node.y).append(",").append(node.z);
        }
        return text.toString();
    }

    /** Every waypoint, the way between each two of them and which one is closest to a spread of places. */
    static void routes(String[] args) throws Exception {
        boot("routes", 42);
        join(0, GameType.SPECTATOR, new Vec3(100.5, 49, 0.5));
        var dragon = arrive();
        for (int i = 0; i < 300; i++) step();
        ground();
        for (int round = 0; round < 2; round++) {
            var crystals = round == 0 ? "crystals" : "bare";
            if (round == 1) {
                inEnd("kill @e[type=end_crystal]");
                for (int i = 0; i < 200; i++) step();
            }
            say(crystals + " " + end.getDragonFight().aliveCrystals());
            for (int from = 0; from < 24; from++) for (int to = 0; to < 24; to++)
                say("route " + from + " " + to + " " + route(dragon, from, to, null));
            var guide = new net.minecraft.world.level.pathfinder.Node(3, 70, 4);
            say("onward " + route(dragon, 0, 6, guide));
            say("onward " + route(dragon, 5, 5, guide));
            var places = new LegacyRandomSource(7);
            for (int i = 0; i < 400; i++) {
                double x = places.nextInt(1800) / 10.0 - 90, y = places.nextInt(1200) / 10.0 + 30, z = places.nextInt(1800) / 10.0 - 90;
                say("closest " + x + " " + y + " " + z + " " + dragon.findClosestNode(x, y, z));
            }
        }
        // A dragon without a fight, over ground that was raised first.
        for (int x = -60; x <= 60; x += 20) inEnd("fill " + (x - 1) + " 90 -1 " + (x + 1) + " 90 1 " + (x == 20 ? "glass" : x == -20 ? "oak_leaves" : "stone"));
        var loose = net.minecraft.world.entity.EntityTypes.ENDER_DRAGON.create(end, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
        loose.setPos(0, 100, 0);
        loose.findClosestNode();
        say("loose");
        ground();
        for (int to = 0; to < 24; to++) say("route " + to + " " + to + " " + route(loose, to, to, null));
    }

    /** How high the ground stands under each waypoint, by each of vanilla's height maps. */
    static void ground() {
        var spots = "60,0 51,29 29,51 0,60 -30,51 -52,29 -60,0 -52,-30 -30,-52 0,-60 29,-52 51,-30 40,0 28,28 0,40 -29,28 -40,0 -29,-29 0,-40 28,-29 20,0 0,20 -20,0 0,-20".split(" ");
        for (int i = 0; i < 24; i++) {
            int x = Integer.parseInt(spots[i].split(",")[0]), z = Integer.parseInt(spots[i].split(",")[1]);
            say("ground " + i + " " + end.getHeight(net.minecraft.world.level.levelgen.Heightmap.Types.MOTION_BLOCKING_NO_LEAVES, x, z) + " " + end.getHeight(net.minecraft.world.level.levelgen.Heightmap.Types.MOTION_BLOCKING, x, z) + " " + end.getHeight(net.minecraft.world.level.levelgen.Heightmap.Types.WORLD_SURFACE, x, z));
        }
    }

    static final java.util.Set<Integer> known = new java.util.HashSet<>();

    /** One tick, with the dragon's state before it, what appeared during it and what player 0 saw. */
    static void watch(int tick, String... skip) throws Exception {
        var dragon = dragon();
        say(tick + " dragon " + (dragon == null ? "none" : state(dragon)));
        step();
        for (var entity : entities()) if (known.add(entity.getId())) {
            kinds.put(entity.getId(), EntityType.getKey(entity.getType()).getPath() + "#" + entity.getId());
            var saved = save(entity);
            for (var key : List.of("UUID", "Brain", "attributes")) saved.remove(key);
            say(tick + " new " + who(entity.getId()) + " " + saved.toString().replace(" ", ""));
        }
        report(tick, skip);
    }

    /** meet <seed> <ticks> <mode> <x> <y> <z>: a player who stands in one place. */
    static void meet(String[] args) throws Exception {
        boot("meet", 42);
        var player = join(0, GameType.SPECTATOR, new Vec3(100.5, 49, 0.5));
        var dragon = arrive();
        for (int i = 0; i < 200; i++) step();
        player.setGameMode(GameType.byName(args[2]));
        spots[0] = new Vec3(Double.parseDouble(args[3]), Double.parseDouble(args[4]), Double.parseDouble(args[5]));
        reseed(dragon, Long.parseLong(args[0]));
        for (var entity : entities()) known.add(entity.getId());
        forget();
        for (int tick = 0; tick < Integer.parseInt(args[1]); tick++) watch(tick, "metadata P", "game", "moved", "block", "motion P", "remove");
    }

    static net.minecraft.world.entity.boss.enderdragon.EnderDragonPart[] parts(EnderDragon dragon) { return dragon.getSubEntities(); }

    static void enter(EnderDragon dragon, int phase) { dragon.getPhaseManager().setPhase(EnderDragonPhase.getById(phase)); }

    static String boxes(EnderDragon dragon) {
        var text = new StringBuilder();
        for (var part : parts(dragon)) {
            var box = part.getBoundingBox();
            text.append(text.isEmpty() ? "" : " ").append(at(new Vec3(box.minX, box.minY, box.minZ))).append(" ").append(at(new Vec3(box.maxX, box.maxY, box.maxZ)));
        }
        return text.toString();
    }

    /** parts <seed> <ticks>: where each part is while it flies and while it sits. */
    static void parts(String[] args) throws Exception {
        boot("parts", 42);
        join(0, GameType.SPECTATOR, new Vec3(100.5, 49, 0.5));
        var dragon = arrive();
        var names = new StringBuilder("names");
        for (var part : parts(dragon)) names.append(" ").append(part.name).append(":").append(part.getId() - dragon.getId());
        say(names.toString());
        say("body " + dragon.getBbWidth() + " " + dragon.getBbHeight() + " " + dragon.getEyeHeight() + " pickable " + dragon.isPickable());
        reseed(dragon, Long.parseLong(args[0]));
        for (int tick = 0; tick < Integer.parseInt(args[1]); tick++) {
            say(tick + " dragon " + flightState(dragon));
            say(tick + " parts " + boxes(dragon));
            step();
        }
    }

    static net.minecraft.world.damagesource.DamageSource source(String kind, ServerPlayer player) {
        var all = end.damageSources();
        var arrow = net.minecraft.world.entity.EntityTypes.ARROW.create(end, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
        arrow.setPos(0, 200, 0);
        var pig = net.minecraft.world.entity.EntityTypes.PIG.create(end, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
        return switch (kind) {
            case "player" -> all.playerAttack(player);
            case "arrow" -> all.arrow(arrow, player);
            case "stray-arrow" -> all.arrow(arrow, null);
            case "mob-arrow" -> all.arrow(arrow, pig);
            case "trident" -> all.trident(arrow, player);
            case "thrown" -> all.thrown(arrow, player);
            case "mob" -> all.mobAttack(pig);
            case "blast" -> all.explosion(null, null);
            case "player-blast" -> all.explosion(arrow, player);
            case "magic" -> all.magic();
            case "indirect-magic" -> all.indirectMagic(arrow, player);
            case "generic" -> all.generic();
            case "kill" -> all.genericKill();
            case "void" -> all.fellOutOfWorld();
            case "fall" -> all.fall();
            case "bed" -> all.badRespawnPointExplosion(new Vec3(0, 60, 0));
            case "thorns" -> all.thorns(player);
            default -> throw new IllegalArgumentException(kind);
        };
    }

    /** A dragon that no fight knows of. */
    static EnderDragon loose(Vec3 where) {
        var dragon = net.minecraft.world.entity.EntityTypes.ENDER_DRAGON.create(end, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
        dragon.setPos(where);
        end.addFreshEntity(dragon);
        return dragon;
    }

    static void pair(Entity entity) {
        end.getChunkSource().move(players.get(0));
        kinds.put(entity.getId(), EntityType.getKey(entity.getType()).getPath());
    }

    /** What each kind of damage does to each part in each phase. */
    static void damage(String[] args) throws Exception {
        boot("damage", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        arrive();
        for (int i = 0; i < 20; i++) step();
        dragon().discard();
        spots[0] = new Vec3(20.5, 100, 0.5);
        for (int i = 0; i < 5; i++) step();
        var kinds = "player arrow stray-arrow mob-arrow trident thrown mob blast player-blast magic indirect-magic generic kill void fall bed thorns".split(" ");
        for (int phase = 0; phase <= 10; phase++) for (var kind : kinds) for (var where : new String[] {"head", "body", "wing", "whole"})
            for (float amount : new float[] {0.005f, 0.5f, 7, 60, 190, 700}) {
                if (amount != 7 && !where.equals("head") && !where.equals("whole") || amount != 7 && !kind.equals("player") && !kind.equals("blast") && !kind.equals("arrow")) continue;
                // Each hit gets a dragon of its own, for the hurt cooldown would hide the next.
                var dragon = loose(new Vec3(0.5, 100, 0.5));
                pair(dragon);
                if (phase == 8) dragon.getPhaseManager().getPhase(EnderDragonPhase.CHARGING_PLAYER).setTarget(player.position());
                enter(dragon, phase);
                forget();
                var from = source(kind, player);
                boolean hurt = false;
                if (where.equals("whole")) hurt = dragon.hurtServer(end, from, amount);
                else for (var part : parts(dragon)) if (part.name.equals(where)) { hurt = part.hurtServer(end, from, amount); break; }
                var line = "hit " + phase + " " + kind + " " + where + " " + amount + " " + hurt + " " + dragon.getHealth() + " " + phase(dragon) + " " + dragon.isRemoved()
                    + " burning " + (from.getDirectEntity() != null && from.getDirectEntity().isOnFire());
                say(line);
                for (var text : seen(0)) if (!text.contains("metadata")) say("  " + text);
                dragon.discard();
            }
    }

    /** Puts a dragon back where it was, still and straight, in a phase it stays in. */
    static void hold(EnderDragon dragon, Vec3 where, int phase) {
        dragon.setPos(where);
        dragon.setDeltaMovement(Vec3.ZERO);
        dragon.setYRot(0);
        dragon.yRotA = 0;
        if (phase(dragon) != phase) enter(dragon, phase);
    }

    static String around(Entity entity) {
        return at(entity.position()) + " " + at(entity.getDeltaMovement()) + " " + (entity instanceof LivingEntity living ? living.getHealth() : 0) + " " + entity.isRemoved();
    }

    /** What the wings, the body and the head do to whatever is near them. */
    static void shove(String[] args) throws Exception {
        boot("shove", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        var gone = arrive();
        for (int i = 0; i < 20; i++) step();
        gone.discard();
        inEnd("kill @e[type=end_crystal]");
        for (int i = 0; i < 5; i++) step();
        var middle = new Vec3(0.5, 150, 0.5);
        for (int phase : new int[] {0, 8, 6}) {
            for (var kind : new String[] {"pig", "armor_stand", "item", "boat", "end_crystal", "enderman", "arrow", "player", "creative"}) {
                double reach = kind.equals("pig") ? 1 : 3;
                for (double y = -4; y <= 6; y += reach * 2) for (double x = -12; x <= 12; x += reach) for (double z = -10; z <= 10; z += reach) {
                    if (kind.equals("pig") && y != -2 && y != 0 && y != 2 && y != 4) continue;
                    var dragon = loose(middle);
                    hold(dragon, middle, phase);
                    var spot = middle.add(x, y, z);
                    Entity victim;
                    if (kind.equals("player") || kind.equals("creative")) {
                        victim = player;
                        player.setGameMode(kind.equals("player") ? GameType.SURVIVAL : GameType.CREATIVE);
                        player.setPos(spot);
                        player.setHealth(20);
                        player.setDeltaMovement(Vec3.ZERO);
                    } else {
                        victim = BuiltInRegistries.ENTITY_TYPE.getValue(net.minecraft.resources.Identifier.parse(kind.equals("boat") ? "oak_boat" : kind)).create(end, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
                        if (victim instanceof net.minecraft.world.entity.item.ItemEntity item) item.setItem(new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.STONE));
                        victim.setPos(spot);
                        end.addFreshEntity(victim);
                    }
                    victim.setDeltaMovement(Vec3.ZERO);
                    var before = around(victim);
                    forget();
                    end.tickNonPassenger(dragon);
                    if (!around(victim).equals(before)) {
                        var text = new StringBuilder();
                        for (var line : seen(0)) if (line.startsWith("push") || line.startsWith("hurt") || line.startsWith("motion")) text.append(" ; ").append(line);
                        say("shoved " + phase + " " + kind + " " + x + " " + y + " " + z + " " + at(victim.getDeltaMovement()) + " " + (victim instanceof LivingEntity living ? living.getHealth() : 0) + " " + victim.isRemoved() + text);
                    }
                    if (victim != player) victim.discard();
                    dragon.discard();
                }
            }
        }
    }

    /** Which blocks go when the dragon flies through them. */
    static void walls(String[] args) throws Exception {
        boot("walls", 42);
        join(0, GameType.SPECTATOR, new Vec3(100.5, 49, 0.5));
        var gone = arrive();
        for (int i = 0; i < 20; i++) step();
        gone.discard();
        inEnd("kill @e[type=end_crystal]");
        spots[0] = new Vec3(0.5, 180, 0.5);
        var middle = new Vec3(0.5, 150, 0.5);
        for (var rule : new String[] {"true", "false"}) for (var kind : "stone obsidian end_stone glass fire light water oak_leaves torch chest bedrock iron_bars end_portal snow{layers:1} short_grass".split(" "))
            for (int phase : new int[] {0, 6}) {
                command("gamerule minecraft:mob_griefing " + rule);
                inEnd("fill -10 146 -10 10 156 10 air strict");
                kind = kind.replace("{", "[").replace("}", "]").replace(":", "=");
                inEnd("fill -10 146 -10 10 156 10 " + kind + " strict");
                for (int i = 0; i < 3; i++) step();
                var dragon = loose(middle);
                hold(dragon, middle, phase);
                forget();
                end.tickNonPassenger(dragon);
                int cleared = 0, minX = 99, minY = 999, minZ = 99, maxX = -99, maxY = -99, maxZ = -99;
                var state = end.getBlockState(new BlockPos(-10, 146, -10));
                for (var pos : BlockPos.betweenClosed(-10, 146, -10, 10, 156, 10)) if (!end.getBlockState(pos).equals(state)) {
                    cleared++;
                    minX = Math.min(minX, pos.getX()); minY = Math.min(minY, pos.getY()); minZ = Math.min(minZ, pos.getZ());
                    maxX = Math.max(maxX, pos.getX()); maxY = Math.max(maxY, pos.getY()); maxZ = Math.max(maxZ, pos.getZ());
                }
                say("wall " + rule + " " + kind + " " + phase + " wall " + dragon.inWall + " cleared " + cleared + " " + minX + " " + minY + " " + minZ + " " + maxX + " " + maxY + " " + maxZ + " at " + at(dragon.position()));
                say("  parts " + boxes(dragon));
                for (var line : seen(0)) if (line.startsWith("event") || line.startsWith("sound")) say("  " + line);
                int items = 0;
                for (var entity : entities()) if (entity instanceof net.minecraft.world.entity.item.ItemEntity) { items++; entity.discard(); }
                say("  items " + items);
                dragon.discard();
            }
    }

    /** How often the parts hurt whoever stays inside them. */
    static void bite(String[] args) throws Exception {
        boot("bite", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        var gone = arrive();
        for (int i = 0; i < 20; i++) step();
        gone.discard();
        inEnd("kill @e[type=end_crystal]");
        var middle = new Vec3(0.5, 150, 0.5);
        for (int phase : new int[] {0, 8, 6}) for (var kind : new String[] {"pig", "player", "creative", "armor_stand"})
            for (var where : new String[] {"head", "neck", "body", "tail", "wing"}) {
                var dragon = loose(middle);
                spots[0] = new Vec3(0.5, 190, 0.5);
                LivingEntity victim = player;
                if (!kind.equals("player") && !kind.equals("creative")) {
                    victim = (LivingEntity) BuiltInRegistries.ENTITY_TYPE.getValue(net.minecraft.resources.Identifier.parse(kind)).create(end, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
                    end.addFreshEntity(victim);
                    if (victim instanceof net.minecraft.world.entity.Mob mob) {
                        mob.getAttribute(net.minecraft.world.entity.ai.attributes.Attributes.MAX_HEALTH).setBaseValue(1000);
                        mob.setHealth(1000);
                    }
                }
                player.setGameMode(kind.equals("creative") ? GameType.CREATIVE : GameType.SURVIVAL);
                for (int tick = 0; tick < 45; tick++) {
                    if (dragon.isRemoved() || victim.isRemoved()) break;
                    hold(dragon, middle, phase);
                    var spot = where.equals("head") ? new Vec3(0.5, 149, -5.9) : where.equals("neck") ? new Vec3(0.5, 150.5, -2.6) : where.equals("body") ? new Vec3(0.5, 150, 0.3)
                        : where.equals("tail") ? new Vec3(0.5, 151, 8.2) : new Vec3(7.2, 151, 0.5);
                    if (victim == player) spots[0] = spot;
                    victim.setPos(spot);
                    victim.setDeltaMovement(Vec3.ZERO);
                    float before = victim == player ? 20 : victim.getHealth();
                    forget();
                    step();
                    var text = new StringBuilder();
                    for (var line : seen(0)) if (line.startsWith("hurt") || line.startsWith("push") || line.startsWith("motion")) text.append(" ; ").append(line);
                    say("bite " + phase + " " + kind + " " + where + " " + tick + " " + (before - victim.getHealth()) + " " + at(victim.getDeltaMovement()) + text);
                }
                if (victim != player) victim.discard();
                dragon.discard();
            }
    }

    /** Whether its parts bite and shove where they are or where they were a tick before. */
    static void stale(String[] args) throws Exception {
        boot("stale", 42);
        join(0, GameType.CREATIVE, new Vec3(100.5, 49, 0.5));
        arrive().discard();
        inEnd("kill @e[type=end_crystal]");
        for (int i = 0; i < 25; i++) step();
        var spots = new Vec3[] {new Vec3(0.5, 150, 0.5), new Vec3(60.5, 150, 0.5)};
        var wheres = new String[] {"head", "neck", "wing"};
        var dragon = loose(spots[0]);
        var pigs = new ArrayList<LivingEntity>();
        for (int i = 0; i < 6; i++) {
            var pig = (LivingEntity) net.minecraft.world.entity.EntityTypes.PIG.create(end, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
            pig.getAttribute(net.minecraft.world.entity.ai.attributes.Attributes.MAX_HEALTH).setBaseValue(1000);
            pig.setHealth(1000);
            end.addFreshEntity(pig);
            pigs.add(pig);
        }
        for (int tick = 0; tick < 48; tick++) {
            int side = tick / 12 % 2;
            hold(dragon, spots[side], 0);
            var text = new StringBuilder("stale " + tick + " " + side);
            for (int i = 0; i < 6; i++) {
                var off = i % 3 == 0 ? new Vec3(0, -1, -6.4) : i % 3 == 1 ? new Vec3(0, 0.5, -3.1) : new Vec3(6.7, 1, 0);
                pigs.get(i).setPos(spots[i / 3].add(off));
                pigs.get(i).setDeltaMovement(Vec3.ZERO);
                pigs.get(i).setHealth(1000);
            }
            step();
            for (int i = 0; i < 6; i++) {
                var pig = pigs.get(i);
                text.append(" ").append(i / 3).append(wheres[i % 3]).append(" ").append(1000 - pig.getHealth()).append(pig.getDeltaMovement().horizontalDistance() > 0.01 ? "*" : "");
            }
            say(text.toString());
        }
    }

    /** Healing: which crystal it takes to, how fast it heals and what losing one costs. */
    static void heal(String[] args) throws Exception {
        boot("heal", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        var dragon = arrive();
        for (int i = 0; i < 20; i++) step();
        dragon.discard();
        inEnd("kill @e[type=end_crystal]");
        spots[0] = new Vec3(0.5, 190, 0.5);
        var middle = new Vec3(0.5, 150, 0.5);
        // Too far, or near enough, along each axis.
        for (double far : new double[] {39, 40.9, 41.1, 45}) for (int axis = 0; axis < 3; axis++) for (int side : new int[] {-1, 1}) {
            double off = axis == 1 ? side > 0 ? far : far - 8 : far;
            var crystal = new EndCrystal(end, 0.5 + (axis == 0 ? side * off : 0), 150 + (axis == 1 ? side * off : 0), 0.5 + (axis == 2 ? side * off : 0));
            end.addFreshEntity(crystal);
            dragon = loose(middle);
            dragon.setHealth(100);
            int found = -1;
            for (int tick = 0; tick < 100 && found < 0; tick++) {
                hold(dragon, middle, 0);
                step();
                if (dragon.nearestCrystal != null) found = tick;
            }
            say("reach " + "xyz".charAt(axis) + " " + side * off + " " + (found >= 0));
            crystal.discard();
            dragon.discard();
        }
        // The rhythm, and a nearer one that comes later.
        for (int round = 0; round < 6; round++) {
            var first = new EndCrystal(end, 20.5, 150, 0.5);
            end.addFreshEntity(first);
            dragon = loose(middle);
            dragon.setHealth(100);
            reseed(dragon, round);
            EndCrystal second = null;
            for (int tick = 0; tick < 120; tick++) {
                if (tick == 60) { second = new EndCrystal(end, -10.5, 150, 0.5); end.addFreshEntity(second); }
                hold(dragon, middle, 0);
                step();
                say("heal " + round + " " + tick + " " + dragon.tickCount + " " + dragon.getHealth() + " " + (dragon.nearestCrystal == null ? "-" : dragon.nearestCrystal == first ? "first" : "second"));
            }
            first.discard(); second.discard(); dragon.discard();
        }
    }

    /** A blow on a crystal the fight is counting: whose fault, whether the dragon was healing from it, and in which phase. */
    static void crystals(String[] args) throws Exception {
        boot("crystals", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        var dragon = arrive();
        // When the fight counts its crystals, and how the count changes.
        String last = "";
        for (int i = 0; i < 700; i++) {
            if (i == 450) for (var entity : entities()) if (entity instanceof EndCrystal) { entity.discard(); break; }
            var now = "count " + end.getDragonFight().aliveCrystals();
            if (!now.equals(last)) say(i + " " + dragon.tickCount + " " + now);
            last = now;
            step();
        }
        var middle = new Vec3(0.5, 150, 0.5);
        for (int phase : new int[] {0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10}) for (var kind : new String[] {"player", "arrow", "mob", "blast", "kill", "discard"}) for (boolean healing : new boolean[] {true, false}) for (int near : new int[] {10, 63, 65, 200}) {
            var crystal = new EndCrystal(end, 20.5, 150, 0.5);
            end.addFreshEntity(crystal);
            dragon.setHealth(200);
            dragon.hurtTime = 0;
            hold(dragon, middle, 0);
            dragon.getPhaseManager().getPhase(EnderDragonPhase.CHARGING_PLAYER).setTarget(new Vec3(1, 2, 3));
            enter(dragon, phase);
            dragon.nearestCrystal = healing ? crystal : null;
            spots[0] = new Vec3(20.5 + near, 150, 0.5);
            player.setPos(spots[0]);
            forget();
            if (kind.equals("discard")) crystal.discard();
            else if (kind.equals("kill")) crystal.kill(end);
            else crystal.hurtServer(end, source(kind, player), 1);
            var target = dragon.getPhaseManager().getCurrentPhase().getFlyTargetLocation();
            say("lost " + phase + " " + kind + " " + healing + " " + near + " " + dragon.getHealth() + " " + phase(dragon) + " " + (dragon.nearestCrystal == null) + " " + crystal.isRemoved() + " " + at(target));
            for (var line : seen(0)) if (line.startsWith("hurt") || line.startsWith("blast") || line.startsWith("sound")) say("  " + line);
            crystal.discard();
            player.setHealth(20);
        }
    }

    /** Logs a run tick by tick: what the players see, the fight as it would be saved and where the dragon is. */
    static String lastFight = "", lastDragon = "";
    static void watchTick(int tick, boolean moves, String... skip) throws Exception {
        step();
        var now = fight();
        if (!now.equals(lastFight)) say(tick + " fight " + now);
        lastFight = now;
        var dragon = dragon();
        var text = dragon == null ? "none" : moves ? state(dragon) + " " + dragon.dragonDeathTime : phase(dragon) + " " + dragon.dragonDeathTime;
        if (!text.equals(lastDragon) && (moves || !(phase0(text) == 9))) say(tick + " dragon " + text);
        lastDragon = text;
        for (var entity : entities()) if (!kinds.containsKey(entity.getId())) {
            kinds.put(entity.getId(), EntityType.getKey(entity.getType()).getPath() + "#" + entity.getId());
            say(tick + " new " + who(entity.getId()) + " " + at(entity.position()) + " " + at(entity.getDeltaMovement()) + (entity instanceof net.minecraft.world.entity.ExperienceOrb orb ? " " + orb.getValue() : ""));
        }
        report(tick, skip);
    }
    static int phase0(String text) { return text.equals("none") ? -1 : Integer.parseInt(text.split(" ")[0]); }

    static void use(ServerPlayer player, net.minecraft.world.item.ItemStack stack, BlockPos pos, net.minecraft.core.Direction face) {
        player.setItemInHand(net.minecraft.world.InteractionHand.MAIN_HAND, stack);
        var hit = new net.minecraft.world.phys.BlockHitResult(Vec3.atCenterOf(pos), face, pos, false);
        var result = player.gameMode.useItemOn(player, end, stack, net.minecraft.world.InteractionHand.MAIN_HAND, hit);
        say("use " + BuiltInRegistries.ITEM.getKey(stack.getItem()).getPath() + " " + at(pos) + " " + face + " " + result.consumesAction() + " " + stack.getCount());
    }

    static final String[] QUIET = {"metadata", "game", "moved", "sound", "voice", "add", "remove", "push", "motion", "particles"};

    /** whole: a kill in flight, the respawn from four crystals and the second kill, a player looking on. */
    static void whole(String[] args) throws Exception {
        boot("whole", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        join(1, GameType.SURVIVAL, new Vec3(0.5, 68, 30.5));
        var dragon = arrive();
        for (int i = 0; i < 120; i++) step();
        spots[0] = new Vec3(0.5, 68, 20.5);
        for (int kill = 0; kill < 3; kill++) {
            for (int i = 0; i < 40; i++) { hold(dragon, new Vec3(0.5, 90, 0.5), 0); step(); }
            forget();
            dragon.hurt(end.damageSources().playerAttack(player), 10000);
            for (var part : dragon.getSubEntities()) { part.hurtServer(end, end.damageSources().playerAttack(player), 10000); break; }
            say("kill " + kill + " " + state(dragon));
            for (int tick = 0; tick < 320; tick++) watchTick(tick, true, "metadata P", "game", "moved", "voice", "motion");
            say("stats " + player.getStats().getValue(net.minecraft.stats.Stats.ENTITY_KILLED.get(net.minecraft.world.entity.EntityTypes.ENDER_DRAGON)));
            var y = exit();
            say("exit " + at(y));
            for (int i = 0; i < 20; i++) {
                int gx = net.minecraft.util.Mth.floor(96 * Math.cos(2 * (-Math.PI + Math.PI / 20 * i))), gz = net.minecraft.util.Mth.floor(96 * Math.sin(2 * (-Math.PI + Math.PI / 20 * i)));
                var middle = new BlockPos(gx, 75, gz);
                for (var pos : BlockPos.betweenClosed(middle.offset(-2, -3, -2), middle.offset(2, 3, 2))) if (!end.getBlockState(pos).isAir())
                    say("gateway " + i + " " + at(pos) + " " + Block.getId(end.getBlockState(pos)) + (end.getBlockEntity(pos) == null ? "" : " " + end.getBlockEntity(pos).saveWithFullMetadata(end.registryAccess())));
            }
            inEnd("kill @e[type=experience_orb]");
            int n = 0;
            for (var way : net.minecraft.core.Direction.Plane.HORIZONTAL) {
                use(player, new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.END_CRYSTAL, 2), y.relative(way, 3), net.minecraft.core.Direction.UP);
                for (int i = 0; i < 3; i++) watchTick(n++ - 12, false, "metadata P", "game", "moved", "voice", "motion");
            }
            for (int tick = 0; tick < 700; tick++) {
                watchTick(tick, false, "metadata P", "game", "moved", "voice", "motion");
                dragon = dragon();
                if (dragon != null && tick > 640) break;
                if (tick == 699) return;
            }
        }
    }

    /** Where the saved fight says the exit is: the middle of its bottom layer. */
    static BlockPos exit() {
        var saved = (CompoundTag) EnderDragonFight.CODEC.encodeStart(end.registryAccess().createSerializationContext(NbtOps.INSTANCE), end.getDragonFight()).getOrThrow();
        var pos = saved.getIntArray("exit_portal_location").orElseThrow();
        return new BlockPos(pos[0], pos[1], pos[2]);
    }

    /** habits <crystals> <distance, or - for nobody to hunt> <ticks> <seed>: every choice the dragon makes over a long flight. */
    static void habits(String[] args) throws Exception {
        boot("habits", 42);
        boolean alone = args[1].equals("-");
        join(0, alone ? GameType.SPECTATOR : GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        var dragon = arrive();
        for (int i = 0; i < 60; i++) step();
        spots[0] = new Vec3(alone ? 0.5 : 0.5 + Double.parseDouble(args[1]), 66, 0.5);
        int left = 10;
        for (var entity : entities()) if (entity instanceof EndCrystal && left > Integer.parseInt(args[0])) { entity.discard(); left--; }
        while (end.getDragonFight().aliveCrystals() != left) step();
        reseed(dragon, Long.parseLong(args[3]));
        dragon.findClosestNode();
        if (left == 0) for (int a = 12; a < 24; a++) for (int b = 12; b < 20; b++) say("route " + a + " " + b + " " + route(dragon, a, b, null));
        String last = "";
        for (int tick = 0; tick < Integer.parseInt(args[2]); tick++) {
            var phase = dragon.getPhaseManager().getCurrentPhase();
            var now = phase(dragon) + " " + (phase(dragon) == 8 ? "-" : at(phase.getFlyTargetLocation()));
            if (!now.equals(last)) say(tick + " " + now + " at " + at(dragon.position()));
            last = now;
            dragon.setHealth(200);
            for (var entity : entities()) if (!(entity instanceof EnderDragon) && !(entity instanceof EndCrystal)) {
                if (kinds.put(entity.getId(), "") == null) say(tick + " new " + EntityType.getKey(entity.getType()).getPath() + " " + at(entity.position()) + " " + at(entity.getDeltaMovement()));
                if (entity instanceof net.minecraft.world.entity.projectile.Projectile && at(entity.position()).isEmpty()) entity.discard();
            }
            step();
            recorders.get(0).packets.clear();
        }
    }

    /** choices <crystals> <tries> <legs> [distance]: the first targets of a fresh holding pattern from every waypoint, the dragon carried from one to the next. */
    static void choices(String[] args) throws Exception {
        boot("choices", 42);
        join(0, args.length > 3 ? GameType.SURVIVAL : GameType.SPECTATOR, new Vec3(100.5, 49, 0.5));
        var dragon = arrive();
        for (int i = 0; i < 60; i++) step();
        int left = 10;
        for (var entity : entities()) if (entity instanceof EndCrystal && left > Integer.parseInt(args[0])) { entity.discard(); left--; }
        while (end.getDragonFight().aliveCrystals() != left) step();
        spots[0] = new Vec3(args.length > 3 ? 0.5 + Double.parseDouble(args[3]) : 0.5, 66, 0.5);
        step();
        dragon.findClosestNode();
        int legs = Integer.parseInt(args[2]);
        for (int node = left == 0 ? 12 : 0; node < 24; node++) {
            var start = dragon.findPath(node, node, null).getNodePos(0);
            for (int i = 0; i < Integer.parseInt(args[1]); i++) {
                enter(dragon, 10);
                enter(dragon, 0);
                var text = new StringBuilder("choice " + node + " " + i);
                dragon.setPos(Vec3.atLowerCornerOf(start));
                dragon.setDeltaMovement(Vec3.ZERO);
                dragon.getRandom().setSeed(i * 7919L + node);
                for (int leg = 0; leg < legs; leg++) {
                    dragon.getPhaseManager().getCurrentPhase().doServerTick(end);
                    var target = dragon.getPhaseManager().getCurrentPhase().getFlyTargetLocation();
                    text.append(" ").append(phase(dragon)).append(":").append(target == null ? "-" : target.x + "," + target.y + "," + target.z);
                    if (phase(dragon) != 0 || target == null) break;
                    dragon.setPos(target);
                }
                say(text + " " + dragon.getRandom().nextLong());
            }
        }
    }

    /** turns <crystals> <x z ... of players>: the way round for a strafe, an approach and a take-off from every waypoint. */
    static void turns(String[] args) throws Exception {
        boot("turns", 42);
        join(0, GameType.SPECTATOR, new Vec3(100.5, 49, 0.5));
        var dragon = arrive();
        for (int i = 0; i < 60; i++) step();
        spots[0] = new Vec3(0.5, 66, 0.5);
        int left = 10;
        for (var entity : entities()) if (entity instanceof EndCrystal && left > Integer.parseInt(args[0])) { entity.discard(); left--; }
        while (end.getDragonFight().aliveCrystals() != left) step();
        for (int i = 1; i + 2 < args.length; i += 3) join(i / 3 + 1, GameType.SURVIVAL, new Vec3(Double.parseDouble(args[i]), Double.parseDouble(args[i + 1]), Double.parseDouble(args[i + 2])));
        step();
        dragon.findClosestNode();
        for (int phase : new int[] {1, 2, 4}) for (int node = left == 0 ? 12 : 0; node < 24; node++) for (int i = 0; i < 6; i++) {
            enter(dragon, 10);
            dragon.setPos(Vec3.atLowerCornerOf(dragon.findPath(node, node, null).getNodePos(0)));
            dragon.setDeltaMovement(Vec3.ZERO);
            dragon.setYRot(i * 60);
            enter(dragon, phase);
            if (phase == 1) dragon.getPhaseManager().getPhase(EnderDragonPhase.STRAFE_PLAYER).setTarget(players.get(1));
            var text = new StringBuilder("turn " + phase + " " + node + " " + i);
            dragon.getRandom().setSeed(i * 7919L + node);
            for (int leg = 0; leg < 8; leg++) {
                var steering = dragon.getPhaseManager().getCurrentPhase();
                steering.doServerTick(end);
                var target = phase == 2 ? steering.getFlyTargetLocation() : dragon.getPhaseManager().getCurrentPhase().getFlyTargetLocation();
                text.append(" ").append(phase(dragon)).append(":").append(target == null ? "-" : target.x + "," + target.y + "," + target.z);
                if (phase(dragon) != phase) break;
                if (target != null) dragon.setPos(target);
            }
            say(text.toString());
        }
    }

    /** leave: which way a dragon goes from its perch, for every way it can face. */
    static void leave(String[] args) throws Exception {
        boot("leave", 42);
        join(0, GameType.SPECTATOR, new Vec3(100.5, 49, 0.5));
        var dragon = arrive();
        for (int i = 0; i < 60; i++) step();
        say("born " + save(dragon).get("Rotation") + " " + dragon.getYHeadRot());
        spots[0] = new Vec3(0.5, 66, 0.5);
        for (var entity : entities()) if (entity instanceof EndCrystal && args[0].equals("0")) entity.discard();
        while (end.getDragonFight().aliveCrystals() != Integer.parseInt(args[0])) step();
        dragon.findClosestNode();
        for (var from : new Vec3[] {new Vec3(0.5, 65, 0.5), new Vec3(30, 80, 30), new Vec3(-30, 80, 5), new Vec3(10, 80, -40), new Vec3(60, 80, 0), new Vec3(-10, 80, -60), new Vec3(-10, 80, 60)}) for (int yaw = 0; yaw < 360; yaw += 7) {
            for (int i = 0; i < 12; i++) {
                hold(dragon, from, 6);
                dragon.setYRot(yaw);
                step();
            }
            hold(dragon, from, 6);
            dragon.setYRot(yaw);
            dragon.setYHeadRot(yaw);
            var look = dragon.getHeadLookVector(1);
            enter(dragon, 4);
            dragon.getPhaseManager().getCurrentPhase().doServerTick(end);
            var target = dragon.getPhaseManager().getCurrentPhase().getFlyTargetLocation();
            int first = phase(dragon);
            dragon.getPhaseManager().getCurrentPhase().doServerTick(end);
            say("leave " + at(from) + " " + yaw + " " + at(look) + " " + first + " " + at(target) + " then " + phase(dragon));
        }
    }

    /** perch: a dragon put on its perch with somebody at every angle and distance, until it takes off, twice breathing. */
    static void perch(String[] args) throws Exception {
        boot("perch", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        var dragon = arrive();
        for (int i = 0; i < 60; i++) step();
        for (var entity : entities()) if (entity instanceof EndCrystal) entity.discard();
        double[][] spots = {{10, 0, 0}, {10, 90, 0}, {10, 180, 0}, {10, 45, 0}, {17, 170, 0}, {19, 20, 0}, {21, 20, 0}, {15, 20, 14}, {40, 60, 0}, {120, 10, 0}, {10, 0, 1}, {5, 100, 0}};
        for (int s = 0; s < spots.length; s++) {
            var spot = spots[s];
            double turn = Math.toRadians(spot[1]);
            DragonProbe.spots[0] = new Vec3(0.5 + Math.sin(turn) * spot[0], (spot[2] > 1 ? 65 + spot[2] : 65), 0.5 - Math.cos(turn) * spot[0]);
            if (spot[2] == 1) player.setGameMode(GameType.CREATIVE); else player.setGameMode(GameType.SURVIVAL);
            enter(dragon, 10);
            for (int i = 0; i < 70; i++) { hold(dragon, new Vec3(0.5, 65, 0.5), 10); step(); }
            dragon.setHealth(200);
            reseed(dragon, s);
            for (var entity : entities()) if (!(entity instanceof EnderDragon)) entity.discard();
            enter(dragon, 6);
            forget();
            for (int tick = 0; tick < 700; tick++) {
                step();
                say(s + " " + tick + " " + state(dragon));
                for (var entity : entities()) if (!(entity instanceof EnderDragon) && kinds.put(entity.getId(), "") == null)
                    say(s + " " + tick + "   new " + save(entity).toString().replace(" ", ""));
                for (var line : seen(0)) if (line.startsWith("sound") || line.startsWith("event") || line.startsWith("particles") || line.startsWith("hurt P")) say(s + " " + tick + "   " + line);
                if (phase(dragon) == 0 || phase(dragon) == 8 && tick > 400) break;
                if (s > 1 && phase(dragon) == 5 && tick > 300 || s > 5 && phase(dragon) == 7) break;
            }
        }
    }

    /** strafe <tries>: how a strafe goes on until the ball leaves, from all round and with a wall in the way now and then. */
    static void strafe(String[] args) throws Exception {
        boot("strafe", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        var dragon = arrive();
        for (int i = 0; i < 60; i++) step();
        for (var entity : entities()) if (entity instanceof EndCrystal) entity.discard();
        var dice = new java.util.Random(5);
        for (int s = 0; s < Integer.parseInt(args[0]); s++) {
            double turn = dice.nextDouble() * 6.3, far = 5 + dice.nextDouble() * 75;
            spots[0] = new Vec3(0.5 + dice.nextInt(20), 120 + dice.nextInt(20), 0.5 - dice.nextInt(20));
            var middle = spots[0].add(Math.sin(turn) * far, dice.nextInt(30) - 10, Math.cos(turn) * far);
            boolean wall = s % 5 == 4;
            if (wall) inEnd("fill " + (int) (spots[0].x - 3) + " " + (int) (spots[0].y - 2) + " " + (int) (spots[0].z + 2) + " " + (int) (spots[0].x + 3) + " " + (int) (spots[0].y + 4) + " " + (int) (spots[0].z + 2) + " bedrock");
            enter(dragon, 10);
            for (int i = 0; i < 3; i++) { hold(dragon, middle, 10); step(); }
            dragon.setYRot(dice.nextInt(360));
            dragon.setHealth(200);
            for (var entity : entities()) if (!(entity instanceof EnderDragon)) entity.discard();
            enter(dragon, 1);
            dragon.getPhaseManager().getPhase(EnderDragonPhase.STRAFE_PLAYER).setTarget(player);
            say(s + " start " + at(spots[0]) + " " + state(dragon) + " " + wall + " " + player.getEyeHeight() + " " + player.getBbHeight());
            for (int tick = 0; tick < 500; tick++) {
                boolean sight = dragon.hasLineOfSight(player);
                step();
                say(s + " " + tick + " " + state(dragon) + " " + sight + " " + at(dragon.head.position()));
                for (var entity : entities()) if (!(entity instanceof EnderDragon) && !kinds.containsKey(entity.getId())) {
                    kinds.put(entity.getId(), "");
                    say(s + " " + tick + " new " + save(entity).toString().replace(" ", ""));
                }
                if (phase(dragon) != 1) break;
            }
            if (wall) inEnd("fill " + (int) (spots[0].x - 3) + " " + (int) (spots[0].y - 2) + " " + (int) (spots[0].z + 2) + " " + (int) (spots[0].x + 3) + " " + (int) (spots[0].y + 4) + " " + (int) (spots[0].z + 2) + " air");
        }
    }

    static final String[] PLAIN = {"metadata P", "game", "moved", "voice", "motion", "sound", "particles", "blocks", "block", "add", "remove", "push", "event 2001", "chat", "earned", "blast"};

    /** bars: who the bar is shown to, for players at a spread of places, and what becomes of it when they move or the dragon goes. */
    static void bars(String[] args) throws Exception {
        boot("bars", 42);
        double[] far = {100.5, 190.5, 191.5, 192.5, 193.5, 0.5};
        join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        arrive();
        join(1, GameType.SPECTATOR, new Vec3(0.5, 128, 190.9));
        join(2, GameType.SURVIVAL, new Vec3(0.5, 128, 193.1));
        join(3, GameType.CREATIVE, new Vec3(0.5, 10, 150.5));
        join(4, GameType.SURVIVAL, new Vec3(0.5, 10, 160.5));
        for (int i = 0; i < 90; i++) { hold(dragon(), new Vec3(0.5, 90, 0.5), 0); step(); report(i, PLAIN); }
        for (double d = 188; d < 198; d += 0.5) {
            spots[2] = new Vec3(0.5, 128, 0.5 + d);
            for (int i = 0; i < 25; i++) { hold(dragon(), new Vec3(0.5, 90, 0.5), 0); step(); report((int) (d * 10), PLAIN); }
        }
        for (double y = 128; y < 330; y += 3) {
            spots[1] = new Vec3(0.5, y, 0.5);
            for (int i = 0; i < 25; i++) { hold(dragon(), new Vec3(0.5, 90, 0.5), 0); step(); report((int) y, PLAIN); }
        }
        // The dragon goes missing, then is killed outright, with somebody there.
        String last = "";
        for (int round = 0; round < 2; round++) {
            say("round " + round);
            var gone = dragon();
            forget();
            if (round == 0) gone.discard(); else inEnd("kill @e[type=ender_dragon]");
            for (int i = 0; i < 2700; i++) {
                watchTick(i, false, PLAIN);
                if (i > 100 && dragon() != null && round == 0) break;
                if (round == 1 && i > 500) break;
            }
        }
    }

    /** place: where a crystal goes, by hand and from a dispenser. */
    static void place(String[] args) throws Exception {
        boot("place", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        arrive().discard();
        for (int i = 0; i < 20; i++) step();
        var base = new BlockPos(100, 100, 0);
        spots[0] = new Vec3(100.5, 100, 3.5);
        String[] floors = {"obsidian", "bedrock", "crying_obsidian", "end_stone", "glowing_obsidian", "respawn_anchor"};
        for (var floor : floors) for (var face : net.minecraft.core.Direction.values()) placed(player, base, floor, "air", "air", "", face);
        for (var above : new String[] {"air", "water", "fire", "short_grass", "cave_air", "stone", "snow", "light"}) placed(player, base, "obsidian", above, "air", "", net.minecraft.core.Direction.UP);
        for (var above : new String[] {"stone", "water", "torch"}) placed(player, base, "obsidian", "air", above, "", net.minecraft.core.Direction.UP);
        for (var thing : new String[] {"item 100.5 101 0.5", "pig 100.5 101 0.5", "pig 100.5 102.9 0.5", "pig 100.5 103.01 0.5", "pig 101.44 101 0.5", "pig 101.46 101 0.5", "experience_orb 100.5 101 0.5", "end_crystal 100.5 101 0.5", "end_crystal 101.5 101 0.5", "end_crystal 102.5 101 0.5", "arrow 100.5 101.5 0.5", "marker 100.5 101 0.5"})
            placed(player, base, "obsidian", "air", "air", thing, net.minecraft.core.Direction.UP);
        // A dispenser over obsidian, facing down on it.
        for (var item : new String[] {"end_crystal"}) for (int way = 0; way < 2; way++) {
            inEnd("fill 98 100 -2 102 104 2 air");
            inEnd("setblock 100 100 0 obsidian");
            inEnd(way == 0 ? "setblock 100 102 0 dispenser[facing=down]{Items:[{Slot:0b,id:end_crystal,count:3}]}" : "setblock 99 101 0 dispenser[facing=east]{Items:[{Slot:0b,id:end_crystal,count:3}]}");
            inEnd(way == 0 ? "setblock 100 103 0 redstone_block" : "setblock 98 101 0 redstone_block");
            for (var entity : entities()) entity.discard();
            for (int i = 0; i < 12; i++) step();
            for (var entity : entities()) say("dispensed " + way + " " + EntityType.getKey(entity.getType()).getPath() + " " + at(entity.position()));
            inEnd("kill @e[type=!player]");
        }
    }

    static void placed(ServerPlayer player, BlockPos base, String floor, String above, String higher, String thing, net.minecraft.core.Direction face) throws Exception {
        inEnd("fill 98 100 -2 102 104 2 air strict");
        inEnd("setblock 100 100 0 " + floor + " strict");
        inEnd("setblock 100 101 0 " + above + " strict");
        inEnd("setblock 100 102 0 " + higher + " strict");
        for (var entity : entities()) entity.discard();
        var words = thing.split(" ");
        if (!thing.isEmpty()) inEnd("summon " + thing + (words[0].equals("item") ? " {Item:{id:stone,count:1}}" : " {NoGravity:1b,NoAI:1b}"));
        say("case " + floor + " " + above + " " + higher + " " + thing.replace(' ', '_') + " " + face);
        forget();
        use(player, new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.END_CRYSTAL, 2), base, face);
        for (var line : seen(0)) if (line.startsWith("sound")) say("  " + line);
        for (var entity : entities()) if (entity instanceof EndCrystal crystal) say("  crystal " + at(crystal.position()) + " " + crystal.getYRot() + " " + crystal.showsBottom());
    }

    /** egg: a click on the egg from many draws, and the fall that follows. */
    static void egg(String[] args) throws Exception {
        boot("egg", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        arrive().discard();
        for (int i = 0; i < 20; i++) step();
        spots[0] = new Vec3(100.5, 200, 3.5);
        var pos = new BlockPos(100, 200, 0);
        step();
        for (int seed = 0; seed < 60; seed++) for (int mode = 0; mode < 2; mode++) {
            // Bare air, a floor at each of three heights, then scattered blocks.
            inEnd("fill 84 191 -16 116 208 16 air strict");
            if (seed % 5 > 0 && seed % 5 < 4) inEnd("fill 84 " + (193 + 4 * (seed % 5 - 1)) + " -16 116 " + (193 + 4 * (seed % 5 - 1)) + " 16 " + (seed % 2 == 0 ? "stone" : "short_grass") + " strict");
            if (seed % 5 == 4) {
                var dice = new java.util.Random(seed);
                var kinds = new net.minecraft.world.level.block.Block[] {net.minecraft.world.level.block.Blocks.STONE, net.minecraft.world.level.block.Blocks.WATER, net.minecraft.world.level.block.Blocks.TORCH, net.minecraft.world.level.block.Blocks.SMOOTH_STONE_SLAB, net.minecraft.world.level.block.Blocks.CAVE_AIR, net.minecraft.world.level.block.Blocks.COBWEB};
                for (var at : BlockPos.betweenClosed(84, 192, -16, 116, 208, 16)) if (dice.nextInt(3) == 0) end.setBlock(at, kinds[dice.nextInt(kinds.length)].defaultBlockState(), 818);
            }
            inEnd("setblock 100 200 0 dragon_egg strict");
            player.setGameMode(mode == 0 ? GameType.SURVIVAL : GameType.CREATIVE);
            random.setSeed(seed);
            forget();
            if (mode == 0) {
                var hit = new net.minecraft.world.phys.BlockHitResult(Vec3.atCenterOf(pos), net.minecraft.core.Direction.UP, pos, false);
                var stack = seed % 2 == 0 ? net.minecraft.world.item.ItemStack.EMPTY : new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.STONE);
                player.setItemInHand(net.minecraft.world.InteractionHand.MAIN_HAND, stack);
                say("click " + seed + " " + player.gameMode.useItemOn(player, end, stack, net.minecraft.world.InteractionHand.MAIN_HAND, hit).consumesAction());
            } else {
                player.gameMode.handleBlockBreakAction(pos, ServerboundPlayerActionPacket.Action.START_DESTROY_BLOCK, net.minecraft.core.Direction.UP, 319, 0);
                say("punch " + seed);
            }
            String found = "none";
            var under = new StringBuilder();
            for (var at : BlockPos.betweenClosed(84, 192, -16, 116, 208, 16)) if (end.getBlockState(at).is(net.minecraft.world.level.block.Blocks.DRAGON_EGG)) found = (found.equals("none") ? "" : found + " and ") + at(at);
            say("  egg " + found + " " + random.nextLong());
            for (var line : seen(0)) if (!line.startsWith("block")) say("  " + line);
            if (seed < 3) { step(); for (var line : seen(0)) if (!line.startsWith("blocks")) say("  then " + line); }
        }
        // Falling, and what it lands as.
        inEnd("fill 84 190 -16 116 208 16 air strict");
        inEnd("fill 98 180 -2 102 180 2 stone");
        inEnd("setblock 100 200 0 dragon_egg");
        for (int i = 0; i < 60; i++) {
            if (i < 8) say("fall " + i + " block " + Block.getId(end.getBlockState(pos)));
            step();
            for (var entity : entities()) if (entity instanceof net.minecraft.world.entity.item.FallingBlockEntity) say("fall " + i + " " + save(entity).toString().replace(" ", ""));
            for (var line : seen(0)) if (!line.startsWith("game") && !line.startsWith("blocks")) say("fall " + i + " " + line);
        }
    }

    /** Kills the first dragon and waits for the fight to settle. */
    static ServerPlayer won(String name) throws Exception {
        boot(name, 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        arrive();
        for (int i = 0; i < 120; i++) step();
        inEnd("kill @e[type=ender_dragon]");
        for (int i = 0; i < 40; i++) step();
        for (var entity : entities()) if (!(entity instanceof EndCrystal)) entity.discard();
        spots[0] = new Vec3(0.5, 68, 20.5);
        for (int i = 0; i < 20; i++) step();
        return player;
    }

    static List<EndCrystal> summon(ServerPlayer player) throws Exception {
        var made = new ArrayList<EndCrystal>();
        for (var way : net.minecraft.core.Direction.Plane.HORIZONTAL) {
            use(player, new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.END_CRYSTAL, 2), exit().relative(way, 3), net.minecraft.core.Direction.UP);
            made.add((EndCrystal) entities().stream().filter(entity -> entity instanceof EndCrystal && entity.position().horizontalDistance() < 5).reduce((a, b) -> b).get());
        }
        return made;
    }

    static String stage() { var text = fight(); int at = text.indexOf("respawn_stage"); return (at < 0 ? "none" : text.substring(at + 15).split("\"")[0]) + " " + text.replaceAll(".*respawn_time:(\\d+).*", "$1") + " " + text.contains("respawn_crystals"); }

    /** cancel <first stage 0..> : one of the four crystals or a spike's goes at various moments, by a blow or for good. */
    static void cancel(String[] args) throws Exception {
        var player = won("cancel-" + args[0]);
        int[] moments = {5, 60, 99, 101, 130, 250, 480, 501, 560, 598};
        int m = moments[Integer.parseInt(args[0])];
        for (var way : new String[] {"blow", "discard", "spike", "portal"}) {
            var four = summon(player);
            say("round " + m + " " + way);
            forget();
            for (int tick = 0; tick < 720; tick++) {
                if (tick == m) {
                    if (way.equals("blow")) four.get(1).hurtServer(end, end.damageSources().playerAttack(player), 1);
                    if (way.equals("discard")) four.get(1).discard();
                    if (way.equals("spike")) for (var entity : entities()) if (entity instanceof EndCrystal crystal && crystal.getY() > 70 && !crystal.isRemoved()) {
                        say(tick + " vulnerable " + crystal.hurtServer(end, end.damageSources().playerAttack(player), 1) + " " + at(crystal.position()));
                        break;
                    }
                    if (way.equals("portal")) inEnd("fill -3 58 -3 3 66 3 air");
                }
                String before = stage();
                step();
                if (!before.split(" ")[0].equals(stage().split(" ")[0]) || tick == m) say(tick + " stage " + stage());
                for (var line : seen(0)) if (line.startsWith("metadata end") || line.startsWith("bar") || line.startsWith("event 3") || (line.startsWith("block") && Math.abs(tick - m) < 3)) say(tick + " " + line.substring(0, Math.min(line.length(), 200)));
                if (dragon() != null) break;
            }
            say("after " + (dragon() != null) + " " + entities().stream().filter(entity -> entity instanceof EndCrystal).count());
            for (var entity : entities()) if (entity instanceof EndCrystal crystal) say("  " + at(crystal.position()) + " " + crystal.getBeamTarget() + " " + crystal.isInvulnerable() + " " + crystal.showsBottom());
            if (dragon() != null) { inEnd("kill @e[type=ender_dragon]"); for (int i = 0; i < 5; i++) step(); }
            for (var entity : entities()) if (entity.position().horizontalDistance() < 6) entity.discard();
            for (int i = 0; i < 30; i++) step();
        }
    }

    /** held: which chunks round the island stay loaded once the dragon is dead, with somebody at a few distances. */
    static void held(String[] args) throws Exception {
        won("held");
        for (double x : new double[] {0.5, 100.5, 185.5, 200.5, 400.5}) {
            spots[0] = new Vec3(x, 128, 0.5);
            for (int i = 0; i < 700; i++) step();
            var there = new StringBuilder();
            for (int z = -14; z <= 14; z++) {
                there.append("\n  ");
                for (int cx = -14; cx <= 14; cx++) there.append(end.getChunkSource().getChunkNow(cx, z) == null ? '.' : end.isPositionEntityTicking(new BlockPos(cx * 16, 64, z * 16)) ? 'T' : 'o');
            }
            say("at " + x + there);
        }
    }

    /** clearing: what a spike takes with it as it is rebuilt: blocks at every distance, a chest, water, the old crystal and a pig. */
    static void clearing(String[] args) throws Exception {
        var player = won("clearing");
        var middle = new BlockPos(42, 100, 0);
        for (int x = -14; x <= 14; x++) for (int y = -14; y <= 14; y++) for (int z = -14; z <= 14; z++) {
            int far = Math.max(Math.abs(x), Math.max(Math.abs(y), Math.abs(z)));
            if (far >= 7 && (x == 0 || y == 0 || z == 0)) end.setBlock(middle.offset(x, y, z), net.minecraft.world.level.block.Blocks.CRYING_OBSIDIAN.defaultBlockState(), 2);
        }
        inEnd("setblock 48 105 5 chest{Items:[{Slot:0b,id:\"minecraft:diamond\",count:3}]}");
        inEnd("setblock 42 102 7 obsidian");
        inEnd("setblock 42 103 7 torch");
        for (var at : new String[] {"46 103 8", "44 89 9", "50 95 9"}) {
            inEnd("setblock " + at + " netherrack");
            inEnd("execute positioned " + at + " run setblock ~ ~1 ~ fire");
        }
        inEnd("setblock 50 95 9 air");
        for (var line : seen(0)) if (line.startsWith("event")) say("snuffed " + line);
        inEnd("summon pig 48 107.5 -5 {NoAI:1b}");
        inEnd("summon pig 42.5 101 0.5 {NoAI:1b,Health:10f}");
        for (int i = 0; i < 20; i++) step();
        summon(player);
        for (int tick = 0; tick < 150; tick++) {
            step();
            for (var line : seen(0)) if (tick > 130 && !line.startsWith("block") && !line.startsWith("move") && !line.startsWith("metadata end")) say(tick + " " + line.substring(0, Math.min(line.length(), 200)));
        }
        int[] min = {99, 99, 99}, max = {-99, -99, -99};
        int gone = 0, kept = 0;
        for (int x = -14; x <= 14; x++) for (int y = -14; y <= 14; y++) for (int z = -14; z <= 14; z++) {
            int far = Math.max(Math.abs(x), Math.max(Math.abs(y), Math.abs(z)));
            if (far < 7 || !(x == 0 || y == 0 || z == 0)) continue;
            if (end.getBlockState(middle.offset(x, y, z)).is(net.minecraft.world.level.block.Blocks.CRYING_OBSIDIAN)) { kept++; continue; }
            gone++;
            int[] at = {x, y, z};
            for (int i = 0; i < 3; i++) { min[i] = Math.min(min[i], at[i]); max[i] = Math.max(max[i], at[i]); }
        }
        say("gone " + gone + " " + java.util.Arrays.toString(min) + " " + java.util.Arrays.toString(max) + " kept " + kept);
        for (var entity : entities()) if (entity.position().distanceTo(new Vec3(42.5, 101, 0.5)) < 30) say("left " + entity.getType() + " " + at(entity.position()) + " " + (entity instanceof net.minecraft.world.entity.LivingEntity living ? living.getHealth() : 0) + " " + entity.isInvulnerable());
    }

    /** count: whether losing a spike's crystal is counted at once. */
    static void count(String[] args) throws Exception {
        boot("count", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        arrive();
        for (int i = 0; i < 130; i++) step();
        for (var way : new String[] {"blow", "kill", "blast", "discard"}) for (var entity : entities()) if (entity instanceof EndCrystal crystal && !crystal.isRemoved()) {
            say(way + " " + end.getDragonFight().aliveCrystals());
            if (way.equals("blow")) crystal.hurtServer(end, end.damageSources().playerAttack(player), 1);
            if (way.equals("kill")) crystal.kill(end);
            if (way.equals("blast")) crystal.hurtServer(end, end.damageSources().explosion(null, null), 1);
            if (way.equals("discard")) crystal.discard();
            say("  then " + end.getDragonFight().aliveCrystals());
            for (int i = 0; i < 3; i++) step();
            say("  after " + end.getDragonFight().aliveCrystals());
            break;
        }
        // How close to a spike one has to be to count, from the counting that a loss sets off.
        for (var at : "42.5 200 0.5,44.5 200 0.5,45.4 200 0.5,45.6 200 0.5,46.4 200 0.5,46.6 200 0.5,47.4 200 0.5,47.6 200 0.5,48 200 0.5,38.6 200 0.5,38.4 200 0.5,37.6 200 0.5,37.4 200 0.5,36.4 200 0.5,42.5 200 6,42.5 200 5.4,42.5 1 9,42.5 -1 0.5,42.5 -3 0.5,42.5 250 0.5,42.5 255.5 0.5,42.5 256.5 0.5,42.5 300 0.5".split(",")) {
            inEnd("kill @e[type=end_crystal]");
            for (int i = 0; i < 2; i++) step();
            inEnd("summon end_crystal " + at + " {Tags:[near]}");
            inEnd("summon end_crystal 0 220 0 {Tags:[far]}");
            for (var entity : entities()) if (entity instanceof EndCrystal crystal && crystal.getX() == 0.5) crystal.hurtServer(end, end.damageSources().explosion(null, null), 1);
            say("at " + at + " " + end.getDragonFight().aliveCrystals());
        }
    }

    /** rim: how near to its place on the rim a crystal has to be, tried by putting another down elsewhere. */
    static void rim(String[] args) throws Exception {
        var player = won("rim");
        inEnd("setblock 8 70 0 obsidian");
        for (var at : new String[] {"0.5 62 -2.5", "1.5 62 -2.5", "2.4 62 -2.5", "2.6 62 -2.5", "0.5 62 -3.5", "0.5 62 -4.4", "0.5 62 -4.6", "0.5 63 -2.5", "0.5 62.9 -2.5", "0.5 60 -2.5", "0.5 60.1 -2.5", "0.5 61 -2.5", "none"}) {
            for (var entity : entities()) if (entity.position().horizontalDistance() < 12) entity.discard();
            for (var rest : new String[] {"3.5 62 0.5", "0.5 62 3.5", "-2.5 62 0.5"}) inEnd("summon end_crystal " + rest);
            if (!at.equals("none")) inEnd("summon end_crystal " + at);
            spots[0] = new Vec3(8.5, 71, 3.5);
            step();
            use(player, new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.END_CRYSTAL, 2), new BlockPos(8, 70, 0), net.minecraft.core.Direction.UP);
            say("rim " + at + " " + stage() + " " + fight().replaceAll(".*(respawn_crystals:.*?\\]\\]).*", "$1").replaceAll("[^\\[]", "").length());
            for (var entity : entities()) if (entity instanceof EndCrystal crystal && crystal.position().horizontalDistance() < 5) { crystal.hurtServer(end, end.damageSources().playerAttack(player), 1); break; }
            step();
            say("  then " + stage());
        }
    }

    static void settle(String name) throws Exception {
        server.saveAllChunks(false, true, false);
        var poll = MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        for (int i = 0; i < 200; i++) { poll.invoke(server); Thread.sleep(5); }
    }

    /** halt <moment>: saves the world halfway through a respawn, or a fight (moment -1), or a death (-2). */
    static void halt(String[] args) throws Exception {
        int m = Integer.parseInt(args[0]);
        if (m >= 0) {
            var player = won("halt");
            summon(player);
            for (int tick = 0; tick < m; tick++) step();
        } else {
            boot("halt", 42);
            var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
            var dragon = arrive();
            for (int i = 0; i < 150; i++) step();
            if (m == -2) {
                dragon.head.hurtServer(end, end.damageSources().playerAttack(player), 10000);
                while (dragon.dragonDeathTime < 100) step();
            }
            if (m == -3) { dragon.setHealth(77); enter(dragon, 6); dragon.setPos(0.5, 65, 0.5); for (int i = 0; i < 20; i++) step(); }
            say(state(dragon) + " " + dragon.dragonDeathTime + " " + dragon.getYHeadRot());
            say(save(dragon).toString());
        }
        say(fight());
        settle("halt");
    }

    /** resume: the same world again after a restart. Run it in the directory halt left. */
    static void resume(String[] args) throws Exception {
        boot("halt", 42);
        say("saved " + fight());
        for (int i = 0; i < 60; i++) { end.tick(() -> true); pump(); }
        say("empty " + fight());
        join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        for (int tick = 0; tick < Integer.parseInt(args[0]); tick++) watchTick(tick, false, "metadata P", "game", "moved", "voice", "motion", "sound", "blocks", "add item", "metadata item", "remove item");
        if (dragon() != null) say(state(dragon()) + " " + dragon().dragonDeathTime + " " + dragon().getYHeadRot());
    }

    /** gateways: where a gateway takes a player, an item, a pearl and a pig, and how they come back. */
    static void gateways(String[] args) throws Exception {
        var player = won("gateways");
        var gate = new BlockPos(-96, 75, -1);
        spots[0] = new Vec3(-90.5, 75, -0.5);
        for (int i = 0; i < 40; i++) step();
        forget();
        String[] kinds = {"player", "item", "pig", "ender_pearl", "arrow", "boat", "player"};
        for (var kind : kinds) {
            say("trip " + kind + " " + end.getBlockEntity(gate).saveWithFullMetadata(end.registryAccess()));
            Entity thing = player;
            if (!kind.equals("player")) {
                thing = BuiltInRegistries.ENTITY_TYPE.getValue(net.minecraft.resources.Identifier.parse(kind.equals("boat") ? "oak_boat" : kind)).create(end, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
                if (thing instanceof net.minecraft.world.entity.item.ItemEntity item) item.setItem(new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.STONE));
                if (thing instanceof net.minecraft.world.entity.projectile.Projectile shot) shot.setOwner(player);
                thing.setPos(-95.5, 75.2, -0.5);
                thing.setNoGravity(true);
                end.addFreshEntity(thing);
            } else { spots[0] = null; player.setPos(-95.5, 75.2, -0.5); player.setDeltaMovement(0.1, 0.05, 0.2); end.getChunkSource().move(player); }
            long began = System.nanoTime();
            for (int tick = 0; tick < 130; tick++) {
                if (thing == player && player.position().distanceTo(Vec3.atCenterOf(gate)) < 3) { player.setPos(-95.5, 75.2, -0.5); }
                step();
                if (tick < 8 || tick % 40 == 0) say(tick + " " + (thing.isRemoved() ? "gone" : at(thing.position()) + " " + at(thing.getDeltaMovement()) + " " + thing.getYRot() + " " + thing.getXRot() + " " + thing.getPortalCooldown()) + " player " + at(player.position()));
                for (var line : seen(0)) if (line.startsWith("action") || line.startsWith("event") || line.startsWith("moved") || line.startsWith("data") || line.startsWith("sound") && tick < 10) say(tick + " " + line);
            }
            say("exit " + end.getBlockEntity(gate).saveWithFullMetadata(end.registryAccess()));
            if (thing != player) thing.discard();
            if (thing == player && args.length > 0) break;
            if (thing == player) {
                // Look at the far side, then come back.
                var far = player.blockPosition();
                for (var pos : BlockPos.betweenClosed(far.offset(-20, -20, -20), far.offset(20, 20, 20))) if (end.getBlockState(pos).is(net.minecraft.world.level.block.Blocks.END_GATEWAY)) {
                    say("far gateway " + at(pos) + " " + end.getBlockEntity(pos).saveWithFullMetadata(end.registryAccess()));
                    var there = pos.immutable();
                    for (int tick = 0; tick < 60; tick++) {
                        if (player.position().distanceTo(Vec3.atCenterOf(there)) < 30) player.setPos(Vec3.atBottomCenterOf(there));
                        player.setDeltaMovement(Vec3.ZERO);
                        step();
                        if (tick < 6) say("back " + tick + " " + at(player.position()) + " " + at(player.getDeltaMovement()));
                        for (var line : seen(0)) if (line.startsWith("action") || line.startsWith("event") || line.startsWith("moved") || line.startsWith("data")) say("back " + tick + " " + line);
                    }
                    break;
                }
                spots[0] = new Vec3(-90.5, 75, -0.5);
                for (int i = 0; i < 60; i++) step();
                forget();
            }
        }
    }

    /** odds: a kill on the perch, breath cut short, landing with an egg on the pillar and hitboxes while perched. */
    static void odds(String[] args) throws Exception {
        boot("odds", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        var dragon = arrive();
        for (int i = 0; i < 60; i++) step();
        spots[0] = new Vec3(10.5, 65, 0.5);
        for (int i = 0; i < 40; i++) step();
        for (var entity : entities()) if (entity instanceof EndCrystal) entity.discard();
        enter(dragon, 3);
        say("bare " + at(dragon.getPhaseManager().getCurrentPhase().getFlyTargetLocation()));
        dragon.getPhaseManager().getCurrentPhase().doServerTick(end);
        say("bare " + at(dragon.getPhaseManager().getCurrentPhase().getFlyTargetLocation()));
        inEnd("setblock 0 65 0 dragon_egg");
        enter(dragon, 10); enter(dragon, 3);
        dragon.getPhaseManager().getCurrentPhase().doServerTick(end);
        say("egg " + at(dragon.getPhaseManager().getCurrentPhase().getFlyTargetLocation()));
        inEnd("setblock 0 65 0 air");
        for (int phase = 5; phase <= 7; phase++) {
            for (int i = 0; i < 20; i++) { hold(dragon, new Vec3(0.5, 65, 0.5), 10); step(); }
            enter(dragon, phase);
            for (int i = 0; i < 3; i++) step();
            say("boxes " + phase + " " + state(dragon) + " " + boxes(dragon));
        }
        for (int i = 0; i < 20; i++) { hold(dragon, new Vec3(0.5, 65, 0.5), 10); step(); }
        enter(dragon, 5);
        forget();
        for (int tick = 0; tick < 60; tick++) {
            if (tick == 30) say("cut " + parts(dragon)[2].hurtServer(end, end.damageSources().playerAttack(player), 210));
            step();
            say("breath " + tick + " " + state(dragon));
            for (var entity : entities()) if (entity instanceof net.minecraft.world.entity.AreaEffectCloud cloud) say("  cloud " + at(cloud.position()) + " " + cloud.getRadius() + " " + cloud.tickCount);
        }
        for (var entity : entities()) if (!(entity instanceof EnderDragon)) entity.discard();
        for (int i = 0; i < 20; i++) { hold(dragon, new Vec3(0.5, 65, 0.5), 10); step(); }
        dragon.setHealth(40);
        enter(dragon, 6);
        step();
        forget();
        say("fell " + dragon.head.hurtServer(end, end.damageSources().playerAttack(player), 100) + " " + state(dragon));
        for (int tick = 0; tick < 400; tick++) {
            watchTick(tick, true, "metadata P", "game", "moved", "voice", "motion", "blocks", "add ex", "metadata ex", "remove ex", "new ex");
            if (dragon() == null) break;
        }
    }

    static BlockPos ringSpot(int i) {
        return new BlockPos(net.minecraft.util.Mth.floor(96 * Math.cos(2 * (-Math.PI + Math.PI / 20 * i))), 75, net.minecraft.util.Mth.floor(96 * Math.sin(2 * (-Math.PI + Math.PI / 20 * i))));
    }

    static Entity drop(String kind, Vec3 where, ServerPlayer owner) {
        var thing = BuiltInRegistries.ENTITY_TYPE.getValue(net.minecraft.resources.Identifier.parse(kind)).create(end, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
        if (thing instanceof net.minecraft.world.entity.item.ItemEntity item) item.setItem(new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.STONE));
        if (thing instanceof net.minecraft.world.entity.projectile.Projectile shot) shot.setOwner(owner);
        thing.setPos(where);
        thing.setNoGravity(true);
        end.addFreshEntity(thing);
        return thing;
    }

    /** exits <seed> <first> <last>: where each gateway of the ring leads, with the ground round the exit. */
    static void exits(String[] args) throws Exception {
        long seed = Long.parseLong(args[0]);
        boot("exits", seed);
        var player = join(0, GameType.CREATIVE, new Vec3(100.5, 49, 0.5));
        arrive();
        for (int i = Integer.parseInt(args[1]); i <= Integer.parseInt(args[2]); i++) {
            var gate = ringSpot(i);
            spots[0] = new Vec3(gate.getX() + 4.5, 75, gate.getZ() + 0.5);
            for (int t = 0; t < 25; t++) step();
            end.setBlockAndUpdate(gate, net.minecraft.world.level.block.Blocks.END_GATEWAY.defaultBlockState());
            step();
            var item = drop("pig", new Vec3(gate.getX() + 0.5, 75.05, gate.getZ() + 0.5), player);
            for (int t = 0; t < 80 && item.position().horizontalDistance() < 400 && !item.isRemoved(); t++) step();
            var text = end.getBlockEntity(gate).saveWithFullMetadata(end.registryAccess());
            say("exit " + i + " " + at(gate) + " " + text.getIntArray("exit_portal").map(java.util.Arrays::toString).orElse("none") + " landed " + (item.isRemoved() ? "gone" : at(item.position())));
            for (var to : text.getIntArray("exit_portal").stream().toList()) {
                var far = new BlockPos(to[0], to[1], to[2]);
                tops("chunk " + i, far.getX() >> 4, far.getZ() >> 4);
                var line = new StringBuilder();
                double long_ = Math.hypot(gate.getX(), gate.getZ());
                for (int k = 1024 - 24 * 16; k <= 1024 + 24 * 16; k += 16) {
                    int cx = net.minecraft.util.Mth.floor(gate.getX() / long_ * k) >> 4, cz = net.minecraft.util.Mth.floor(gate.getZ() / long_ * k) >> 4;
                    var chunk = end.getChunk(cx, cz);
                    int n = 0;
                    for (var section : chunk.getSections()) if (!section.hasOnlyAir()) n++;
                    line.append(' ').append(k).append(':').append(cx).append(',').append(cz).append('=').append(n);
                }
                say("line " + i + line);
                if (end.getBlockEntity(far) != null) say("far " + i + " " + end.getBlockEntity(far).saveWithFullMetadata(end.registryAccess()));
            }
            for (var entity : entities()) if (entity.position().horizontalDistance() > 200) entity.discard();
        }
    }

    /** Every block of a chunk's columns that has air above it, lowest first. */
    static void tops(String name, int cx, int cz) {
        var made = new StringBuilder(name + " " + cx + " " + cz);
        for (int x = 0; x < 16; x++) for (int z = 0; z < 16; z++) for (int y = 0; y < 255; y++) {
            var pos = new BlockPos(cx * 16 + x, y, cz * 16 + z);
            if (!end.getBlockState(pos).isAir() && end.getBlockState(pos.above()).isAir()) made.append(' ').append(x).append(',').append(y).append(',').append(z).append(',').append(BuiltInRegistries.BLOCK.getKey(end.getBlockState(pos).getBlock()).getPath());
        }
        say(made.toString());
    }

    /** passages: gateways that know their exit, exactly or not, over ground, over the void and in a wall, and how soon each works again. */
    static void passages(String[] args) throws Exception {
        var player = won("passages");
        spots[0] = new Vec3(30.5, 120, 0.5);
        for (int i = 0; i < 30; i++) step();
        String[][] cases = {
            {"exact", "{exit_portal:[I;40,120,0],ExactTeleport:1b}", ""},
            {"near", "{exit_portal:[I;40,120,0]}", ""},
            {"floor", "{exit_portal:[I;40,120,0]}", "fill 38 118 -2 42 118 2 stone"},
            {"high", "{exit_portal:[I;40,120,0]}", "setblock 43 123 3 stone"},
            {"low", "{exit_portal:[I;40,120,0]}", "setblock 45 115 5 stone"},
            {"slab", "{exit_portal:[I;40,120,0]}", "setblock 41 119 1 stone_slab"},
            {"roofed", "{exit_portal:[I;40,120,0]}", "fill 39 119 -1 41 120 1 stone"},
            {"two", "{exit_portal:[I;40,120,0]}", "fill 41 117 0 41 118 0 stone"},
            {"bedrock", "{exit_portal:[I;40,120,0]}", "setblock 41 118 0 bedrock"},
            {"own", "{exit_portal:[I;40,120,0]}", "setblock 40 118 0 stone"},
            {"gap1", "{exit_portal:[I;40,120,0]}", "setblock 41 117 0 stone", "setblock 41 119 0 bedrock"},
            {"gap2", "{exit_portal:[I;40,120,0]}", "setblock 41 117 0 stone", "setblock 41 120 0 bedrock"},
            {"glass", "{exit_portal:[I;40,120,0]}", "setblock 41 117 0 glass"},
            {"leaves", "{exit_portal:[I;40,120,0]}", "setblock 41 117 0 oak_leaves"},
            {"wet", "{exit_portal:[I;40,120,0]}", "setblock 41 117 0 stone", "setblock 41 118 0 water"},
            {"slabbed", "{exit_portal:[I;40,120,0]}", "setblock 41 117 0 stone", "setblock 41 118 0 stone_slab"},
            {"sand", "{exit_portal:[I;40,120,0]}", "setblock 41 117 0 soul_sand"},
            {"sky", "{exit_portal:[I;40,120,0]}", "setblock 41 200 0 stone"},
            {"top", "{exit_portal:[I;40,120,0]}", "setblock 41 255 0 stone"},
            {"wide", "{exit_portal:[I;40,120,0]}", "setblock 34 150 0 stone"},
            {"wide5", "{exit_portal:[I;40,120,0]}", "setblock 35 150 0 stone"},
            {"plain", "{}", ""},
            {"old", "{Age:5000L,exit_portal:[I;40,120,0],ExactTeleport:1b}", ""},
        };
        for (var it : cases) {
            // Water from the wet plot can reach the lower landing and lift the next pig.
            inEnd("fill 25 98 -15 55 111 15 air replace water");
            inEnd("fill 33 112 -7 47 128 7 air");
            inEnd("fill 33 129 -7 47 255 7 air");
            inEnd("setblock 30 120 5 air");
            inEnd("fill 28 119 -2 32 123 2 air");
            for (int c = 2; c < it.length; c++) if (!it[c].isEmpty()) inEnd(it[c]);
            for (int i = 0; i < 3; i++) step();
            inEnd("setblock 30 120 5 end_gateway" + it[1]);
            step();
            for (var kind : new String[] {"pig", "item", "ender_pearl"}) {
                forget();
                var thing = drop(kind, new Vec3(30.7, 120.1, 5.4), player);
                thing.setDeltaMovement(kind.equals("pig") ? new Vec3(0.1, 0, 0) : Vec3.ZERO);
                thing.setYRot(33);
                int gone = -1;
                for (int t = 0; t < 130; t++) {
                    var was = thing.position();
                    step();
                    if (thing.isRemoved() || thing.position().distanceTo(was) > 3) { gone = t; break; }
                }
                say(it[0] + " " + kind + " " + gone + " " + (thing.isRemoved() ? "gone" : at(thing.position()) + " " + at(thing.getDeltaMovement()) + " " + thing.getYRot() + " " + thing.getPortalCooldown()) + " " + end.getBlockEntity(new BlockPos(30, 120, 5)).saveWithFullMetadata(end.registryAccess()));
                for (var line : seen(0)) if (line.startsWith("action") || line.startsWith("event") || line.startsWith("data")) say("  " + line);
                for (var pos : BlockPos.betweenClosed(33, 112, -7, 47, 128, 7)) if (end.getBlockState(pos).is(net.minecraft.world.level.block.Blocks.END_GATEWAY)) say("  gate at " + at(pos));
                thing.discard();
                if (it[0].equals("plain")) break;
            }
        }
        // Three things in the gate at once: how long each waits for the last.
        inEnd("setblock 30 120 5 air");
        inEnd("setblock 30 120 5 end_gateway{exit_portal:[I;40,120,0],ExactTeleport:1b}");
        var things = new Entity[] {drop("item", new Vec3(30.5, 120.1, 5.5), player), drop("pig", new Vec3(30.5, 120.1, 5.5), player), drop("oak_boat", new Vec3(30.5, 120.1, 5.5), player), drop("arrow", new Vec3(30.5, 120.1, 5.5), player)};
        for (int t = 0; t < 260; t++) {
            step();
            if (t < 4) for (var thing : things) say("waiting " + t + " " + (thing == null ? "-" : at(thing.position()) + " " + thing.isRemoved() + " " + thing.isPassenger() + " " + thing.getPortalCooldown()));
            for (int i = 0; i < things.length; i++) if (things[i] != null && (things[i].isRemoved() || things[i].getX() > 35)) { say("queue " + t + " " + i + " " + at(things[i].position()) + " " + end.getBlockEntity(new BlockPos(30, 120, 5)).saveWithFullMetadata(end.registryAccess())); things[i].discard(); things[i] = null; }
        }
        // An old gate shuts for a moment now and then.
        for (long age : new long[] {0, 195, 1195, 2390, 4790}) {
            inEnd("setblock 30 120 5 air");
            inEnd("setblock 30 120 5 end_gateway{Age:" + age + "L,exit_portal:[I;40,120,0],ExactTeleport:1b}");
            forget();
            for (int t = 0; t < 15; t++) { step(); for (var line : seen(0)) if (line.startsWith("action") || line.startsWith("event") || line.startsWith("data")) say("old " + age + " " + t + " " + line); }
            var thing = drop("oak_boat", new Vec3(30.5, 120.1, 5.5), player);
            for (int t = 0; t < 60; t++) { step(); if (thing.getX() > 35) { say("aged " + age + " " + t); break; } }
            thing.discard();
        }
        // A rider and its horse, and a player riding a pig.
        var horse = drop("horse", new Vec3(30.5, 120.1, 5.5), player);
        var rider = drop("pig", new Vec3(30.5, 121.1, 5.5), player);
        rider.startRiding(horse, true, true);
        for (int t = 0; t < 60; t++) step();
        say("tree " + at(horse.position()) + " " + at(rider.position()) + " " + rider.isPassenger() + " " + horse.getPortalCooldown() + " " + rider.getPortalCooldown());
    }

    /** A gateway over a hole, how near is near enough, one in the overworld and somebody riding through. */
    static void edges(String[] args) throws Exception {
        var player = won("edges");
        spots[0] = new Vec3(30.5, 120, 0.5);
        for (int i = 0; i < 30; i++) step();
        var gate = new BlockPos(30, 120, 5);
        // Nothing to stand on for five blocks round, with and without a block in the exit's own column.
        for (int y = 0; y < 256; y += 60) inEnd("fill 33 " + y + " -7 47 " + Math.min(255, y + 59) + " 7 air");
        for (var own : new boolean[] {false, true}) {
            if (own) inEnd("setblock 40 90 0 stone");
            inEnd("setblock 30 120 5 air");
            inEnd("setblock 30 120 5 end_gateway{exit_portal:[I;40,120,0]}");
            var pig = drop("pig", new Vec3(30.5, 120.1, 5.5), player);
            for (int t = 0; t < 4; t++) step();
            say("hole " + own + " " + at(pig.position()) + " " + end.getBlockEntity(gate).saveWithFullMetadata(end.registryAccess()));
            pig.discard();
        }
        // Contact, for a pig 0.9 wide and 0.9 tall.
        for (double off : new double[] {0.949, 0.951, 0.94999, 0.95001}) for (int way = 0; way < 4; way++) {
            inEnd("setblock 30 120 5 air");
            inEnd("setblock 30 120 5 end_gateway{exit_portal:[I;40,120,0],ExactTeleport:1b}");
            var spot = way == 0 ? new Vec3(30.5 + off, 120.05, 5.5) : way == 1 ? new Vec3(30.5, 120.05, 5.5 - off) : way == 2 ? new Vec3(30.5, 120.05 + off, 5.5) : new Vec3(30.5, 119.1 - off + 0.95, 5.5);
            var pig = drop("pig", spot, player);
            for (int t = 0; t < 4; t++) step();
            say("touch " + off + " " + way + " " + (pig.position().distanceTo(spot) > 3));
            pig.discard();
        }
        // A player on a pig, then a player alone.
        inEnd("setblock 30 120 5 air");
        inEnd("setblock 30 120 5 end_gateway{exit_portal:[I;40,120,0],ExactTeleport:1b}");
        var mount = drop("pig", new Vec3(30.5, 122.1, 5.5), player);
        player.startRiding(mount, true, true);
        step();
        mount.setPos(30.5, 120.1, 5.5);
        forget();
        for (int t = 0; t < 4; t++) {
            step();
            say("mounted " + t + " " + at(mount.position()) + " " + at(player.position()) + " " + player.isPassenger() + " " + mount.getPortalCooldown() + " " + player.getPortalCooldown());
            for (var line : seen(0)) if (line.startsWith("moved") || line.startsWith("action")) say("  " + line);
        }
        player.stopRiding();
        mount.discard();
        // The overworld.
        command("forceload add -16 -16 47 15");
        for (int t = 0; t < 40; t++) { step(); while (overworld.getChunkSource().pollTask()) {} Thread.sleep(5); }
        for (var data : new String[] {"{exit_portal:[I;40,220,0],ExactTeleport:1b}", "{exit_portal:[I;40,220,0]}", "{}"}) {
            command("setblock 0 220 0 air");
            command("setblock 0 220 0 end_gateway" + data);
            var pig = net.minecraft.world.entity.EntityTypes.PIG.create(overworld, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
            pig.setPos(0.5, 220.1, 0.5);
            pig.setNoGravity(true);
            overworld.getChunk(2, 0);
            say("added " + overworld.addFreshEntity(pig) + " " + overworld.isPositionEntityTicking(new BlockPos(0, 220, 0)));
            for (int t = 0; t < 60; t++) step();
            say("overworld " + data + " " + at(pig.position()) + " " + pig.tickCount + " " + overworld.getBlockEntity(new BlockPos(0, 220, 0)).saveWithFullMetadata(end.registryAccess()));
            pig.discard();
        }
    }

    /** crowd: who gets through a gateway first, and when it opens again. */
    static void crowd(String[] args) throws Exception {
        var player = won("crowd");
        spots[0] = new Vec3(30.5, 120, 0.5);
        for (int i = 0; i < 30; i++) step();
        var gate = new BlockPos(30, 120, 5);
        for (var kinds : new String[][] {{"item"}, {"pig"}, {"boat"}, {"experience_orb"}, {"pig", "pig"}, {"item", "pig"}, {"pig", "item"}, {"arrow", "pig"}, {"pig", "arrow"}, {"arrow", "arrow"}, {"ender_pearl", "item"}, {"armor_stand", "tnt"}}) {
            for (int early = 0; early < 2; early++) {
                inEnd("setblock 30 120 5 air");
                inEnd("setblock 30 120 5 end_gateway{exit_portal:[I;40,120,0],ExactTeleport:1b}");
                if (early == 0) for (int t = 0; t < 3; t++) step();
                var things = new Entity[kinds.length];
                for (int i = 0; i < kinds.length; i++) things[i] = drop(kinds[i].equals("boat") ? "oak_boat" : kinds[i], new Vec3(30.3 + i * 0.4, 120.1, 5.5), player);
                forget();
                for (int t = 0; t < 130; t++) {
                    step();
                    for (var line : seen(0)) if (line.startsWith("action")) say("crowd " + String.join("+", kinds) + " " + early + " " + t + " action");
                    for (int i = 0; i < things.length; i++) if (things[i] != null && (things[i].isRemoved() || things[i].getX() > 35)) {
                        say("crowd " + String.join("+", kinds) + " " + early + " " + t + " " + i + " " + things[i].isRemoved() + " " + things[i].getPortalCooldown());
                        things[i].discard();
                        things[i] = null;
                    }
                }
                for (var thing : things) if (thing != null) { say("crowd " + String.join("+", kinds) + " " + early + " stayed " + at(thing.position())); thing.discard(); }
            }
        }
    }

    /** rest: how long a gateway rests after each kind of visitor, and whether it says so. */
    static void rest(String[] args) throws Exception {
        var player = won("rest");
        spots[0] = new Vec3(30.5, 120, 0.5);
        for (int i = 0; i < 30; i++) step();
        var at = new BlockPos(30, 120, 5);
        for (var kind : new String[] {"pig", "oak_boat", "armor_stand", "tnt", "item", "arrow", "horse", "minecart"}) for (double x : new double[] {30.3, 30.5, 30.7}) for (int wait = 0; wait < 3; wait++) {
            inEnd("setblock 30 120 5 air");
            inEnd("setblock 30 120 5 end_gateway{exit_portal:[I;40,120,0],ExactTeleport:1b}");
            for (int t = 0; t < wait + 1; t++) step();
            var thing = drop(kind, new Vec3(x, 120.1, 5.5), player);
            forget();
            var line = new StringBuilder("rest " + kind + " " + x + " " + wait + " id " + thing.getId() % 4);
            var gate = (net.minecraft.world.level.block.entity.TheEndGatewayBlockEntity) end.getBlockEntity(at);
            for (int t = 0; t < 44; t++) {
                step();
                boolean told = false;
                for (var row : seen(0)) told |= row.startsWith("action");
                if (thing != null && (thing.isRemoved() || thing.getX() > 35)) { line.append(" went ").append(t); thing.discard(); thing = null; }
                if (told) line.append(" told ").append(t);
                if (t < 3 || t > 38) line.append(" ").append(Math.round(40 * (1 - gate.getCooldownPercent(0))));
            }
            say(line.toString());
            if (thing != null) thing.discard();
        }
        // Visitors that can't go through: one that has just come from a portal and one with nowhere to go.
        for (int cold = 0; cold < 2; cold++) {
            inEnd("setblock 30 120 5 air");
            inEnd("setblock 30 120 5 end_gateway{exit_portal:[I;40,120,0],ExactTeleport:1b}");
            for (int t = 0; t < 2; t++) step();
            var thing = drop("item", new Vec3(30.5, 120.1, 5.5), player);
            if (cold == 0) thing.setPortalCooldown(5);
            else { var boat = drop("minecart", new Vec3(30.5, 122.1, 5.5), player); thing.startRiding(boat, true, true); boat.setPos(30.5, 121.3, 5.5); }
            forget();
            var gate = (net.minecraft.world.level.block.entity.TheEndGatewayBlockEntity) end.getBlockEntity(at);
            for (int t = 0; t < 12; t++) {
                step();
                boolean told = false;
                for (var row : seen(0)) told |= row.startsWith("action");
                say("cold " + cold + " " + t + " " + at(thing.position()) + " " + thing.getPortalCooldown() + " " + told + " " + Math.round(40 * (1 - gate.getCooldownPercent(0))));
            }
            if (thing.getVehicle() != null) thing.getVehicle().discard();
            thing.discard();
        }
    }

    /** barren <seed> <first> <last>: a gateway with no island to be found, and what it makes. */
    static void barren(String[] args) throws Exception {
        boot("barren", Long.parseLong(args[0]));
        var player = join(0, GameType.CREATIVE, new Vec3(100.5, 49, 0.5));
        arrive();
        int found = 0;
        for (int a = Integer.parseInt(args[1]); a <= Integer.parseInt(args[2]) && found < 2; a++) {
            var gate = new BlockPos((int) Math.round(1000 * Math.cos(Math.toRadians(a * 3))), 0, (int) Math.round(1000 * Math.sin(Math.toRadians(a * 3))));
            double far = Math.hypot(gate.getX(), gate.getZ());
            int k = 0;
            for (; k <= 18; k++) {
                int cx = net.minecraft.util.Mth.floor(gate.getX() / far * (1024 + k * 16)) >> 4, cz = net.minecraft.util.Mth.floor(gate.getZ() / far * (1024 + k * 16)) >> 4;
                boolean bare = true;
                for (var section : end.getChunk(cx, cz).getSections()) bare &= section.hasOnlyAir();
                if (!bare) break;
            }
            say("way " + a + " " + k);
            if (k < 17) continue;
            found++;
            var near = gate.above(90);
            spots[0] = new Vec3(near.getX() + 4.5, 90, near.getZ() + 0.5);
            for (int t = 0; t < 25; t++) step();
            end.setBlockAndUpdate(near, net.minecraft.world.level.block.Blocks.END_GATEWAY.defaultBlockState());
            step();
            var pig = drop("pig", new Vec3(near.getX() + 0.5, 90.05, near.getZ() + 0.5), player);
            for (int t = 0; t < 80 && pig.position().distanceTo(Vec3.atCenterOf(near)) < 20 && !pig.isRemoved(); t++) step();
            var text = end.getBlockEntity(near).saveWithFullMetadata(end.registryAccess());
            say("exit " + a + " " + at(near) + " " + text.getIntArray("exit_portal").map(java.util.Arrays::toString).orElse("none") + " landed " + at(pig.position()));
            for (var to : text.getIntArray("exit_portal").stream().toList()) {
                var middle = new BlockPos(to[0], to[1], to[2]);
                for (int y = 4; y >= -16; y--) {
                    var row = new StringBuilder("layer " + y);
                    for (int x = -24; x <= 24; x++) for (int z = -24; z <= 24; z++) { var state = end.getBlockState(middle.offset(x, y, z)); if (!state.isAir()) row.append(' ').append(x).append(',').append(z).append('=').append(BuiltInRegistries.BLOCK.getKey(state.getBlock()).getPath()); }
                    say(row.toString());
                }
            }
        }
    }

    /** How the dragon is tracked, whether one that was just hurt still bites, and what a gateway opening nearby sounds like. */
    static void facts(String[] args) throws Exception {
        boot("facts", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        var dragon = arrive();
        for (var type : List.of(net.minecraft.world.entity.EntityTypes.ENDER_DRAGON, net.minecraft.world.entity.EntityTypes.END_CRYSTAL, net.minecraft.world.entity.EntityTypes.DRAGON_FIREBALL))
            say("type " + EntityType.getKey(type).getPath() + " range " + type.clientTrackingRange() + " every " + type.updateInterval() + " deltas " + type.trackDeltas()
                + " fireproof " + type.fireImmune() + " " + type.getCategory() + " " + type.getWidth() + " " + type.getHeight() + " peaceful " + type.isAllowedInPeaceful());
        var middle = new Vec3(0.5, 150, 0.5);
        inEnd("kill @e[type=end_crystal]");
        for (var wound : new boolean[] {false, true}) for (var where : new Vec3[] {new Vec3(0.5, 149, -5.9), new Vec3(7.2, 151, 0.5)}) {
            for (int i = 0; i < 14; i++) {
                // A new pig each time, for its own hurt cooldown would hide the next bite.
                var pig = net.minecraft.world.entity.EntityTypes.PIG.create(end, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
                pig.setPos(where);
                pig.setNoGravity(true);
                end.addFreshEntity(pig);
                pig.tickCount = 100;
                if (wound && i == 0) parts(dragon)[2].hurtServer(end, end.damageSources().playerAttack(player), 7);
                hold(dragon, middle, 0);
                end.tickNonPassenger(dragon);
                say("wounded " + wound + " " + at(where) + " " + i + " hurt " + dragon.hurtTime + " " + pig.getHealth() + " " + at(pig.getDeltaMovement()));
                pig.discard();
            }
        }
        // The first gateway to open is known from the saved fight.
        int next = Integer.parseInt(fight().replaceAll(".*gateways:\\[[^]]*,(\\d+)\\].*", "$1"));
        double way = 2 * (-Math.PI + Math.PI / 20 * next);
        say("gateway " + next + " at " + 96 * Math.cos(way) + " " + 96 * Math.sin(way));
        spots[0] = new Vec3(96 * Math.cos(way), 75, 96 * Math.sin(way) + 30);
        for (int i = 0; i < 40; i++) step();
        forget();
        dragon.kill(end);
        for (int i = 0; i < 5; i++) { step(); report(i, "metadata", "moved", "game", "add", "blocks"); }
    }

    /** What a player's own attack and real projectiles do through a part. */
    static void blows(String[] args) throws Exception {
        boot("blows", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        arrive().discard();
        inEnd("kill @e[type=end_crystal]");
        for (int i = 0; i < 5; i++) step();
        var middle = new Vec3(0.5, 150, 0.5);
        spots[0] = new Vec3(0.5, 150, 7.5);
        for (int phase : new int[] {0, 6}) for (var way : "fist sword knock fire sprint fall mace arrow punch flame trident snowball firework".split(" ")) for (int part : new int[] {0, 2, 4}) {
            for (var entity : entities()) entity.discard();
            var dragon = loose(middle);
            for (int i = 0; i < 14; i++) { hold(dragon, middle, phase); step(); }
            hold(dragon, middle, phase);
            var item = switch (way) {
                case "sword", "sprint", "fall" -> "iron_sword";
                case "knock" -> "iron_sword[enchantments={knockback:2}]";
                case "fire" -> "iron_sword[enchantments={fire_aspect:1}]";
                case "mace" -> "mace";
                default -> "air";
            };
            command("item replace entity P0 weapon.mainhand with " + item);
            player.setYRot(180);
            player.setSprinting(way.equals("sprint"));
            player.setOnGround(!way.equals("fall") && !way.equals("mace"));
            player.fallDistance = way.equals("fall") ? 1 : way.equals("mace") ? 4 : 0;
            for (int i = 0; i < 40; i++) player.doTick();
            player.setPos(spots[0]);
            player.setDeltaMovement(Vec3.ZERO);
            player.setOnGround(!way.equals("fall") && !way.equals("mace"));
            player.fallDistance = way.equals("fall") ? 1 : way.equals("mace") ? 4 : 0;
            pair(dragon);
            forget();
            var target = parts(dragon)[part];
            Entity shot = null;
            String extra = "";
            if (item.equals("air") && !way.equals("fist")) {
                var kind = switch (way) { case "trident" -> "trident"; case "snowball" -> "snowball"; case "firework" -> "firework_rocket"; default -> "arrow"; };
                shot = BuiltInRegistries.ENTITY_TYPE.getValue(net.minecraft.resources.Identifier.parse(kind)).create(end, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
                var projectile = (net.minecraft.world.entity.projectile.Projectile) shot;
                projectile.setOwner(player);
                if (shot instanceof net.minecraft.world.entity.projectile.arrow.AbstractArrow arrow && way.equals("flame")) arrow.igniteForSeconds(100);
                var box = target.getBoundingBox();
                shot.setPos(box.getCenter().add(0, box.getYsize() / 2 + 1.2, 0));
                shot.setDeltaMovement(0, -2, 0);
                end.addFreshEntity(shot);
                end.tickNonPassenger(shot);
                extra = " shot " + shot.isRemoved() + " " + at(shot.position()) + " " + at(shot.getDeltaMovement()) + " burning " + shot.isOnFire();
            } else player.attack(target);
            say("blow " + phase + " " + way + " " + target.name + " " + dragon.getHealth() + " " + at(dragon.getDeltaMovement()) + " fire " + dragon.getRemainingFireTicks() + " arrows " + dragon.getArrowCount()
                + " wear " + player.getMainHandItem().getDamageValue() + " fell " + player.fallDistance + " sprint " + player.isSprinting() + " me " + at(player.getDeltaMovement()) + extra);
            for (var line : seen(0)) if (!line.startsWith("game") && !line.startsWith("moved")) say("  " + line);
        }
    }

    /** What blasts, potions, effects and a name do to a dragon that is held still. */
    static void odds_and_ends(String[] args) throws Exception {
        boot("ends", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        arrive().discard();
        inEnd("kill @e[type=end_crystal]");
        for (int i = 0; i < 5; i++) step();
        var middle = new Vec3(0.5, 150, 0.5);
        spots[0] = new Vec3(0.5, 150, 30.5);
        double[][] places = {{0, -1, -9}, {0, 4, 0}, {0, 0, -12}, {10, 1, 0}, {0, 2, 12}, {0, 12, 0}, {0, 0.5, 0}};
        for (int phase : new int[] {0, 6}) for (var place : places) for (var way : new String[] {"blast", "mine", "wind", "splash", "cloud", "lightning"}) {
            for (var entity : entities()) entity.discard();
            var dragon = loose(middle);
            for (int i = 0; i < 14; i++) { hold(dragon, middle, phase); step(); }
            hold(dragon, middle, phase);
            var at = middle.add(place[0], place[1], place[2]);
            forget();
            switch (way) {
                case "blast" -> end.explode(null, at.x, at.y, at.z, 6, false, Level.ExplosionInteraction.NONE);
                case "mine" -> end.explode(player, at.x, at.y, at.z, 6, false, Level.ExplosionInteraction.NONE);
                case "wind" -> { inEnd("summon wind_charge " + at.x + " " + at.y + " " + at.z + " {Motion:[0.0,-1.0,0.0]}"); }
                case "splash" -> inEnd("summon splash_potion " + at.x + " " + (at.y + 6) + " " + at.z + " {Motion:[0.0,-1.0,0.0],Item:{id:splash_potion,components:{potion_contents:{custom_effects:[{id:instant_damage,amplifier:1},{id:poison,duration:200},{id:levitation,duration:200}]}}}}");
                case "cloud" -> inEnd("summon area_effect_cloud " + at.x + " " + at.y + " " + at.z + " {Radius:5f,WaitTime:0,potion_contents:{custom_effects:[{id:instant_health,amplifier:1},{id:speed,duration:200}]}}");
                default -> inEnd("summon lightning_bolt " + at.x + " " + at.y + " " + at.z);
            }
            dragon.setHealth(way.equals("cloud") ? 100 : dragon.getHealth());
            for (int i = 0; i < (way.equals("blast") || way.equals("mine") ? 0 : 12); i++) {
                for (var entity : entities()) if (entity != dragon) end.tickNonPassenger(entity);
            }
            say("odd " + phase + " " + way + " " + java.util.Arrays.toString(place).replace(" ", "") + " " + dragon.getHealth() + " " + at(dragon.getDeltaMovement()) + " effects " + dragon.getActiveEffects().size() + " fire " + dragon.getRemainingFireTicks());
            say("  parts " + boxes(dragon));
            for (var line : seen(0)) if (line.startsWith("hurt ender")) say("  " + line);
        }
        for (var entity : entities()) entity.discard();
        var dragon = loose(middle);
        for (int i = 0; i < 4; i++) { hold(dragon, middle, 0); step(); }
        for (var command : new String[] {"effect give @e[type=ender_dragon] speed 100", "effect give @e[type=ender_dragon] instant_health", "effect give @e[type=ender_dragon] wither 100", "data merge entity @e[type=ender_dragon,limit=1] {CustomName:'Jean'}",
                "data merge entity @e[type=ender_dragon,limit=1] {NoAI:1b}", "tp @e[type=ender_dragon] 0.5 160 0.5", "data merge entity @e[type=ender_dragon,limit=1] {DragonPhase:3}", "summon pig 0.5 160 0.5 {Tags:[r]}", "ride @e[type=pig,limit=1] mount @e[type=ender_dragon,limit=1]"}) {
            forget();
            inEnd(command);
            say("command " + command.replace(' ', '_') + " " + state(dragon) + " effects " + dragon.getActiveEffects().size() + " riders " + dragon.getPassengers().size());
            for (var line : seen(0)) if (!line.startsWith("game")) say("  " + line);
            var before = state(dragon);
            for (int i = 0; i < 3; i++) step();
            say("  later " + state(dragon) + " " + dragon.tickCount);
        }
        // Two more: who a dragon without a fight shows its bar to, and what killing it leaves.
        dragon.setNoAi(false);
        for (var part : parts(dragon)) { part.hurtServer(end, end.damageSources().playerAttack(player), 10000); break; }
        for (int i = 0; i < 900; i++) {
            step();
            for (var line : seen(0)) if (!line.startsWith("motion") && !line.startsWith("metadata P") && !line.startsWith("sound minecraft:entity.experience")) say("loose " + i + " " + phase(dragon) + " " + dragon.dragonDeathTime + " " + line);
            if (i % 50 == 0 || dragon.isRemoved()) say("loose " + i + " " + state(dragon) + " " + dragon.dragonDeathTime + " " + dragon.isRemoved() + " " + fight());
            if (dragon.isRemoved()) break;
        }
    }

    /** adopt <early|late|open>: dragons nobody ordered, before the fight has one of its own, while its own is missing or beside an open exit. */
    static void adopt(String[] args) throws Exception {
        boot("adopt", 42);
        join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        boolean open = args[0].equals("open"), early = open || args[0].equals("early");
        EnderDragon other = null;
        if (early) for (int i = 0; i < 20; i++) step();
        else { var own = arrive(); for (int i = 0; i < 30; i++) step(); own.discard(); }
        for (int i = 0; i < 2; i++) { other = loose(new Vec3(80.5 - 40 * i, 90 + 10 * i, 0.5)); other.setHealth(50 + 50 * i); }
        for (int tick = 0; tick < 1700; tick++) {
            watchTick(tick, false, PLAIN);
            if (open && tick == 5) end.setBlock(new BlockPos(5, 90, 5), net.minecraft.world.level.block.Blocks.END_PORTAL.defaultBlockState(), 2);
            if (open && tick == 150) return;
            if (tick % 100 == 0) for (var entity : entities()) if (entity instanceof EnderDragon dragon) say(tick + " there " + dragon.getUUID() + " " + dragon.getHealth() + " " + at(dragon.position()) + " " + phase(dragon) + " " + dragon.dragonDeathTime);
            if (tick == 1400) other.kill(end);
        }
    }

    /** hover: a summoned dragon that nobody drives: its boxes, its bites, its flight and how it takes a push. */
    static void hover(String[] args) throws Exception {
        boot("hover", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        arrive().discard();
        inEnd("kill @e[type=end_crystal]");
        for (int i = 0; i < 5; i++) step();
        var middle = new Vec3(0.5, 150, 0.5);
        spots[0] = new Vec3(0.5, 150, 30.5);
        for (int phase = 0; phase <= 10; phase++) {
            var dragon = loose(middle);
            for (int i = 0; i < 25; i++) { hold(dragon, middle, phase); step(); }
            hold(dragon, middle, phase);
            var pig = net.minecraft.world.entity.EntityTypes.PIG.create(end, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
            pig.setPos(new Vec3(7.2, 151, 0.5));
            end.addFreshEntity(pig);
            pig.tickCount = 100;
            end.tickNonPassenger(dragon);
            say("hover " + phase + " " + boxes(dragon) + " pig " + pig.getHealth());
            hold(dragon, middle, phase);
            parts(dragon)[2].hurtServer(end, end.damageSources().playerAttack(player), 1);
            say("  pushed " + at(dragon.getDeltaMovement()));
            for (var entity : entities()) entity.discard();
        }
        var dragon = loose(middle);
        reseed(dragon, 5);
        for (int i = 0; i < 400; i++) {
            if (i == 200) dragon.setDeltaMovement(0.5, 0.2, 0);
            say(i + " " + state(dragon));
            step();
        }
    }

    /** What becomes of the damage taken on the perch when the dragon goes into each phase. */
    static void tally(String[] args) throws Exception {
        boot("tally", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        arrive().discard();
        inEnd("kill @e[type=end_crystal]");
        for (int i = 0; i < 5; i++) step();
        spots[0] = new Vec3(60.5, 150, 0.5);
        for (int first : new int[] {0, 6}) for (int phase = 0; phase <= 10; phase++) {
            var dragon = loose(new Vec3(0.5, 150, 0.5));
            for (int i = 0; i < 12; i++) { hold(dragon, new Vec3(0.5, 150, 0.5), first); step(); }
            parts(dragon)[2].hurtServer(end, end.damageSources().playerAttack(player), 40);
            var before = save(dragon);
            enter(dragon, 10);
            enter(dragon, phase);
            step();
            var after = save(dragon);
            say("tally " + first + " " + phase + " " + before.get("sitting_damage_received") + " " + after.get("sitting_damage_received") + " " + after.get("DragonPhase"));
            dragon.discard();
        }
        var dragon = loose(new Vec3(0.5, 150, 0.5));
        for (float amount : new float[] {100, 101, 10, 190}) {
            for (int i = 0; i < 12; i++) { hold(dragon, new Vec3(0.5, 150, 0.5), 6); step(); }
            parts(dragon)[2].hurtServer(end, end.damageSources().playerAttack(player), amount);
            say("blow " + amount + " " + save(dragon).get("sitting_damage_received") + " " + phase(dragon) + " " + dragon.getHealth());
        }
    }

    /** Whether blocks and crystals can be put down inside its body, and inside the box round all of it. */
    static void build(String[] args) throws Exception {
        boot("build", 42);
        var player = join(0, GameType.SURVIVAL, new Vec3(100.5, 49, 0.5));
        arrive().discard();
        inEnd("kill @e[type=end_crystal]");
        for (int i = 0; i < 5; i++) step();
        inEnd("fill -12 149 -12 12 149 12 obsidian");
        spots[0] = new Vec3(0.5, 150, 11.5);
        for (int phase : new int[] {6, 0}) {
            var dragon = loose(new Vec3(0.5, 150, 0.5));
            for (int i = 0; i < 25; i++) { hold(dragon, new Vec3(0.5, 150, 0.5), phase); step(); }
            hold(dragon, new Vec3(0.5, 150, 0.5), phase);
            say("boxes " + boxes(dragon));
            for (var thing : new String[] {"stone", "end_crystal"}) for (int z = -9; z <= 9; z++) {
                var item = BuiltInRegistries.ITEM.getValue(net.minecraft.resources.Identifier.parse(thing));
                use(player, new net.minecraft.world.item.ItemStack(item, 1), new BlockPos(0, 149, z), net.minecraft.core.Direction.UP);
                inEnd("fill -12 150 -12 12 160 12 air");
                for (var entity : entities()) if (entity instanceof EndCrystal) entity.discard();
            }
            dragon.discard();
        }
    }

    static Entity thing(String kind, Vec3 where) {
        inEnd("summon " + kind + " " + where.x + " " + where.y + " " + where.z + " {NoAI:1b,PickupDelay:9999}");
        Entity newest = null;
        for (var entity : entities()) if (newest == null || entity.getId() > newest.getId()) newest = entity;
        return newest;
    }

    /** The first podium at the build limit, before and after the dragon dies. */
    static void ceiling(String[] args) throws Exception {
        boot("ceiling", 42);
        end.getChunk(0, 0);
        inEnd("setblock 0 255 0 stone");
        join(0, GameType.CREATIVE, new Vec3(100.5, 49, 0.5));
        arrive();
        say("first " + fight());
        inEnd("kill @e[type=ender_dragon]");
        for (int i = 0; i < 40; i++) step();
        say("won " + fight());
    }

    /** Mounted shooters, a passenger in the shot's path and a return after flying clear. */
    static void mounted(String[] args) throws Exception {
        boot("mounted", 42);
        var player = join(0, GameType.CREATIVE, new Vec3(100.5, 49, 0.5));
        arrive();
        var centre = new Vec3(0.5, 180, 0.5);
        spots[0] = centre.add(12, 0, 0);
        step();
        for (var hull : new String[]{"oak_boat", "minecart"}) {
            for (var shot : new String[]{"small_fireball", "fireball", "wither_skull"}) {
                var kind = switch (shot) { case "small_fireball" -> "blaze"; case "fireball" -> "ghast"; default -> "wither"; };
                for (var test : new String[]{"own", "passenger", "other", "below", "deflected", "fresh", "side"}) {
                    boolean deflect = test.equals("deflected") || test.equals("fresh") || test.equals("side");
                    boolean other = test.equals("other") || test.equals("below");
                    if (deflect && !shot.equals("fireball") || test.equals("passenger") && hull.equals("minecart")) continue;
                    var vehicle = thing(hull, centre);
                    var owner = thing(kind, centre.add(9, 0, 0));
                    Entity shooter = deflect ? player : owner;
                    if (!other) {
                        if (!shooter.startRiding(vehicle, true, true)) throw new AssertionError(kind);
                        shooter.setPos(centre.add(0, 0.4, 0));
                    }
                    Entity pig = null;
                    if (other || test.equals("passenger")) {
                        pig = thing("pig", centre.add(0, 0.6, 0));
                        if (!pig.startRiding(vehicle, true, true)) throw new AssertionError("pig");
                        pig.setPos(centre.add(0, 0.6, 0));
                    }
                    boolean below = test.equals("below");
                    var ball = (net.minecraft.world.entity.projectile.Projectile) thing(shot, centre.add(0, below ? -2 : 2, 0));
                    ball.setOwner(owner);
                    if (deflect) {
                        if (!test.equals("fresh")) {
                            ball.setPos(centre.add(test.equals("side") ? 0.41 : 0, 6.5, 0));
                            ball.setDeltaMovement(0, -4, 0);
                            end.tickNonPassenger(ball);
                        }
                        if (ball.isRemoved()) throw new AssertionError("lost incoming shot");
                        boolean clear = save(ball).getBooleanOr("LeftOwner", false);
                        player.setXRot(90);
                        player.attack(ball);
                        if (ball.getOwner() != player) throw new AssertionError("deflection");
                        say("deflect " + hull + " " + test + " " + clear + " " + save(ball).getBooleanOr("LeftOwner", false));
                    }
                    ball.setDeltaMovement(0, below ? 5 : -5, 0);
                    end.tickNonPassenger(ball);
                    say("mounted " + hull + " " + shot + " " + test + " " + ball.isRemoved() + " " + ball.getY());
                    if (!ball.isRemoved()) {
                        end.tickNonPassenger(ball);
                        ball.setDeltaMovement(0, 12, 0);
                        end.tickNonPassenger(ball);
                        say("return " + hull + " " + shot + " " + test + " " + ball.isRemoved() + " " + ball.getY());
                    }
                    player.stopRiding();
                    player.setPos(spots[0]);
                    if (pig != null) pig.discard();
                    owner.discard();
                    vehicle.discard();
                    ball.discard();
                }
            }
        }
    }

    static void forceRiderChunk(int x) throws Exception {
        end.setChunkForced(x, 0, true);
        end.getChunk(x, 0);
        for (int i = 0; i < 3000; i++) {
            step();
            if (end.isPositionTickingWithEntitiesLoaded(x)) return;
        }
        throw new AssertionError("chunk not ready " + x);
    }

    static Entity riderEntity(String kind, String tag, String pos, String data) {
        var before = entities();
        inEnd("summon " + kind + " " + pos + " {Tags:[\"" + tag + "\"]," + data + "}");
        return entities().stream().filter(e -> EntityType.getKey(e.getType()).getPath().equals(kind))
            .filter(e -> !before.contains(e)).findFirst().orElseThrow();
    }

    static EnderDragon riderDragon(String tag, String pos, String data) {
        var entity = riderEntity("ender_dragon", tag, pos, data);
        if (entity instanceof EnderDragon dragon) return dragon;
        throw new AssertionError("missing dragon " + tag);
    }

    static long items() {
        return entities().stream().filter(e -> e instanceof net.minecraft.world.entity.item.ItemEntity).count();
    }

    /** A new viewer pairs the old riders and the returned body together. */
    static void rider_trip(String[] args) throws Exception {
        boot("rider-trip", 42);
        var player = join(0, GameType.CREATIVE, new Vec3(100.5, 49, 0.5));
        arrive();
        forceRiderChunk(0);
        overworld.setChunkForced(0, 0, true);
        overworld.getChunk(0, 0);
        for (int i = 0; i < 3000 && !overworld.isPositionTickingWithEntitiesLoaded(0); i++) {
            step();
            for (int j = 0; j < 256 && overworld.getChunkSource().pollTask(); j++) {}
        }
        if (!overworld.isPositionTickingWithEntitiesLoaded(0)) throw new AssertionError("overworld not ready");
        var original = riderDragon("trip", "0.5 180 0.5", "NoAI:1b");
        var head = parts(original)[0];
        var pig = riderEntity("pig", "aboard", "0.5 180 0.5", "NoAI:1b");
        if (!player.startRiding(head, true, true) || !pig.startRiding(head, true, true))
            throw new AssertionError("mount");
        inEnd("execute as @e[tag=trip] in minecraft:overworld run tp @s 0.5 180 0.5");
        for (int i = 0; i < 10; i++) step();
        EnderDragon away = null;
        for (var e : overworld.getAllEntities()) if (e instanceof EnderDragon dragon) away = dragon;
        if (away == null) throw new AssertionError("outbound " + original.getRemovalReason() + " " + overworld.isPositionTickingWithEntitiesLoaded(0));
        command("execute as @e[tag=trip] in minecraft:the_end run tp @s 0.5 180 0.5");
        for (int i = 0; i < 10; i++) step();
        EnderDragon back = null;
        for (var e : entities()) if (e instanceof EnderDragon dragon && save(e).toString().contains("trip")) back = dragon;
        if (back == null) throw new AssertionError("return");
        for (var dragon : List.of(original, away, back)) {
            say("ids " + dragon.getId() + " " + java.util.Arrays.stream(parts(dragon)).map(Entity::getId).toList());
        }
        say("old " + (player.getVehicle() == head) + " " + (pig.getVehicle() == head));
        join(1, GameType.CREATIVE, pig.position().add(3, 0, 0));
        for (int i = 0; i < 60; i++) step();
        for (int i = 0; i < 4; i++) {
            inEnd("tag @e[tag=aboard] remove matches");
            inEnd("execute as @e[tag=aboard] if predicate {type:entity_properties,entity:this,predicate:{vehicle:{periodic_tick:2}}} run tag @s add matches");
            say("period " + head.tickCount + " " + save(pig).toString().contains("matches"));
            step();
        }
        for (String phase : List.of("pair", "player", "pig")) {
            if (phase.equals("player")) player.stopRiding();
            if (phase.equals("pig")) pig.stopRiding();
            for (int i = 0; i < 10; i++) step();
            for (var packet : recorders.get(1).packets) {
                if (packet instanceof ClientboundAddEntityPacket add) {
                    if (add.getId() == back.getId()) say(phase + " dragon");
                    if (add.getId() == player.getId()) say(phase + " player");
                    if (add.getId() == pig.getId()) say(phase + " pig");
                }
                if (packet instanceof ClientboundSetPassengersPacket seats) {
                    var names = new ArrayList<String>();
                    for (int id : seats.getPassengers())
                        names.add(id == player.getId() ? "player" : id == pig.getId() ? "pig" : "?");
                    say(phase + " seats " + seats.getVehicle() + " " + names);
                }
            }
            say(phase + " mounted " + player.isPassenger() + " " + pig.isPassenger());
            forget();
        }
    }

    /** Riders on a body part through the full death animation and a chunk unload. */
    static void riders(String[] args) throws Exception {
        boot("riders", 42);
        var player = join(0, GameType.CREATIVE, new Vec3(100.5, 49, 0.5));
        arrive();
        forceRiderChunk(0);
        var body = riderDragon("dying", "0.5 180 0.5", "Health:0f");
        var head = parts(body)[0];
        var pig = riderEntity("pig", "killed", "0.5 180 0.5", "NoAI:1b");
        var hurt = riderEntity("pig", "hurt", "0.5 180 0.5", "NoAI:1b");
        var zombie = riderEntity("zombie", "far", "0.5 180 0.5", "PersistenceRequired:0b");
        if (!player.startRiding(head, true, true) || !pig.startRiding(head, true, true)
            || !hurt.startRiding(head, true, true) || !zombie.startRiding(head, true, true))
            throw new AssertionError("mount");
        for (int i = 0; i < 210; i++) step();
        say("death " + body.getRemovalReason() + " " + (player.getVehicle() == head) + " " + (pig.getVehicle() == head));
        join(1, GameType.CREATIVE, pig.position().add(3, 0, 0));
        for (int i = 0; i < 60; i++) step();
        for (var packet : recorders.get(1).packets) {
            if (packet instanceof ClientboundAddEntityPacket add && add.getId() == pig.getId()) say("spawn pig");
            if (packet instanceof ClientboundSetPassengersPacket seats && seats.getVehicle() == head.getId()) {
                var names = new ArrayList<String>();
                for (int id : seats.getPassengers()) names.add(id == player.getId() ? "player"
                    : id == pig.getId() ? "pig" : id == hurt.getId() ? "hurt" : id == zombie.getId() ? "zombie" : "?");
                say("seats " + names);
            }
        }
        player.stopRiding();
        say("dismount " + player.isPassenger());

        var before = pig.position();
        int age = pig.tickCount;
        pig.setRemainingFireTicks(80);
        pig.setDeltaMovement(1, 1, 1);
        for (int i = 0; i < 45; i++) step();
        say("ticks " + (pig.tickCount - age) + " " + before.equals(pig.position()) + " " + pig.getRemainingFireTicks());
        for (var victim : List.of(pig, hurt)) {
            long drops = items();
            inEnd(victim == pig ? "kill @e[tag=killed]" : "damage @n[tag=hurt] 100 minecraft:generic");
            for (int i = 0; i < 45; i++) step();
            say((victim == pig ? "kill" : "damage") + " " + ((LivingEntity) victim).getHealth() + " "
                + victim.isRemoved() + " " + (victim.getVehicle() == head) + " " + (items() > drops));
        }
        spots[0] = spots[1] = new Vec3(200, 180, 0);
        for (int i = 0; i < 60; i++) step();
        say("far " + zombie.isRemoved() + " " + (zombie.getVehicle() == head));
        end.setChunkForced(0, 0, false);

        forceRiderChunk(64);
        body = riderDragon("unloaded", "1032 180 8", "NoAI:1b");
        head = parts(body)[0];
        pig = riderEntity("pig", "unloaded_pig", "1032 180 8", "NoAI:1b");
        if (!pig.startRiding(head, true, true)) throw new AssertionError("mount");
        for (int i = 0; i < 10; i++) step();
        end.getChunkSource().save(true);
        end.setChunkForced(64, 0, false);
        for (int i = 0; i < 3000 && !body.isRemoved(); i++) step();
        if (!body.isRemoved()) throw new AssertionError("dragon still loaded");
        for (int i = 0; i < 100; i++) step();
        say("unload " + body.getRemovalReason() + " " + pig.getRemovalReason() + " " + (pig.getVehicle() == head));
        forceRiderChunk(64);
        for (int i = 0; i < 3000 && end.getEntity(body.getUUID()) == null; i++) step();
        say("reload " + (end.getEntity(body.getUUID()) != null) + " " + (end.getEntity(pig.getUUID()) == pig) + " " + (pig.getVehicle() == head));
        end.setChunkForced(64, 0, false);
        for (var joined : players) server.getPlayerList().remove(joined);
        players.clear();
        for (int i = 0; i < 700; i++) step();
        say("empty " + (server.getLevel(Level.END) == end) + " " + (pig.getVehicle() == head)
            + " " + hurt.isRemoved() + " " + zombie.isRemoved());
    }

    /** impacts: one tick straight down at a solid object, then loose dragons dying beside the first fight. */
    static void impacts(String[] args) throws Exception {
        boot("impacts", 42);
        join(0, GameType.CREATIVE, new Vec3(100.5, 49, 0.5));
        arrive();
        var centre = new Vec3(0.5, 180, 0.5);
        spots[0] = centre.add(16, 0, 0);
        step();
        var owner = thing("pig", centre.add(12, 0, 0));
        for (var shot : "small_fireball fireball wither_skull".split(" ")) {
            for (var kind : "end_crystal oak_boat minecart tnt_minecart falling_block tnt".split(" ")) {
                var target = thing(kind, centre);
                var ball = (net.minecraft.world.entity.projectile.Projectile) thing(shot, centre.add(0, 3, 0));
                ball.setOwner(owner);
                ball.setDeltaMovement(0, -4, 0);
                forget();
                end.tickNonPassenger(ball);
                var blasts = seen(0).stream().filter(line -> line.startsWith("blast ")).count();
                say("impact " + shot + " " + kind + " " + ball.isRemoved() + " " + ball.getY() + " "
                    + target.isRemoved() + " " + (target instanceof net.minecraft.world.entity.vehicle.VehicleEntity v ? v.getDamage() : 0) + " " + blasts);
                target.discard();
                ball.discard();
            }
        }
        for (int start : new int[] {0, 198, 200, 204, 250}) {
            inEnd("summon ender_dragon 0.5 180 0.5 {Health:0f,DragonDeathTime:" + start + "}");
            var loose = (EnderDragon) entities().getLast();
            int ticks = 0, xp = 0;
            while (!loose.isRemoved() && ticks < 210) {
                step();
                ticks++;
                for (var entity : entities()) if (entity instanceof net.minecraft.world.entity.ExperienceOrb orb) {
                    xp += orb.getValue() * save(orb).getIntOr("Count", 1);
                    orb.discard();
                }
            }
            say("death " + start + " " + ticks + " " + xp);
        }
    }

    /** One fireball straight down onto the floor at 0.5 0.5, and where its cloud comes up. */
    static void drop(String name, net.minecraft.world.entity.LivingEntity owner, Vec3 from) throws Exception {
        var ball = new net.minecraft.world.entity.projectile.hurtingprojectile.DragonFireball(end, owner, new Vec3(0, -1, 0));
        ball.setPos(from);
        end.addFreshEntity(ball);
        for (int i = 0; i < 40 && !ball.isRemoved(); i++) step();
        var text = new StringBuilder("ball " + name + " gone " + ball.isRemoved() + " at " + at(ball.position()));
        for (var entity : entities()) if (entity instanceof net.minecraft.world.entity.AreaEffectCloud) { text.append(" cloud ").append(at(entity.position())); entity.discard(); }
        for (var line : seen(0)) if (line.startsWith("event 2006")) text.append(" ").append(line);
        say(text.toString());
        ball.discard();
    }

    /** balls: where a dragon's fireball bursts and its breath gathers, near and on top of all sorts of things. */
    static void balls(String[] args) throws Exception {
        boot("balls", 42);
        var player = join(0, GameType.CREATIVE, new Vec3(100.5, 49, 0.5));
        arrive().discard();
        inEnd("kill @e[type=end_crystal]");
        for (int i = 0; i < 5; i++) step();
        inEnd("fill -12 149 -12 12 149 12 obsidian");
        spots[0] = new Vec3(0.5, 150, 40.5);
        for (int i = 0; i < 3; i++) step();
        var above = new Vec3(0.5, 154, 0.5);
        forget();
        var far = thing("pig", new Vec3(10.5, 150, 10.5));
        var nobody = (net.minecraft.world.entity.LivingEntity) far;
        drop("alone", nobody, above);
        for (var kind : new String[] {"pig", "armor_stand", "ender_dragon", "end_crystal"}) for (double[] d : new double[][] {{1, 0, 0}, {2, 0, 0}, {3, 0, 0}, {3.6, 0, 0}, {4, 0, 0}, {4.4, 0, 0}, {5, 0, 0}, {3, 0, 3}, {2.7, 0, 2.7}, {2, 1.5, 0}, {2, 2.4, 0}, {2, 3, 0}, {2, 3.8, 0}, {2, 5, 0}}) {
            var one = thing(kind.equals("boat") ? "oak_boat" : kind, new Vec3(0.5 + d[0], 150 + d[1], 0.5 + d[2]));
            one.setNoGravity(true);
            for (int i = 0; i < 1; i++) step();
            drop(kind + " " + d[0] + " " + d[1] + " " + d[2], nobody, above);
            one.discard();
        }
        for (double[] d : new double[][] {{2, 3}, {3, 2}, {-2, 2}, {2, -2}, {1.5, 1}}) {
            var a = thing("pig", new Vec3(0.5 + d[0], 150, 0.5));
            var b = thing("pig", new Vec3(0.5, 150, 0.5 + d[1]));
            step();
            drop("two " + d[0] + " " + d[1], nobody, above);
            a.discard();
            b.discard();
        }
        for (var kind : "pig armor_stand ender_dragon oak_boat oak_chest_boat minecart tnt_minecart falling_block tnt end_crystal interaction block_display experience_orb arrow snowball".split(" ")) {
            // A crystal lights a fire, which would eat the next boat.
            inEnd("fill -12 150 -12 12 155 12 air");
            var one = thing(kind, new Vec3(0.2, 150, 0.4));
            one.setNoGravity(true);
            step();
            drop("on " + kind, nobody, above.add(0, 6, 0));
            say("  health " + (one instanceof net.minecraft.world.entity.LivingEntity l ? l.getHealth() : one instanceof net.minecraft.world.entity.vehicle.VehicleEntity v ? v.getDamage() : 0) + " " + one.isRemoved());
            one.discard();
        }
        var owner = loose(new Vec3(0.5, 150, 0.5));
        step();
        drop("own", owner, above.add(0, 14, 0));
        owner.discard();
        spots[0] = new Vec3(2.5, 150, 0.5);
        for (var mode : new GameType[] {GameType.CREATIVE, GameType.SPECTATOR, GameType.SURVIVAL}) {
            player.setGameMode(mode);
            step();
            drop("player " + mode.getName(), nobody, above);
        }
        var ball = new net.minecraft.world.entity.projectile.hurtingprojectile.DragonFireball(end, nobody, new Vec3(0, 0, 0));
        ball.setPos(0.5, 152, 0.5);
        end.addFreshEntity(ball);
        step();
        say("pick " + ball.isPickable() + " " + ball.hurtServer(end, end.damageSources().playerAttack(player), 5) + " " + at(ball.getDeltaMovement()));
    }
}
