import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.Set;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.*;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.util.ProblemReporter;
import net.minecraft.world.Difficulty;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.levelgen.LegacyRandomSource;
import net.minecraft.world.level.levelgen.structure.BoundingBox;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.phys.BlockHitResult;
import net.minecraft.world.phys.Vec3;

/**
 * Runs the scripted plots in a file beside this one on whole vanilla ticks and records
 * what two or more players see, the saved block entity and the mobs and items
 * that appear. The world's random source is reseeded before every tick. Set
 * PROBE_SALT to a number for other rolls than the usual ones.
 */
public final class TrialProbe {
    /** The block under test, at 8 160 8 unless the case names another place. */
    static BlockPos SITE = new BlockPos(8, 160, 8);
    static final int REACH = 3;
    /** What `chart` watches, and every block in it at the end of the last tick. */
    static final BoundingBox CHART = new BoundingBox(-16, 144, -16, 32, 172, 32);
    /** Moves the chart east, for plots at the edge of the ticking chunks. */
    static int chartX;
    static final int[] chart = new int[CHART.getXSpan() * CHART.getYSpan() * CHART.getZSpan()];
    static final List<ServerPlayer> players = new ArrayList<>();
    static final List<Recorder> recorders = new ArrayList<>();
    static final Map<UUID, String> names = new HashMap<>();
    static final Set<UUID> seen = new HashSet<>(), gone = new HashSet<>();
    static final Map<Integer, String> shown = new HashMap<>();
    static PrintWriter out;
    static final Map<UUID, String> owners = new HashMap<>();
    static int mobs;
    static int drawn;
    static final long SALT = Long.parseLong(System.getenv().getOrDefault("PROBE_SALT", "0"));
    static boolean noted, tracking, minding, seeded, charting, loose, lean, tied, hearing, listening, routing;
    static LegacyRandomSource random;
    static int beat;
    /** What was last written for each mob and player, so only changes are. */
    static final Map<String, String> told = new HashMap<>();
    static List<String> thoughts = List.of();
    /** The route each mob was on at the end of the last tick. */
    static final Map<UUID, net.minecraft.world.level.pathfinder.Path> routes = new HashMap<>();
    static net.minecraft.world.level.chunk.LevelChunk watched;
    static final List<String> used = new ArrayList<>();
    /** Players fall while they tick, so they return to their spots before each world tick. */
    static final Vec3[] spots = new Vec3[4];
    /** Players whose mounts move on the server, from the keys they hold. */
    static final Set<Integer> pilots = new HashSet<>();
    static final boolean[] seated = new boolean[4];

    /** Runs a task at a chosen place in the block entity phase. */
    record Beat(BlockPos pos, Runnable task) implements net.minecraft.world.level.block.entity.TickingBlockEntity {
        static final Set<Beat> LIVE = new HashSet<>();
        @Override public void tick() { task.run(); }
        @Override public boolean isRemoved() { return !LIVE.contains(this); }
        @Override public BlockPos getPos() { return pos; }
        @Override public String getType() { return "probe"; }
        static Beat add(ServerLevel world, Runnable task) {
            var beat = new Beat(SITE, task);
            LIVE.add(beat);
            world.addBlockEntityTicker(beat);
            return beat;
        }
    }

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
            run(args);
        } catch (Throwable failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static void run(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("trials");
        var packs = ServerPacksSource.createPackRepository(storage);
        var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
        var initialise = GameTestServer.class.getDeclaredMethod("initServer");
        initialise.setAccessible(true);
        // The replay's world has seed 42, which named loot sequences and ominous items draw from.
        var seed = net.minecraft.world.level.levelgen.WorldOptions.class.getDeclaredField("seed");
        seed.setAccessible(true);
        seed.setLong(server.getWorldGenSettings().options(), 42);
        initialise.invoke(server);
        var world = server.overworld();
        server.setDifficulty(Difficulty.NORMAL, true);
        var rules = world.getGameRules();
        rules.set(GameRules.RANDOM_TICK_SPEED, 0, server);
        rules.set(GameRules.ADVANCE_WEATHER, false, server);
        rules.set(GameRules.ADVANCE_TIME, false, server);
        command(server, "time set 6000");
        // The plots fit in a small view, and four full ones dominate the tick.
        server.getPlayerList().setViewDistance(3);
        server.getPlayerList().setSimulationDistance(3);
        load(world);
        for (int i = 0; i < 4; i++) {
            var profile = new GameProfile(new UUID(0, i + 1), "P" + i);
            recorders.add(null);
            players.add(null);
            names.put(profile.id(), "P" + i);
            connect(world, i, profile, Optional.empty());
            spots[i] = players.get(i).position();
        }
        var field = Level.class.getDeclaredField("random");
        field.setAccessible(true);
        random = new LegacyRandomSource(0);
        field.set(world, random);
        for (int i = 0; i < 100; i++) step(world);
        for (var arg : args) {
            var source = Path.of(arg);
            script(world, random, source, source.getFileName().toString());
        }
    }

    /** Lets a player in, as the saved file left them or up out of the way. */
    static void connect(ServerLevel world, int index, GameProfile profile, Optional<CompoundTag> saved) {
        var server = world.getServer();
        var recorder = new Recorder();
        var player = new ServerPlayer(server, world, profile, ClientInformation.createDefault()) {
            @Override public boolean isClientAuthoritative() { return !pilots.contains(index); }
        };
        player.setPos(8.5, 300, 8.5);
        saved.ifPresent(data -> player.load(net.minecraft.world.level.storage.TagValueInput.create(
            ProblemReporter.DISCARDING, world.registryAccess(), data)));
        server.getPlayerList().placeNewPlayer(recorder, player, CommonListenerCookie.createInitial(profile, false));
        if (saved.isEmpty()) player.setGameMode(GameType.SPECTATOR);
        saved.ifPresent(data -> player.loadAndSpawnParentVehicle(net.minecraft.world.level.storage.TagValueInput.create(
            ProblemReporter.DISCARDING, world.registryAccess(), data)));
        player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        players.set(index, player);
        recorders.set(index, recorder);
    }

    static void script(ServerLevel world, LegacyRandomSource random, Path source, String target) throws Exception {
        out = new PrintWriter(target);
        out.println("seed " + world.getSeed());
        List<String[]> actions = new ArrayList<>();
        String[] head = null;
        List<String> each = List.of(""), next = null;
        var script = new ArrayList<>(Files.readAllLines(source));
        script.add("case end 0");
        for (var line : script) {
            line = line.strip();
            if (line.isEmpty() || line.startsWith("#")) continue;
            if (line.startsWith("case ") || line.startsWith("each ")) {
                for (var word : each) {
                    var filled = new ArrayList<String[]>();
                    for (var action : actions) filled.add(java.util.Arrays.stream(action).map(part -> part.replace("%", word)).toArray(String[]::new));
                    if (head != null) play(world, random, String.join(" ", head).replace("%", word).split(" "), filled);
                }
                actions = new ArrayList<>();
                head = null;
                each = List.of("");
                if (line.startsWith("case ")) head = line.split(" ");
                else next = List.of(line.substring(5).split(" "));
                if (head != null && next != null) { each = next; next = null; }
            } else actions.add(line.split(" ", 3));
        }
        out.close();
    }

    static void command(MinecraftServer server, String text) {
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(), text);
    }

    static void load(ServerLevel world) throws Exception {
        var server = world.getServer();
        var chunks = new ArrayList<ChunkPos>();
        for (int x = -REACH; x <= REACH; x++) for (int z = -REACH; z <= REACH; z++) {
            world.setChunkForced(x, z, true);
            chunks.add(new ChunkPos(x, z));
        }
        long deadline = System.nanoTime() + 90_000_000_000L;
        while (!chunks.stream().allMatch(world::areEntitiesActuallyLoadedAndTicking)) {
            pump(world);
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Fixture chunks never started ticking");
        }
    }

    // Queued tasks only run once the server's own tick counter has moved on.
    static void pump(ServerLevel world) throws Exception {
        var server = world.getServer();
        var clock = MinecraftServer.class.getDeclaredField("tickCount");
        clock.setAccessible(true);
        clock.setInt(server, clock.getInt(server) + 1);
        var poll = MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        for (int i = 0; i < 256 && (boolean) poll.invoke(server); i++) {}
        for (int i = 0; i < 256 && world.getChunkSource().pollTask(); i++) {}
    }

    static void step(ServerLevel world) throws Exception {
        pump(world);
        for (int i = 0; i < players.size(); i++) {
            // A passenger goes where its mount does and stays where it gets off.
            boolean rides = players.get(i).isPassenger();
            if (seated[i] && !rides) spots[i] = players.get(i).position();
            seated[i] = rides;
            if (rides) continue;
            players.get(i).setPos(spots[i]);
            players.get(i).setDeltaMovement(Vec3.ZERO);
            players.get(i).resetFallDistance();
            if (!players.get(i).isDeadOrDying()) players.get(i).setHealth(20);
        }
        // A whole tick's draws then follow from its number alone.
        if (seeded) random.setSeed(beat * 104729L + 31 + SALT);
        world.tick(() -> true);
        for (var player : players) {
            player.connection.chunkSender.sendNextChunks(player);
            player.connection.chunkSender.onChunkBatchReceivedByClient(64);
            player.doTick();
            // A driver's last reported step must not carry on into later dismounts.
            if (tied) player.connection.handleClientTickEnd(ServerboundClientTickEndPacket.INSTANCE);
        }
    }

    static List<Entity> entities(ServerLevel world) {
        var found = new ArrayList<Entity>();
        for (var entity : world.getAllEntities()) if (!(entity instanceof Player)) found.add(entity);
        found.sort(java.util.Comparator.comparingInt(Entity::getId));
        return found;
    }

    static CompoundTag save(Entity entity) {
        var saved = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, entity.level().registryAccess());
        entity.saveWithoutId(saved);
        return saved.buildResult();
    }

    static String label(String text) {
        for (var entry : names.entrySet()) {
            var words = net.minecraft.core.UUIDUtil.uuidToIntArray(entry.getKey());
            text = text.replace("[I;" + words[0] + "," + words[1] + "," + words[2] + "," + words[3] + "]",
                "\"" + entry.getValue() + "\"");
        }
        return text.replace(" ", "\\s");
    }

    /** Clears what a charted plot left in any loaded chunk, water included. */
    static void sweep(ServerLevel world) {
        var reach = new BoundingBox(-96, -48, -96, 111, 303, 111);
        world.getBlockTicks().clearArea(reach);
        world.getFluidTicks().clearArea(reach);
        for (int x = -6; x < 7; x++) for (int z = -6; z < 7; z++) {
            var chunk = world.getChunkSource().getChunkNow(x, z);
            if (chunk == null) continue;
            for (int y = -48; y < 304; y += 16) {
                if (chunk.getSection(chunk.getSectionIndex(y)).hasOnlyAir()) continue;
                for (var pos : BlockPos.betweenClosed(x * 16, y, z * 16, x * 16 + 15, y + 15, z * 16 + 15)) {
                    if (!world.getBlockState(pos).isAir())
                        world.setBlock(pos, Blocks.AIR.defaultBlockState(), Block.UPDATE_SKIP_ALL_SIDEEFFECTS | Block.UPDATE_CLIENTS);
                }
            }
        }
    }

    static void play(ServerLevel world, LegacyRandomSource random, String[] head, List<String[]> actions) throws Exception {
        var server = world.getServer();
        out.flush();
        int ticks = Integer.parseInt(head[2]);
        world.removeBlock(SITE, false);
        SITE = head.length < 6 ? new BlockPos(8, 160, 8)
            : new BlockPos(Integer.parseInt(head[3]), Integer.parseInt(head[4]), Integer.parseInt(head[5]));
        for (var entity : entities(world)) entity.discard();
        if (charting) sweep(world);
        for (var pos : BlockPos.betweenClosed(-16, 159, -16, 32, 172, 32)) {
            var state = pos.getY() == 159 ? Blocks.STONE : Blocks.AIR;
            if (world.isLoaded(pos) && !world.getBlockState(pos).is(state))
                world.setBlock(pos, state.defaultBlockState(), Block.UPDATE_SKIP_ALL_SIDEEFFECTS | Block.UPDATE_CLIENTS);
        }
        for (int i = 0; i < players.size(); i++) {
            var player = players.get(i);
            if (player.isRemoved() || player.isDeadOrDying()) {
                player = respawn(server, i);
            }
            player.setGameMode(GameType.SPECTATOR);
            player.removeAllEffects();
            player.getInventory().clearContent();
            spots[i] = new Vec3(8.5, 300, 8.5);
            player.setPos(8.5, 300, 8.5);
            player.setHealth(20);
        }
        server.setDifficulty(Difficulty.NORMAL, true);
        command(server, "random reset *");
        // case <name> <ticks> <game time> starts at that time, for what only a few ticks bring about.
        if (head.length == 4) server.getWorldData().overworldData().setGameTime(Long.parseLong(head[3]) - 20);
        // Every plot starts on the same beat of the twenty tick scan.
        do {
            step(world);
            // Slimes that were dying split after the last plot was cleared.
            for (var entity : entities(world)) entity.discard();
        } while (world.getGameTime() % 20 != 0);
        for (var recorder : recorders) recorder.packets.clear();
        tracking = minding = seeded = charting = loose = lean = tied = hearing = routing = false;
        pilots.clear();
        told.clear();
        thoughts = List.of();
        watched = null;
        int[] now = {0};
        // Reseed just before the block under test takes its turn and draw
        // once straight after it, so nothing else in the tick matters.
        Beat.LIVE.clear();
        step(world);
        var dead = new ArrayList<String>();
        Beat.add(world, () -> {
            lost(world, dead::add);
            if (!seeded && !loose) random.setSeed(now[0] * 104729L + 31 + SALT);
        });
        Beat sampler = null;
        names.keySet().removeIf(id -> id.getMostSignificantBits() != 0);
        seen.clear();
        gone.clear();
        mobs = 0;
        out.println("case " + head[1] + " " + world.getGameTime());
        String last = "", state = "";
        for (int tick = 0; tick <= ticks; tick++) {
            now[0] = beat = tick;
            boolean acted = false;
            for (var action : actions) {
                if (!due(action[0], tick)) continue;
                act(world, action[1], action.length > 2 ? action[2] : "");
                acted = true;
            }
            if (acted) {
                Beat.LIVE.remove(sampler);
                sampler = Beat.add(world, () -> drawn = random.nextInt());
            }
            if (tick == 0) {
                for (var recorder : recorders) recorder.packets.clear();
            }
            // A slime killed by a falling item would split into mobs the trial never made.
            if (!tracking) for (var entity : entities(world)) {
                if (!(entity instanceof Mob mob) || !mob.isDeadOrDying()) continue;
                if (mob instanceof net.minecraft.world.entity.monster.cubemob.AbstractCubeMob cube) cube.setSize(1, false);
                mob.discard();
            }
            step(world);
            var lines = new ArrayList<>(used);
            used.clear();
            if (tracking) for (var entity : entities(world)) track(entity, lines);
            if (minding) mind(world, lines);
            if (routing) route(world, lines);
            if (!tracking) for (var entity : entities(world)) {
                if (entity.distanceToSqr(Vec3.atCenterOf(SITE)) > 144 || !seen.add(entity.getUUID())) continue;
                if (entity instanceof Mob mob) {
                    names.put(mob.getUUID(), "M" + mobs++);
                    mob.setNoAi(true);
                    var data = save(mob);
                    lines.add("mob " + EntityType.getKey(mob.getType()) + " " + mob.getX() + " " + mob.getY() + " " + mob.getZ()
                        + " " + mob.getYRot() + " " + label(data.getCompoundOrEmpty("equipment").toString())
                        + " " + label(data.getCompoundOrEmpty("drop_chances").toString())
                        + " " + mob.getHealth() + " " + mob.isPersistenceRequired());
                } else if (entity instanceof ItemEntity item) {
                    var v = item.getDeltaMovement();
                    var stack = item.getItem();
                    lines.add("item " + item.getX() + " " + item.getY() + " " + item.getZ() + " " + v.x + " " + v.y + " " + v.z
                        + " " + BuiltInRegistries.ITEM.getKey(stack.getItem()) + " " + stack.getCount()
                        + " " + save(item).getIntOr("PickupDelay", -1));
                    item.discard();
                } else {
                    var data = save(entity);
                    data.remove("UUID");
                    lines.add("entity " + EntityType.getKey(entity.getType()) + " " + label(data.toString()));
                }
            }
            if (tied) for (int i = 0; i < players.size(); i++) {
                var player = players.get(i);
                tell(lines, "seat " + i, who(player.getVehicle()) + (player.isPassenger() ? " " + player.getX() + " " + player.getY()
                    + " " + player.getZ() + " " + player.getEyeY() : ""));
                if (seated[i] && !player.isPassenger()) lines.add("landed " + i + " " + player.getX() + " " + player.getY() + " " + player.getZ());
            }
            for (int i = 0; i < 2; i++) {
                for (var packet : recorders.get(i).packets) {
                    var text = tied ? tie(world, packet) : null;
                    if (text == null && tracking) text = watch(world, packet);
                    if (text == null) text = describe(world, packet);
                    if (text != null && !text.isEmpty()) lines.add("see " + i + " " + text);
                }
            }
            for (var recorder : recorders) recorder.packets.clear();
            dead.forEach(name -> lines.addFirst("gone " + name));
            dead.clear();
            lost(world, name -> lines.add("removed " + name));
            var block = world.getBlockEntity(SITE);
            var saved = block == null ? "-" : label(block.saveWithoutMetadata(world.registryAccess()).toString());
            if (!saved.equals(last)) lines.add("nbt " + saved);
            last = saved;
            if (watched != null && watched.tryMarkSaved()) lines.add("unsaved");
            if (charting) survey(world, lines);
            var shown = Integer.toString(Block.getId(world.getBlockState(SITE)));
            if (!shown.equals(state)) lines.add("state " + shown);
            state = shown;
            for (int i = 0; i < players.size(); i++) {
                for (var effect : players.get(i).getActiveEffects()) {
                    if (!lines.isEmpty() || tick % 20 == 0) lines.add("effect " + i + " " + effect.getEffect().getRegisteredName() + " "
                        + effect.getAmplifier() + " " + effect.getDuration());
                }
            }
            if (!lines.isEmpty() || noted) {
                noted = false;
                out.println("t " + tick + " " + drawn);
                for (var line : lines) out.println(line);
            }
        }
    }

    /** Names each recorded mob once when it has died or gone. */
    static void lost(ServerLevel world, java.util.function.Consumer<String> report) {
        for (var id : names.keySet()) {
            var entity = world.getEntity(id);
            if (id.getMostSignificantBits() != 0 && (entity == null || !entity.isAlive()) && gone.add(id)) report.accept(names.get(id));
        }
    }

    /** An action runs on one tick, or on a range written first-last/step. */
    static boolean due(String when, int tick) {
        var f = when.split("[-/]");
        int first = Integer.parseInt(f[0]);
        if (f.length == 1) return tick == first;
        return tick >= first && tick <= Integer.parseInt(f[1]) && (tick - first) % Integer.parseInt(f[2]) == 0;
    }

    static void act(ServerLevel world, String verb, String rest) throws Exception {
        var server = world.getServer();
        var f = rest.split(" ");
        switch (verb) {
            case "cmd" -> command(server, rest);
            // Vanilla's light has a thread of its own, which these ticks outrun.
            case "settle" -> {
                var light = world.getChunkSource().getLightEngine();
                var ready = light.waitForPendingTasks(SITE.getX() >> 4, SITE.getZ() >> 4);
                for (int i = 0; i < 30_000 && !ready.isDone(); i++) {
                    light.tryScheduleUpdate();
                    world.getChunkSource().pollTask();
                    java.util.concurrent.locks.LockSupport.parkNanos(1_000_000L);
                }
                if (!ready.isDone()) throw new IllegalStateException("The light never settled");
            }
            case "put" -> command(server, "setblock " + SITE.getX() + " " + SITE.getY() + " " + SITE.getZ() + " " + rest);
            // Records the draw count of a tick on which nothing else is due.
            case "note" -> noted = true;
            // From here on every entity moves freely and is written out each tick.
            case "track" -> tracking = true;
            // From here on the world's random is reseeded before the whole tick,
            // or with "off" only before the block takes its turn. With "loose" it
            // is left alone, for counting how often things happen.
            case "seed" -> {
                seeded = !rest.equals("off") && !rest.equals("loose");
                loose = rest.equals("loose");
            }
            // Leaves out everything mobs save, which takes most of a crowded tick.
            case "lean" -> lean = true;
            // From here on each route a mob finds is written out: where it wants to be,
            // where the route ends and how many cells it has.
            case "routes" -> routing = true;
            // Every mob forgets this at once.
            case "forget" -> {
                for (var entity : entities(world)) if (entity instanceof Mob mob) mob.getBrain().eraseMemory(thought(rest));
            }
            // From here on the named passing thoughts, which are never saved, are written out too.
            case "watch" -> thoughts = List.of(f);
            // remind <mob> <memory> <x> <y> <z>, as if it had just picked that block
            case "remind" -> ((LivingEntity) entity(world, f[0])).getBrain().setMemory(thought(f[1]), (Object)
                new BlockPos(Integer.parseInt(f[2]), Integer.parseInt(f[3]), Integer.parseInt(f[4])));
            // herd <type> <count> <gap> <y> <nbt>, a square of mobs that many to a side
            case "herd" -> {
                int count = Integer.parseInt(f[1]), gap = Integer.parseInt(f[2]);
                for (int x = 0; x < count; x++) for (int z = 0; z < count; z++)
                    command(server, "summon " + f[0] + " " + (x * gap + 0.5) + " " + f[3] + " " + (z * gap + 0.5) + " " + rest.split(" ", 5)[4]);
            }
            // send <mob> <x> <y> <z> <pace> <margin>, a walk it now means to take
            case "send" -> ((LivingEntity) entity(world, f[0])).getBrain().setMemory(thought("walk_target"), (Object)
                new net.minecraft.world.entity.ai.memory.WalkTarget(new BlockPos(Integer.parseInt(f[1]), Integer.parseInt(f[2]),
                    Integer.parseInt(f[3])), Float.parseFloat(f[4]), Integer.parseInt(f[5])));
            // Writes how long each block tick due at the block under test has left.
            case "due" -> {
                var ticks = (net.minecraft.world.ticks.LevelChunkTicks<?>) world.getChunkAt(SITE).getBlockTicks();
                ticks.getAll().filter(tick -> tick.pos().equals(SITE)).forEach(tick -> used.add("due " + (tick.triggerTick() - world.getGameTime())));
            }
            // Sends the chunk's pending block ticks through their saved form.
            case "resave" -> {
                var chunk = world.getChunkAt(SITE);
                var ticks = (net.minecraft.world.ticks.LevelChunkTicks<Block>) chunk.getBlockTicks();
                var saved = ticks.pack(world.getGameTime());
                world.getBlockTicks().removeContainer(chunk.getPos());
                var loaded = new net.minecraft.world.ticks.LevelChunkTicks<>(saved);
                loaded.unpack(world.getGameTime());
                var slot = net.minecraft.world.level.chunk.LevelChunk.class.getDeclaredField("blockTicks");
                slot.setAccessible(true);
                slot.set(chunk, loaded);
                world.getBlockTicks().addContainer(chunk.getPos(), loaded);
            }
            // chart [x]: from here on every block that changes is written out, with
            // what any other sculk catalyst holds.
            case "chart" -> {
                charting = true;
                chartX = rest.isEmpty() ? 0 : Integer.parseInt(rest);
                survey(world, new ArrayList<>());
                for (var player : players) player.getAdvancements().revoke(advancement(world, CATALYSED), CATALYSED.substring(10));
            }
            // cursor <x> <y> <z> <charge> [more of its saved form]
            case "cursor" -> addCursors(world, List.of("{pos:[I;" + f[0] + "," + f[1] + "," + f[2] + "],charge:" + f[3]
                + (f.length > 4 && f[4].length() > 2 ? "," + f[4].substring(1) : "}")));
            // crowds <number of cursors>, each in its own place
            case "crowds" -> {
                var more = new ArrayList<String>();
                for (int i = 0; i < Integer.parseInt(f[0]); i++) more.add("{pos:[I;" + i % 17 + ",160," + i / 17 + "],charge:" + (i + 1) + "}");
                addCursors(world, more);
            }
            // From here on what mobs remember and players are warned of is written out as it changes.
            case "mind" -> minding = true;
            // walk <player> <x> <y> <z> [air], as the player's own client reports it
            case "walk" -> {
                int i = Integer.parseInt(f[0]);
                spots[i] = new Vec3(Double.parseDouble(f[1]), Double.parseDouble(f[2]), Double.parseDouble(f[3]));
                // Nobody answers teleports or ticks the connection, so clear what either would.
                var listener = net.minecraft.server.network.ServerGamePacketListenerImpl.class;
                var teleport = listener.getDeclaredField("awaitingPositionFromClient");
                var moved = listener.getDeclaredField("receivedPositionThisTick");
                teleport.setAccessible(true);
                moved.setAccessible(true);
                teleport.set(players.get(i).connection, null);
                moved.setBoolean(players.get(i).connection, false);
                players.get(i).connection.handleMovePlayer(new ServerboundMovePlayerPacket.Pos(spots[i], f.length < 5, false));
                if (!players.get(i).position().equals(spots[i])) used.add("refused " + i + " " + players.get(i).position());
            }
            // interact <player> <mob> [off], a right click on it
            case "interact" -> {
                var player = players.get(Integer.parseInt(f[0]));
                var hand = f.length > 2 ? InteractionHand.OFF_HAND : InteractionHand.MAIN_HAND;
                var result = player.interactOn(entity(world, f[1]), hand, Vec3.ZERO);
                var held = player.getItemInHand(hand);
                used.add("used " + f[0] + " " + result.consumesAction() + " " + BuiltInRegistries.ITEM.getKey(held.getItem()) + " " + held.getCount());
            }
            // shove <mob> <x> <y> <z>
            case "shove" -> entity(world, f[0]).setPos(Double.parseDouble(f[1]), Double.parseDouble(f[2]), Double.parseDouble(f[3]));
            // Writes what a player carries.
            case "pockets" -> {
                var text = new StringBuilder("pockets " + f[0]);
                var pack = players.get(Integer.parseInt(f[0])).getInventory();
                for (int i = 0; i < pack.getContainerSize(); i++) if (!pack.getItem(i).isEmpty())
                    text.append(" ").append(i).append("=").append(label(pack.getItem(i).toString()));
                used.add(text.toString());
            }
            // From here on seats, leads, attributes and vehicle packets are written out.
            case "tie" -> tied = true;
            // The player's mount moves on the server from here on, as it would in the player's own client.
            case "pilot" -> pilots.add(Integer.parseInt(f[0]));
            // keys <player> [w a s d jump sneak sprint, as fblrjsp]
            case "keys" -> {
                var keys = f.length > 1 ? f[1] : "";
                var input = new net.minecraft.world.entity.player.Input(keys.contains("f"), keys.contains("b"), keys.contains("l"),
                    keys.contains("r"), keys.contains("j"), keys.contains("s"), keys.contains("p"));
                var player = players.get(Integer.parseInt(f[0]));
                player.connection.handlePlayerInput(new ServerboundPlayerInputPacket(input));
                // What a client's own body does with its keys.
                player.zza = (input.forward() ? 1 : 0) - (input.backward() ? 1 : 0);
                player.xxa = (input.left() ? 1 : 0) - (input.right() ? 1 : 0);
                player.setJumping(input.jump());
            }
            // leap <player> <charge>, the jump key let go of on a mount. A client moves
            // its own mount, so this asks the mount as well as the connection.
            case "leap" -> {
                var player = players.get(Integer.parseInt(f[0]));
                if (player.getControlledVehicle() instanceof net.minecraft.world.entity.PlayerRideableJumping mount)
                    mount.onPlayerJump(Integer.parseInt(f[1]));
                player.connection.handlePlayerCommand(new ServerboundPlayerCommandPacket(player,
                    ServerboundPlayerCommandPacket.Action.START_RIDING_JUMP, Integer.parseInt(f[1])));
            }
            // drive <player> <x> <y> <z> <yaw> <pitch> [ground] [forward], as the client reports its mount
            case "drive" -> {
                var connection = players.get(Integer.parseInt(f[0])).connection;
                if (f.length > 7) connection.handlePlayerInput(new ServerboundPlayerInputPacket(
                    new net.minecraft.world.entity.player.Input(true, false, false, false, false, false, false)));
                // A client answers the teleport into its seat before it steers.
                var teleport = net.minecraft.server.network.ServerGamePacketListenerImpl.class.getDeclaredField("awaitingPositionFromClient");
                teleport.setAccessible(true);
                teleport.set(connection, null);
                // The connection's own tick notes which mount it is on.
                connection.tick();
                connection.handleMoveVehicle(new ServerboundMoveVehiclePacket(
                    net.minecraft.core.PositionAndRotation.of(new Vec3(Double.parseDouble(f[1]), Double.parseDouble(f[2]), Double.parseDouble(f[3])),
                        Float.parseFloat(f[4]), Float.parseFloat(f[5])), f.length > 6));
            }
            // relog <player>: logs out and straight back in from the saved file, mount and all
            case "relog" -> {
                int i = Integer.parseInt(f[0]);
                var list = server.getPlayerList();
                var player = players.get(i);
                list.remove(player);
                var saved = list.loadPlayerData(new net.minecraft.server.players.NameAndId(player.getGameProfile())).orElseThrow();
                used.add("filed " + i + " " + label(String.valueOf(
                    saved.getCompoundOrEmpty("RootVehicle").getCompoundOrEmpty("Entity").get("Motion"))));
                connect(world, i, player.getGameProfile(), Optional.of(saved));
            }
            // Writes who finds each entity's body solid.
            case "solid" -> {
                for (var entity : entities(world)) {
                    var text = new StringBuilder("solid " + names.get(entity.getUUID()));
                    for (var player : players) if (entity.canBeCollidedWith(player)) text.append(" ").append(who(player));
                    for (var other : entities(world)) if (other != entity && entity.canBeCollidedWith(other)) text.append(" ").append(who(other));
                    used.add(text.toString());
                }
            }
            // rain <level>, for the plots whose weather stands still
            case "rain" -> world.setRainLevel(Float.parseFloat(f[0]));
            // wet <x> <y> <z>, whether rain falls there
            case "wet" -> used.add("wet " + rest + " " + world.isRainingAt(new BlockPos(Integer.parseInt(f[0]), Integer.parseInt(f[1]), Integer.parseInt(f[2]))));
            // evaporates <hydration>: a soaked block's pending tick, in the dimension with no water
            case "evaporates" -> {
                var nether = world.getServer().getLevel(Level.NETHER);
                var at = new BlockPos(8, 100, 8);
                nether.getChunk(at);
                command(world.getServer(), "execute in minecraft:the_nether run setblock 8 100 8 dried_ghast[waterlogged=true,hydration=" + f[0] + "]");
                nether.getBlockState(at).randomTick(nether, at, random);
                used.add("evaporates " + f[0] + " " + Block.getId(nether.getBlockState(at)) + " " + nether.getBlockTicks().hasScheduledTick(at, nether.getBlockState(at).getBlock()));
                nether.getBlockState(at).tick(nether, at, random);
                used.add("evaporates " + f[0] + " " + Block.getId(nether.getBlockState(at)));
            }
            // stat <player> <name>
            case "stat" -> used.add("stat " + rest + " " + players.get(Integer.parseInt(f[0])).getStats().getValue(net.minecraft.stats.Stats.CUSTOM.get(
                BuiltInRegistries.CUSTOM_STAT.getValue(net.minecraft.resources.Identifier.withDefaultNamespace(f[1])))));
            // From here on every game event near the block under test is written out.
            case "hear" -> {
                hearing = true;
                if (!listening) world.getChunkAt(SITE).getListenerRegistry(SITE.getY() >> 4).register(new net.minecraft.world.level.gameevent.GameEventListener() {
                    @Override public net.minecraft.world.level.gameevent.PositionSource getListenerSource() {
                        return new net.minecraft.world.level.gameevent.BlockPositionSource(SITE);
                    }
                    @Override public int getListenerRadius() { return 32; }
                    @Override public boolean handleGameEvent(ServerLevel level, net.minecraft.core.Holder<net.minecraft.world.level.gameevent.GameEvent> event,
                        net.minecraft.world.level.gameevent.GameEvent.Context context, Vec3 at) {
                        if (hearing) used.add("heard " + event.getRegisteredName() + " " + who(context.sourceEntity()) + " " + at.x + " " + at.y + " " + at.z);
                        return false;
                    }
                });
                listening = true;
            }
            // One random tick on the block under test.
            case "nudge" -> world.getBlockState(SITE).randomTick(world, SITE, random);
            // Runs the block's pending ticks now, however long they had left.
            case "ripen" -> world.getBlockState(SITE).tick(world, SITE, random);
            case "sneak" -> players.get(Integer.parseInt(f[0])).setShiftKeyDown(Boolean.parseBoolean(f[1]));
            case "sprint" -> players.get(Integer.parseInt(f[0])).setSprinting(Boolean.parseBoolean(f[1]));
            // emit <x> <y> <z> <event> [player or mob]
            case "emit" -> {
                var who = f.length < 5 ? null : entity(world, f[4]);
                var event = BuiltInRegistries.GAME_EVENT.get(net.minecraft.resources.Identifier.withDefaultNamespace(f[3])).orElseThrow();
                world.gameEvent(who, event, new Vec3(Double.parseDouble(f[0]), Double.parseDouble(f[1]), Double.parseDouble(f[2])));
            }
            // Tracks and reseeds everything, with nobody warned yet.
            case "fresh" -> {
                tracking = minding = seeded = true;
                // A block tick still due from the last plot would act on this one.
                world.getBlockTicks().clearArea(new BoundingBox(-16, 159, -16, 32, 172, 32));
                for (var player : players) {
                    warn(player, 0, 0, 0);
                    player.setShiftKeyDown(false);
                    player.setSprinting(false);
                    player.getAdvancements().revoke(avoided(world), "avoid_vibration");
                    for (var name : DELIVERIES) player.getAdvancements().revoke(advancement(world, "husbandry/" + name), name);
                    player.getAttribute(net.minecraft.world.entity.ai.attributes.Attributes.KNOCKBACK_RESISTANCE).setBaseValue(0);
                }
            }
            // warn <player> <level> <ticks since the last> <cooldown>
            case "warn" -> warn(players.get(Integer.parseInt(f[0])), Integer.parseInt(f[1]), Integer.parseInt(f[2]), Integer.parseInt(f[3]));
            // mine <player> <x> <y> <z>
            case "mine" -> players.get(Integer.parseInt(f[0])).gameMode.destroyBlock(
                new BlockPos(Integer.parseInt(f[1]), Integer.parseInt(f[2]), Integer.parseInt(f[3])));
            case "respawn" -> {
                respawn(server, Integer.parseInt(f[0]));
            }
            // The type's base attributes and what else can be asked of it.
            case "traits" -> {
                for (var entity : entities(world)) {
                    if (!(entity instanceof Mob mob)) continue;
                    var bases = new java.util.TreeMap<String, Double>();
                    for (var attribute : BuiltInRegistries.ATTRIBUTE.listElements().toList())
                        if (mob.getAttributes().hasAttribute(attribute))
                            bases.put(attribute.key().identifier().getPath(), mob.getAttributeBaseValue(attribute));
                    used.add("traits " + mob.getType().getCategory() + " " + mob.getBbWidth() + " " + mob.getBbHeight() + " " + mob.getEyeHeight()
                        + " range=" + mob.getType().clientTrackingRange() + " xp=" + mob.getExperienceReward(world, players.get(0))
                        + " persistent=" + mob.requiresCustomPersistence() + " far=" + mob.removeWhenFarAway(20000)
                        + " pushable=" + mob.isPushable() + " fire=" + mob.fireImmune() + " leash=" + mob.canBeLeashed() + " " + bases);
                }
            }
            // Each mob goes through its saved form, as an unloaded chunk would put it.
            case "restore" -> {
                for (var entity : entities(world)) {
                    if (!(entity instanceof Mob)) continue;
                    var data = save(entity);
                    data.putString("id", EntityType.getKey(entity.getType()).toString());
                    entity.discard();
                    world.addFreshEntity(EntityType.loadEntityRecursive(data, world,
                        new net.minecraft.world.entity.EntitySpawnRequest(net.minecraft.world.entity.EntitySpawnReason.LOAD, false),
                        net.minecraft.world.entity.EntityProcessor.NOP));
                }
            }
            // Writes each mob's whole saved form.
            case "save" -> {
                for (var entity : entities(world)) if (entity instanceof Mob) used.add("saved " + label(save(entity).toString()));
            }
            case "at" -> {
                int i = Integer.parseInt(f[0]);
                spots[i] = new Vec3(Double.parseDouble(f[1]), Double.parseDouble(f[2]), Double.parseDouble(f[3]));
                players.get(i).setPos(spots[i]);
            }
            case "mode" -> players.get(Integer.parseInt(f[0])).setGameMode(GameType.byName(f[1]));
            // From here on each tick that leaves the block's chunk to be saved says so.
            case "clean" -> {
                watched = world.getChunkAt(SITE);
                watched.tryMarkSaved();
            }
            // Uses the held item, which throws a charge or casts a rod.
            case "throw" -> {
                var player = players.get(Integer.parseInt(f[0]));
                player.gameMode.useItem(player, world, player.getMainHandItem(), InteractionHand.MAIN_HAND);
            }
            // aim <player> <yaw> <pitch>
            case "aim" -> players.get(Integer.parseInt(f[0])).forceSetRotation(Float.parseFloat(f[1]), false, Float.parseFloat(f[2]), false);
            // punch <player> <entity type>
            case "punch" -> {
                for (var entity : entities(world)) if (EntityType.getKey(entity.getType()).getPath().equals(f[1]) || f[1].equals(names.get(entity.getUUID())))
                    players.get(Integer.parseInt(f[0])).connection.handleAttack(new ServerboundAttackPacket(entity.getId()));
            }
            case "discard" -> {
                int left = rest.isEmpty() ? Integer.MAX_VALUE : Integer.parseInt(f[0]);
                for (var entity : entities(world)) if (entity instanceof Mob && left-- > 0) entity.discard();
            }
            case "kill" -> {
                for (var entity : entities(world)) if (entity instanceof LivingEntity mob) mob.kill(world);
            }
            // Loose entities follow one another at `count` places in a row.
            case "drop" -> {
                for (int i = 0; i < Integer.parseInt(f[0]); i++) command(server, "summon ominous_item_spawner "
                    + (i % 16 - 7.5 + SITE.getX()) + " 164.5 " + (i / 16 + 0.5 + SITE.getZ()) + " {spawn_item_after_ticks:20L,item:" + rest.substring(f[0].length() + 1) + "}");
            }
            // Players the vault has already paid.
            case "crowd" -> {
                var paid = new ArrayList<String>();
                for (int i = 0; i < Integer.parseInt(f[0]); i++) paid.add("[I;0,0,1," + i + "]");
                command(server, "data merge block " + SITE.getX() + " " + SITE.getY() + " " + SITE.getZ()
                    + " {server_data:{rewarded_players:[" + String.join(",", paid) + "]}}");
            }
            case "die" -> players.get(Integer.parseInt(f[0])).setHealth(0);
            case "move" -> {
                f = rest.split("[ _]");
                for (var entity : entities(world)) if (entity instanceof Mob) entity.setPos(
                    Double.parseDouble(f[0]), Double.parseDouble(f[1]), Double.parseDouble(f[2]));
            }
            // Writes out everything but mobs and players again.
            case "again" -> {
                for (var entity : entities(world)) if (!(entity instanceof Mob)) seen.remove(entity.getUUID());
            }
            // Saves the loose entities and loads them back as a chunk would.
            case "renew" -> {
                for (var entity : entities(world)) {
                    if (entity instanceof Mob) continue;
                    var data = save(entity);
                    data.putString("id", EntityType.getKey(entity.getType()).toString());
                    entity.discard();
                    world.addFreshEntity(EntityType.loadEntityRecursive(data, world,
                        new net.minecraft.world.entity.EntitySpawnRequest(net.minecraft.world.entity.EntitySpawnReason.LOAD, false),
                        net.minecraft.world.entity.EntityProcessor.NOP));
                }
            }
            case "reload" -> {
                var block = world.getBlockEntity(SITE);
                var state = world.getBlockState(SITE);
                var data = block.saveWithFullMetadata(world.registryAccess());
                world.removeBlockEntity(SITE);
                world.setBlockEntity(net.minecraft.world.level.block.entity.BlockEntity.loadStatic(
                    SITE, state, data, world.registryAccess()));
            }
            case "hold" -> {
                var player = players.get(Integer.parseInt(f[0]));
                command(server, "item replace entity P" + f[0] + " weapon.mainhand with " + rest.substring(2));
            }
            case "use" -> {
                // use <player> <x> <y> <z> <face>
                var player = players.get(Integer.parseInt(f[0]));
                var pos = new BlockPos(Integer.parseInt(f[1]), Integer.parseInt(f[2]), Integer.parseInt(f[3]));
                var face = net.minecraft.core.Direction.byName(f[4]);
                var hit = new BlockHitResult(Vec3.atCenterOf(pos), face, pos, false);
                var result = player.gameMode.useItemOn(player, world, player.getMainHandItem(), InteractionHand.MAIN_HAND, hit);
                var held = player.getMainHandItem();
                used.add("used " + f[0] + " " + result.consumesAction() + " " + BuiltInRegistries.ITEM.getKey(held.getItem()) + " " + held.getCount());
            }
            default -> throw new IllegalArgumentException(verb);
        }
    }

    static void addCursors(ServerLevel world, List<String> more) {
        var all = new ArrayList<String>();
        for (var tag : world.getBlockEntity(SITE).saveWithoutMetadata(world.registryAccess()).getListOrEmpty("cursors")) all.add(tag.toString());
        all.addAll(more);
        command(world.getServer(), "data merge block " + SITE.getX() + " " + SITE.getY() + " " + SITE.getZ() + " {cursors:[" + String.join(",", all) + "]}");
    }

    static void survey(ServerLevel world, List<String> lines) {
        int i = 0;
        var pos = new BlockPos.MutableBlockPos();
        for (int x = CHART.minX() + chartX; x <= CHART.maxX() + chartX; x++) for (int z = CHART.minZ(); z <= CHART.maxZ(); z++) {
            // Asking a chunk that has gone for a block would bring it back.
            var chunk = world.getChunkSource().getChunkNow(x >> 4, z >> 4);
            for (int y = CHART.minY(); y <= CHART.maxY(); y++, i++) {
                if (chunk == null) continue;
                var state = chunk.getBlockState(pos.set(x, y, z));
                int id = Block.getId(state);
                if (chart[i] != id) lines.add("set " + x + " " + y + " " + z + " " + id);
                chart[i] = id;
                if (state.is(Blocks.SCULK_CATALYST) && !pos.equals(SITE)) tell(lines, "also " + x + " " + y + " " + z,
                    label(world.getBlockEntity(pos).saveWithoutMetadata(world.registryAccess()).toString()));
            }
        }
    }

    @SuppressWarnings("unchecked")
    static net.minecraft.world.entity.ai.memory.MemoryModuleType<Object> thought(String key) {
        return (net.minecraft.world.entity.ai.memory.MemoryModuleType<Object>) BuiltInRegistries.MEMORY_MODULE_TYPE
            .get(net.minecraft.resources.Identifier.withDefaultNamespace(key)).orElseThrow().value();
    }

    /** A place as its numbers, with the pace and margin of a walk there, and anything else as true. */
    static String think(LivingEntity mob, String key) {
        if (key.equals("activity")) return mob.getBrain().getActiveNonCoreActivity().map(net.minecraft.world.entity.schedule.Activity::getName).orElse("-");
        // A name ending in ! also gets the tick the thought ends on.
        if (key.endsWith("!")) {
            key = key.substring(0, key.length() - 1);
            var left = mob.getBrain().hasMemoryValue(thought(key)) ? mob.getBrain().getTimeUntilExpiry(thought(key)) : Long.MAX_VALUE;
            return think(mob, key) + (left == Long.MAX_VALUE ? "" : " until " + (left + beat));
        }
        if (!mob.getBrain().hasMemoryValue(thought(key))) return "-";
        var value = mob.getBrain().getMemory(thought(key)).orElseThrow();
        if (value instanceof net.minecraft.world.entity.ai.memory.WalkTarget walk) {
            var at = walk.getTarget().currentBlockPosition();
            return at.getX() + "," + at.getY() + "," + at.getZ() + "," + walk.getSpeedModifier() + "," + walk.getCloseEnoughDist();
        }
        if (value instanceof LivingEntity other) return who(other);
        return value instanceof BlockPos at ? at.getX() + "," + at.getY() + "," + at.getZ() : "true";
    }

    static String who(Entity entity) {
        return entity == null ? "-" : names.getOrDefault(entity.getUUID(), "E?");
    }

    static Entity entity(ServerLevel world, String name) {
        for (var entry : names.entrySet()) if (entry.getValue().equals(name)) return world.getEntity(entry.getKey());
        throw new IllegalArgumentException(name);
    }

    static ServerPlayer respawn(MinecraftServer server, int i) {
        // The way a client asks, which also lets the new body be hurt.
        var connection = players.get(i).connection;
        connection.handleClientCommand(new net.minecraft.network.protocol.game.ServerboundClientCommandPacket(
            net.minecraft.network.protocol.game.ServerboundClientCommandPacket.Action.PERFORM_RESPAWN));
        var player = connection.player;
        player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        players.set(i, player);
        return player;
    }

    static void warn(ServerPlayer player, int level, int since, int cooldown) {
        var data = new CompoundTag();
        data.putInt("warning_level", level);
        data.putInt("ticks_since_last_warning", since);
        data.putInt("cooldown_ticks", cooldown);
        var saved = save(player);
        saved.put("warden_spawn_tracker", data);
        player.load(net.minecraft.world.level.storage.TagValueInput.create(ProblemReporter.DISCARDING, player.level().registryAccess(), saved));
    }

    static void tell(List<String> lines, String key, String value) {
        if (!value.equals(told.put(key, value))) lines.add(key + " " + value);
    }

    static void mind(ServerLevel world, List<String> lines) {
        for (var entity : entities(world)) {
            if (entity instanceof ItemEntity) {
                var data = save(entity);
                // The delay counts down by one, so write the tick it ends on.
                int delay = data.getIntOr("PickupDelay", 0);
                tell(lines, "stack " + names.getOrDefault(entity.getUUID(), "-"), label(String.valueOf(data.get("Item"))) + " "
                    + (delay > 0 && delay < 32767 ? "until " + (delay + beat) : "" + delay) + " " + label(String.valueOf(data.get("Thrower"))));
            }
            if (!(entity instanceof Mob mob)) continue;
            var name = names.getOrDefault(entity.getUUID(), "-");
            for (var key : thoughts) tell(lines, "thinks " + name + " " + key, think(mob, key));
            if (lean) continue;
            var data = save(entity);
            var memories = data.getCompoundOrEmpty("Brain").getCompoundOrEmpty("memories");
            for (var key : memories.keySet()) {
                var memory = memories.getCompoundOrEmpty(key);
                // A lifetime is written as the tick it ends on, which stays put.
                var ends = memory.contains("ttl") ? " until " + (memory.getLongOr("ttl", 0) + beat) : "";
                tell(lines, "memory " + name + " " + key, label(memory.get("value").toString()) + ends);
            }
            for (var key : new ArrayList<>(told.keySet()))
                if (key.startsWith("memory " + name + " ") && !memories.contains(key.substring(8 + name.length()))) {
                    told.remove(key);
                    lines.add("forgot " + key.substring(7));
                }
            for (var key : List.of("anger", "listener", "PersistenceRequired", "drop_chances", "equipment", "Inventory"))
                if (data.contains(key)) tell(lines, "mind " + name + " " + key, label(data.get(key).toString()));
        }
        for (int i = 0; i < players.size(); i++) {
            // The time since the last warning only counts up, so write where each count starts.
            var warned = save(players.get(i)).getCompoundOrEmpty("warden_spawn_tracker");
            int since = warned.getIntOr("ticks_since_last_warning", 0);
            var text = "level=" + warned.getIntOr("warning_level", 0) + " cooldown=" + (warned.getIntOr("cooldown_ticks", 0) > 0)
                + " since=" + (since - beat);
            var before = told.get("warned " + i);
            tell(lines, "warned " + i, text);
            if (!text.equals(before)) lines.add("tracker " + i + " " + label(warned.toString()));
            tell(lines, "health " + i, Float.toString(players.get(i).getHealth()));
            if (players.get(i).getAdvancements().getOrStartProgress(avoided(world)).isDone()) tell(lines, "avoided " + i, "a vibration");
        }
    }

    static void route(ServerLevel world, List<String> lines) {
        for (var entity : entities(world)) {
            if (!(entity instanceof Mob mob)) continue;
            var path = mob.getNavigation().getPath();
            if (path == null || path.getEndNode() == null) {
                routes.remove(mob.getUUID());
                continue;
            }
            if (routes.put(mob.getUUID(), path) == path) continue;
            var to = path.getTarget();
            var end = path.getEndNode().asBlockPos();
            lines.add("route " + who(mob) + " " + to.getX() + " " + to.getY() + " " + to.getZ()
                + " " + end.getX() + " " + end.getY() + " " + end.getZ() + " " + path.getNodeCount());
        }
    }

    static final List<String> DELIVERIES = List.of("allay_deliver_item_to_player", "allay_deliver_cake_to_note_block");

    static final String CATALYSED = "adventure/kill_mob_near_sculk_catalyst";

    static net.minecraft.advancements.AdvancementHolder avoided(ServerLevel world) {
        return advancement(world, "adventure/avoid_vibration");
    }

    static net.minecraft.advancements.AdvancementHolder advancement(ServerLevel world, String name) {
        return world.getServer().getAdvancements().get(net.minecraft.resources.Identifier.withDefaultNamespace(name));
    }

    static void track(Entity entity, List<String> lines) {
        if (entity instanceof ServerPlayer) return;
        var name = names.computeIfAbsent(entity.getUUID(), id -> "E" + mobs++);
        var v = entity.getDeltaMovement();
        if (minding && !told.containsKey("at " + name)) {
            // What a mob does every so often is counted from its network id.
            lines.add("id " + name + " " + entity.getId());
            if (!loose && entity instanceof Mob mob) mob.getRandom().setSeed(beat * 7919L + 17 + SALT);
        }
        var where = EntityType.getKey(entity.getType()).getPath() + " " + entity.getX() + " " + entity.getY() + " " + entity.getZ()
            + " " + v.x + " " + v.y + " " + v.z + " " + entity.getYRot() + " " + entity.getXRot() + " " + entity.getYHeadRot()
            + " " + entity.onGround() + " " + entity.getPose() + (entity instanceof LivingEntity mob ? " " + mob.getHealth() : "");
        if (minding) tell(lines, "at " + name, where);
        else lines.add("at " + name + " " + where);
        // Whose shot it is, whenever that changes.
        if (entity instanceof net.minecraft.world.entity.projectile.Projectile shot && shot.getOwner() != null) {
            var owner = names.getOrDefault(shot.getOwner().getUUID(), "-");
            if (!owner.equals(owners.put(entity.getUUID(), owner))) lines.add("owner " + name + " " + owner);
        }
    }

    /** Seats, leads and attributes, and what a driver is told of its mount. */
    static String tie(ServerLevel world, Packet<?> packet) {
        if (packet instanceof ClientboundSetPassengersPacket p) {
            var text = new StringBuilder("aboard " + who(world.getEntity(p.getVehicle())));
            for (int id : p.getPassengers()) text.append(" ").append(who(world.getEntity(id)));
            return text.toString();
        }
        if (packet instanceof ClientboundSetEntityLinkPacket p) return "lead " + who(world.getEntity(p.getSourceId())) + " " + who(world.getEntity(p.getDestId()));
        if (packet instanceof ClientboundUpdateAttributesPacket p) {
            var text = new StringBuilder("attributes " + who(world.getEntity(p.getEntityId())));
            for (var value : p.getValues()) text.append(" ").append(value.attribute().getRegisteredName()).append("=").append(value.base())
                .append(value.modifiers().isEmpty() ? "" : label(value.modifiers().toString()));
            return text.toString();
        }
        if (packet instanceof ClientboundMoveVehiclePacket p) return "corrected " + label(p.toString());
        if (packet instanceof ClientboundPlayerPositionPacket p) return "moved " + label(p.change().toString());
        if (packet instanceof ClientboundSetCameraPacket) return "camera";
        if (packet instanceof ClientboundSetActionBarTextPacket p) return "bar " + label(p.toString());
        if (packet instanceof ClientboundSystemChatPacket p && p.overlay()) return "bar " + label(p.content().toString());
        return null;
    }

    static String watch(ServerLevel world, Packet<?> packet) {
        if (minding) {
            // Every place is written out already. The rest names whom it is about.
            if (packet instanceof ClientboundSetEntityMotionPacket p)
                return p.id() > players.size() ? "" : "motion " + who(world.getEntity(p.id())) + " " + p.movement();
            if (packet instanceof ClientboundUpdateMobEffectPacket p && p.getEntityId() > players.size()) return "";
            if (packet instanceof ClientboundEntityEventPacket p) return "status " + who(p.getEntity(world)) + " " + p.getEventId();
            if (packet instanceof ClientboundTakeItemEntityPacket p) return "take " + who(world.getEntity(p.itemId())) + " " + who(world.getEntity(p.playerId())) + " " + p.amount();
            if (packet instanceof ClientboundSetEquipmentPacket p) return "equip " + who(world.getEntity(p.getEntity())) + " " + label(p.getSlots().toString());
            if (packet instanceof ClientboundCooldownPacket p) return "cooldown " + p.cooldownGroup() + " " + p.duration();
            if (packet instanceof ClientboundAnimatePacket p) return "animate " + who(world.getEntity(p.getId())) + " " + p.getAction();
            if (packet instanceof ClientboundSetEntityDataPacket p) {
                var text = new StringBuilder("metadata " + who(world.getEntity(p.id())));
                for (var value : p.packedItems()) text.append(" ").append(value.id()).append("=").append(label(value.value().toString()));
                return text.toString();
            }
            if (packet instanceof ClientboundDamageEventPacket p)
                return "damage " + who(world.getEntity(p.entityId())) + " " + p.sourceType().getRegisteredName() + " " + who(world.getEntity(p.sourceCauseId()));
        }
        if (packet instanceof ClientboundSoundPacket p)
            return "sound " + p.getSound().getRegisteredName() + " " + p.getSource().getName() + " " + p.getX() + " " + p.getY() + " " + p.getZ()
                + " " + p.getVolume() + " " + p.getPitch();
        if (packet instanceof net.minecraft.network.protocol.game.ClientboundSoundEntityPacket p)
            return "voice " + p.getSound().getRegisteredName() + " " + p.getSource().getName() + " " + p.getVolume() + " " + p.getPitch();
        if (packet instanceof net.minecraft.network.protocol.game.ClientboundExplodePacket p)
            return "explode " + label(p.toString());
        if (packet instanceof net.minecraft.network.protocol.game.ClientboundSetEntityMotionPacket p) return "motion " + shown.getOrDefault(p.id(), "" + p.id()) + " " + p.movement();
        if (packet instanceof net.minecraft.network.protocol.game.ClientboundDamageEventPacket p)
            return "damage " + shown.getOrDefault(p.entityId(), "" + p.entityId()) + " " + p.sourceType().getRegisteredName() + " " + shown.getOrDefault(p.sourceCauseId(), "" + p.sourceCauseId()) + " " + shown.getOrDefault(p.sourceDirectId(), "" + p.sourceDirectId());
        if (packet instanceof ClientboundUpdateAdvancementsPacket p) {
            var earned = p.progress().entrySet().stream().filter(entry -> entry.getValue().isDone())
                .map(entry -> entry.getKey().toString()).sorted().toList();
            return earned.isEmpty() ? null : "earned " + String.join(",", earned);
        }
        if (packet instanceof net.minecraft.network.protocol.game.ClientboundEntityEventPacket p) return "status " + p.getEventId();
        if (packet instanceof ClientboundSetEntityDataPacket p) {
            var text = new StringBuilder("metadata " + shown.getOrDefault(p.id(), "" + p.id()));
            for (var value : p.packedItems()) text.append(" ").append(value.id()).append("=").append(label(value.value().toString()));
            return text.toString();
        }
        return null;
    }

    static String describe(ServerLevel world, Packet<?> packet) {
        if (packet instanceof ClientboundBlockUpdatePacket p)
            return p.getPos().equals(SITE) ? "block " + Block.getId(p.getBlockState()) : null;
        if (packet instanceof ClientboundSectionBlocksUpdatePacket p) {
            var text = new StringBuilder("section");
            p.runUpdates((pos, state) -> { if (pos.equals(SITE)) text.append(" ").append(Block.getId(state)); });
            return text.length() > 7 ? text.toString() : null;
        }
        if (packet instanceof ClientboundBlockEntityDataPacket p) {
            return p.getPos().equals(SITE) ? "data " + label(p.getTag().toString()) : null;
        }
        if (packet instanceof ClientboundLevelEventPacket p)
            return "event " + p.getType() + " " + p.getPos().getX() + " " + p.getPos().getY() + " " + p.getPos().getZ() + " " + p.getData();
        if (packet instanceof ClientboundBlockEventPacket p && p.getPos().equals(SITE)) return "action " + p.getB0() + " " + p.getB1();
        // Mobs burn in the sun and items hurt players; only the blocks' own sounds matter.
        if (packet instanceof ClientboundSoundPacket p)
            return p.getSound().getRegisteredName().startsWith("minecraft:entity.") ? null : "sound " + p.getSound().getRegisteredName() + " " + p.getSource().getName() + " " + p.getX() + " " + p.getY() + " " + p.getZ()
                + " " + p.getVolume() + " " + p.getPitch();
        if (charting && packet instanceof ClientboundUpdateAdvancementsPacket p) {
            return p.progress().entrySet().stream().anyMatch(entry -> entry.getKey().getPath().equals(CATALYSED) && entry.getValue().isDone())
                ? "earned " + CATALYSED : null;
        }
        if (packet instanceof ClientboundLevelParticlesPacket p)
            return "particles " + BuiltInRegistries.PARTICLE_TYPE.getKey(p.particle().getType()) + " " + p.x() + " " + p.y() + " " + p.z()
                + " " + p.count() + (minding || charting ? " " + p.xDist() + " " + p.yDist() + " " + p.zDist() + " " + p.xMaxSpeed() + " " + (p.particle() instanceof net.minecraft.core.particles.VibrationParticleOption v
                    ? v.getArrivalInTicks() + " " + v.getDestination().getPosition(world).orElse(null) : "-") : "");
        if (packet instanceof ClientboundAddEntityPacket p) {
            shown.put(p.getId(), EntityType.getKey(p.getType()).toString());
            return "add " + EntityType.getKey(p.getType()) + " " + p.getData();
        }
        if (packet instanceof ClientboundSetEntityDataPacket p && shown.getOrDefault(p.id(), "").endsWith("ominous_item_spawner")) {
            var text = new StringBuilder("metadata");
            for (var value : p.packedItems()) text.append(" ").append(value.id()).append("=").append(label(value.value().toString()));
            return text.toString();
        }
        if (packet instanceof ClientboundUpdateMobEffectPacket p) return "effect " + p.getEffect().getRegisteredName() + " " + p.getEffectAmplifier() + " " + p.getEffectDurationTicks()
            + (minding ? " " + ((p.isEffectAmbient() ? 1 : 0) | (p.isEffectVisible() ? 2 : 0) | (p.effectShowsIcon() ? 4 : 0) | (p.shouldBlend() ? 8 : 0)) : "");
        if (packet instanceof ClientboundRemoveMobEffectPacket p) return "uneffect " + p.effect().getRegisteredName();
        return null;
    }
}
