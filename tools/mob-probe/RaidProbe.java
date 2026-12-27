import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Optional;
import java.util.TreeMap;
import java.util.UUID;
import java.util.function.Predicate;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.core.BlockPos;
import net.minecraft.core.SectionPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.NbtOps;
import net.minecraft.network.Connection;
import net.minecraft.network.chat.Component;
import net.minecraft.network.chat.contents.TranslatableContents;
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
import net.minecraft.world.effect.MobEffectInstance;
import net.minecraft.world.effect.MobEffects;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.ai.village.poi.PoiManager;
import net.minecraft.world.entity.raid.Raid;
import net.minecraft.world.entity.raid.Raider;
import net.minecraft.world.entity.raid.Raids;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LevelSettings;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.dimension.LevelStem;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.levelgen.WorldGenSettings;
import net.minecraft.world.level.levelgen.WorldOptions;
import net.minecraft.world.level.levelgen.presets.WorldPresets;
import net.minecraft.world.level.storage.LevelDataAndDimensions.WorldDataAndGenSettings;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.PlayerDataStorage;
import net.minecraft.world.level.storage.PrimaryLevelData;
import net.minecraft.world.level.storage.TagValueInput;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;

/** Runs whole raids as a black box and records what a client, the saves and the raiders show. */
public class RaidProbe {
    static PrintWriter dump;
    static MinecraftServer server;
    static ServerLevel world;
    static long tick;

    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("raids");
            server = create(storage);
            var initialise = MinecraftServer.class.getDeclaredMethod("createLevels");
            initialise.setAccessible(true);
            initialise.invoke(server);
            world = server.overworld();
            ticking.add(world);
            var rules = world.getGameRules();
            rules.set(GameRules.SPAWN_MOBS, false, server);
            rules.set(GameRules.ADVANCE_TIME, false, server);
            rules.set(GameRules.ADVANCE_WEATHER, false, server);
            rules.set(GameRules.RANDOM_TICK_SPEED, 0, server);
            server.setDifficulty(Difficulty.NORMAL, true);
            server.getPlayerList().setViewDistance(2);
            server.getPlayerList().setSimulationDistance(2);
            command("time set noon");
            try (var file = new PrintWriter(Files.newBufferedWriter(Path.of(args[0] + ".txt")))) {
                dump = file;
                var scene = RaidProbe.class.getDeclaredMethod(args[0].replace('-', '_'), String[].class);
                scene.setAccessible(true);
                scene.invoke(null, (Object) args);
            }
        } catch (Throwable failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static MinecraftServer create(LevelStorageSource.LevelStorageAccess storage) throws Exception {
        var packs = ServerPacksSource.createPackRepository(storage);
        var packConfig = new WorldLoader.PackConfig(packs, WorldDataConfiguration.DEFAULT, false, true);
        var config = new WorldLoader.InitConfig(packConfig, Commands.CommandSelection.DEDICATED, PermissionSet.ALL_PERMISSIONS);
        var stem = Util.blockUntilDone(executor -> WorldLoader.load(config, context -> {
            var dimensions = context.datapackWorldRegistries().lookupOrThrow(Registries.WORLD_PRESET)
                .getOrThrow(WorldPresets.FLAT).value().createWorldDimensions();
            var baked = dimensions.bake(context.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM));
            var settings = new LevelSettings("Raid Probe", GameType.SURVIVAL,
                new LevelSettings.DifficultySettings(Difficulty.NORMAL, false, false), false, context.dataConfiguration());
            var data = new PrimaryLevelData(settings, baked.specialWorldProperty(), com.mojang.serialization.Lifecycle.stable());
            data.setInitialized(true);
            var generation = new WorldGenSettings(new WorldOptions(42, false, false), dimensions);
            return new WorldLoader.DataLoadOutput<>(new WorldDataAndGenSettings(data, generation),
                baked.dimensionsRegistryAccess());
        }, WorldStem::new, Util.backgroundExecutor(), executor)).get();
        var constructor = GameTestServer.class.getDeclaredConstructor(Thread.class, LevelStorageSource.LevelStorageAccess.class,
            net.minecraft.server.packs.repository.PackRepository.class, WorldStem.class, Optional.class, boolean.class, int.class);
        constructor.setAccessible(true);
        var server = constructor.newInstance(Thread.currentThread(), storage, packs, stem, Optional.empty(), false, 1);
        server.setPlayerList(new net.minecraft.server.players.PlayerList(server, server.registries(),
            new PlayerDataStorage(storage, DataFixers.getDataFixer()), server.notificationManager()) {});
        return server;
    }

    static void command(String line) {
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), line);
    }

    // ---- ticking ----

    static void force(ServerLevel level, int radius) throws Exception {
        var chunks = new ArrayList<ChunkPos>();
        for (int x = -radius; x <= radius; x++) for (int z = -radius; z <= radius; z++) {
            level.setChunkForced(x, z, true);
            chunks.add(new ChunkPos(x, z));
        }
        var clock = MinecraftServer.class.getDeclaredField("tickCount");
        clock.setAccessible(true);
        var poll = MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        long deadline = System.nanoTime() + 300_000_000_000L;
        while (!chunks.stream().allMatch(level::areEntitiesActuallyLoadedAndTicking)) {
            clock.setInt(server, clock.getInt(server) + 1);
            for (int i = 0; i < 256 && (boolean) poll.invoke(server); i++) {}
            for (int task = 0; task < 64 && level.getChunkSource().pollTask(); task++) {}
            level.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Chunks never started ticking");
        }
    }

    static final List<Client> clients = new ArrayList<>();
    static java.lang.reflect.Field serverClock;
    static final List<ServerLevel> ticking = new ArrayList<>();

    /** One server tick: the clocks, the level, then every player, as the server orders them. */
    static void step() throws Exception {
        if (serverClock == null) {
            serverClock = MinecraftServer.class.getDeclaredField("tickCount");
            serverClock.setAccessible(true);
        }
        serverClock.setInt(server, serverClock.getInt(server) + 1);
        tick++;
        for (var level : ticking) level.tick(() -> true);
        for (var c : List.copyOf(clients)) if (c.online) c.player.doTick();
    }

    /** Lets the chunks this tick asked for load, and the ones it let go of leave. */
    static void settle() throws Exception {
        var poll = MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        for (int i = 0; i < 256 && (boolean) poll.invoke(server); i++) {}
        for (int task = 0; task < 256 && world.getChunkSource().pollTask(); task++) {}
    }

    /** Moves a player and the chunks it keeps in, which a real client's next movement packet would do. */
    static void travel(Client c, double x, double z) {
        c.player.teleportTo(world, x, -60, z, java.util.Set.of(), 0, 0, true);
        world.getChunkSource().move(c.player);
    }

    // ---- players ----

    static class Client extends Connection {
        final String name;
        final List<String> events = new ArrayList<>();
        ServerPlayer player;
        boolean online, climbing;
        float last = -1;

        Client(String name) { super(PacketFlow.SERVERBOUND); this.name = name; }
        @Override public <T extends net.minecraft.network.PacketListener> void setupInboundProtocol(
            net.minecraft.network.ProtocolInfo<T> protocol, T listener) {}
        @Override public boolean isConnected() { return true; }
        @Override public void flushChannel() {}
        @Override public void send(Packet<?> packet, io.netty.channel.ChannelFutureListener listener, boolean flush) {
            switch (packet) {
                case ClientboundBundlePacket bundle -> bundle.subPackets().forEach(this::send);
                case ClientboundBossEventPacket p -> p.dispatch(new ClientboundBossEventPacket.Handler() {
                    @Override public void add(UUID id, Component title, float progress, BossEvent.BossBarColor colour,
                            BossEvent.BossBarOverlay overlay, boolean dark, boolean music, boolean fog) {
                        events.add("bar+" + text(title) + ":" + progress + ":" + colour + ":" + overlay + ":" + dark + music + fog);
                    }
                    @Override public void remove(UUID id) { events.add("bar-"); }
                    @Override public void updateProgress(UUID id, float progress) { events.add("bar=" + progress); }
                    @Override public void updateName(UUID id, Component title) { events.add("bar~" + text(title)); }
                    @Override public void updateStyle(UUID id, BossEvent.BossBarColor colour, BossEvent.BossBarOverlay overlay) {
                        events.add("bar*" + colour + ":" + overlay);
                    }
                });
                case ClientboundSoundPacket p -> {
                    var id = p.getSound().value().location().getPath();
                    if (id.startsWith("event.") || id.startsWith("entity.") && loud || id.startsWith("block.bell"))
                        events.add(String.format(Locale.ROOT, "sound:%s:%s:%.3f,%.3f,%.3f:%.3f:%.3f:%d", id, p.getSource().getName(),
                            p.getX(), p.getY(), p.getZ(), p.getVolume(), p.getPitch(), loud ? 0 : p.getSeed()));
                }
                case ClientboundSoundEntityPacket p -> events.add("esound:" + p.getSound().value().location().getPath());
                case ClientboundUpdateMobEffectPacket p -> {
                    if (p.getEntityId() == player.getId()) events.add("effect+" + BuiltInRegistries.MOB_EFFECT.getKey(p.getEffect().value()).getPath()
                        + ":" + p.getEffectAmplifier() + ":" + p.getEffectDurationTicks() + ":" + p.isEffectAmbient() + p.isEffectVisible() + p.effectShowsIcon());
                }
                case ClientboundRemoveMobEffectPacket p -> events.add("effect-" + BuiltInRegistries.MOB_EFFECT.getKey(p.effect().value()).getPath());
                case ClientboundSetEntityDataPacket p -> {
                    if (loud) for (var v : p.packedItems()) if (v.id() >= 15 || v.id() == 0) events.add("data:" + p.id() + ":" + v.id() + "=" + v.value());
                }
                case ClientboundBlockDestructionPacket p -> events.add("crack:" + p.getPos().toShortString().replace(" ", "") + ":" + p.getProgress());
                case ClientboundLevelEventPacket p -> events.add("level:" + p.getType() + ":" + p.getData());
                case ClientboundEntityEventPacket p -> { if (loud) events.add("event:" + p.getEventId()); }
                case ClientboundSystemChatPacket p -> {}
                case ClientboundUpdateAdvancementsPacket p -> { }
                default -> { }
            }
        }

        Client join(ServerLevel level, double x, double y, double z) {
            var profile = new GameProfile(UUID.nameUUIDFromBytes(name.getBytes()), name);
            player = new ServerPlayer(server, level, profile, ClientInformation.createDefault());
            server.getPlayerList().placeNewPlayer(this, player, CommonListenerCookie.createInitial(profile, false));
            player.setGameMode(GameType.SURVIVAL);
            player.setPermanentlyInvulnerable(true);
            player.teleportTo(level, x, y, z, java.util.Set.of(), 0, 0, true);
            player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
            player.setNoGravity(true);
            clients.add(this);
            online = true;
            events.clear();
            return this;
        }

        void leave() {
            server.getPlayerList().remove(player);
            clients.remove(this);
            online = false;
        }

        String drain() {
            var result = String.join(" ", events);
            events.clear();
            return result;
        }

        int stat(net.minecraft.resources.Identifier id) {
            return player.getStats().getValue(net.minecraft.stats.Stats.CUSTOM.get(id));
        }
    }

    static boolean loud;

    static String text(Component c) {
        var out = new StringBuilder(c.getContents() instanceof TranslatableContents t ? t.getKey()
            + (t.getArgs().length == 0 ? "" : List.of(t.getArgs()).toString()) : "'" + c.getString() + "'");
        for (var s : c.getSiblings()) out.append('|').append(text(s));
        return out.toString().replace(' ', '_');
    }

    static void events(String label) {
        for (var c : clients) if (!c.events.isEmpty()) dump.printf("%s %d %s %s%n", label, tick, c.name, c.drain());
    }

    static void quiet() {
        for (var c : clients) c.events.clear();
    }

    static void omen(Client c, net.minecraft.core.Holder<net.minecraft.world.effect.MobEffect> effect, int duration, int amplifier) {
        c.player.addEffect(new MobEffectInstance(effect, duration, amplifier));
    }

    static String effects(Client c) {
        var out = new ArrayList<String>();
        for (var e : c.player.getActiveEffects())
            out.add(BuiltInRegistries.MOB_EFFECT.getKey(e.getEffect().value()).getPath() + ":" + e.getAmplifier() + ":" + e.getDuration());
        java.util.Collections.sort(out);
        return out.toString().replace(" ", "");
    }

    // ---- villages ----

    static void clear(BlockPos pos) { world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState()); }

    /** Puts a point of interest down and, if asked, takes the ticket a villager would. */
    static void site(String block, BlockPos pos, boolean claimed) {
        site(world, block, pos, claimed);
    }

    static void site(ServerLevel level, String block, BlockPos pos, boolean claimed) {
        command("execute in " + level.dimension().identifier() + " run setblock " + pos.getX() + " " + pos.getY() + " " + pos.getZ() + " " + block);
        if (claimed && level.getPoiManager().take(t -> true, (t, p) -> p.equals(pos), pos, 1).isEmpty())
            throw new IllegalStateException("No ticket at " + pos + " for " + block);
    }

    static final String BED = "red_bed[facing=north,part=head]";

    static Mob add(EntityType<? extends Mob> type, double x, double y, double z) {
        var mob = type.create(world, EntitySpawnReason.COMMAND);
        mob.setPos(x, y, z);
        if (!world.addFreshEntity(mob)) throw new IllegalStateException("Not added");
        return mob;
    }

    /** A villager with nothing to do, so the village has somebody left to defend. */
    static Mob villager(double x, double z) {
        var v = add(EntityTypes.VILLAGER, x, -60, z);
        v.setNoAi(true);
        v.setPermanentlyInvulnerable(true);
        return v;
    }

    // ---- raids ----

    static CompoundTag raids() { return raids(world); }

    static CompoundTag raids(ServerLevel level) {
        return (CompoundTag) Raids.CODEC.encodeStart(level.registryAccess().createSerializationContext(NbtOps.INSTANCE), level.getRaids()).getOrThrow();
    }

    static List<Raider> raiders() {
        var out = new ArrayList<Raider>();
        for (var e : world.getAllEntities()) if (e instanceof Raider r && r.isAlive()) out.add(r);
        return out;
    }

    static CompoundTag save(Entity e) {
        var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
        e.save(output);
        return output.buildResult();
    }

    static String kind(Entity e) { return EntityType.getKey(e.getType()).getPath(); }

    static String at(Vec3 v) { return String.format(Locale.ROOT, "%.3f,%.3f,%.3f", v.x, v.y, v.z); }

    /** Ends everything so the next plot starts clean. */
    static void reset() throws Exception {
        for (var c : List.copyOf(clients)) c.leave();
        world.getGameRules().set(GameRules.RAIDS, false, server);
        for (int i = 0; i < 2; i++) step();
        world.getGameRules().set(GameRules.RAIDS, true, server);
        var gone = new ArrayList<Entity>();
        for (var e : world.getAllEntities()) gone.add(e);
        gone.forEach(Entity::discard);
        for (int i = 0; i < 2; i++) step();
        server.setDifficulty(Difficulty.NORMAL, true);
        dump.flush();
    }

    // ---- scenes ----
    static void life(String[] args) throws Exception { RaidLife.record(); }

    /** Generates and saves the chunks every other scene forces. Copy the world to skip that wait. */
    static void prepare(String[] args) throws Exception {
        force(world, Integer.parseInt(args[1]));
        server.saveAllChunks(false, true, false);
    }

    /** How far a village reaches from each kind of site, and which sites count. */
    static void village(String[] args) throws Exception {
        force(world, 9);
        var home = new BlockPos(8, -60, 8);
        for (String block : List.of(BED, "bell", "composter", "beehive", "lectern", "nether_portal", "lodestone", "lightning_rod", "bookshelf"))
            for (boolean claimed : new boolean[]{false, true}) {
                boolean villagePoi;
                try { site(block, home, claimed); } catch (IllegalStateException none) { dump.printf("site %s none%n", block); clear(home); continue; }
                step();
                villagePoi = world.isVillage(home);
                dump.printf("site %s %b %b%n", block.split("\\[")[0], claimed, villagePoi);
                clear(home);
                step();
            }
        site(BED, home, true);
        step();
        for (int d = 0; d <= 8; d++) for (int[] axis : new int[][]{{1,0,0},{-1,0,0},{0,1,0},{0,-1,0},{0,0,1},{1,0,1},{1,1,1}}) {
            var p = home.offset(16 * d * axis[0], 16 * d * axis[1], 16 * d * axis[2]);
            dump.printf("reach %d %d,%d,%d %b%n", d, axis[0], axis[1], axis[2], world.isVillage(p));
        }
        clear(home);
        step();
        dump.printf("broken %b%n", world.isVillage(home));
        reset();
    }

    /** Bad Omen, Raid Omen and everything that stops either. */
    static void omens(String[] args) throws Exception {
        force(world, 2);
        for (var key : List.of(Level.NETHER, Level.END)) if (List.of(args).contains(key.identifier().getPath().replace("the_", ""))) {
            var other = server.getLevel(key);
            ticking.add(other);
            force(other, 1);
        }
        for (int amplifier = 0; amplifier < 5; amplifier++) {
            var c = new Client("Drinker").join(world, 8.5, -60, 8.5);
            var bottle = new ItemStack(Items.OMINOUS_BOTTLE);
            bottle.set(net.minecraft.core.component.DataComponents.OMINOUS_BOTTLE_AMPLIFIER,
                new net.minecraft.world.item.component.OminousBottleAmplifier(amplifier));
            bottle.finishUsingItem(world, c.player);
            dump.printf("bottle %d %s%n", amplifier, effects(c));
            events("drink");
            c.leave();
            step();
        }
        // Plots: plain amplified unclaimed outside spectator creative adventure peaceful rule nether end milk-raid leave-village
        // leave-game peaceful-late rule-late spectator-late both death rejoin lost-village edge
        for (String plot : List.of(args).subList(1, args.length)) {
            reset();
            var level = plot.equals("nether") ? server.getLevel(Level.NETHER) : plot.equals("end") ? server.getLevel(Level.END) : world;
            var home = new BlockPos(8, level == world ? -60 : 70, 8);
            if (level != world) site(level, "stone", home.below(), false);
            site(level, BED, home, !plot.equals("unclaimed"));
            villager(12.5, 12.5);
            step();
            var spot = plot.equals("outside") ? new Vec3(8.5 + 16 * 6, -60, 8.5) : plot.equals("edge") ? new Vec3(63.5, -60, 40.5) : new Vec3(10.5, home.getY(), 8.5);
            var c = new Client("Carrier").join(level, spot.x, spot.y, spot.z);
            switch (plot) {
                case "spectator" -> c.player.setGameMode(GameType.SPECTATOR);
                case "creative" -> c.player.setGameMode(GameType.CREATIVE);
                case "adventure" -> c.player.setGameMode(GameType.ADVENTURE);
                case "peaceful" -> server.setDifficulty(Difficulty.PEACEFUL, true);
                case "rule" -> world.getGameRules().set(GameRules.RAIDS, false, server);
                default -> {}
            }
            step();
            quiet();
            long start = tick;
            int amplifier = plot.equals("amplified") ? 3 : 0;
            omen(c, MobEffects.BAD_OMEN, 6000, amplifier);
            dump.printf("plot %s%n", plot);
            String last = "";
            for (int t = 1; t <= 640; t++) {
                if (t == 100) switch (plot) {
                    case "milk-raid" -> c.player.removeAllEffects();
                    case "leave-village" -> c.player.teleportTo(level, 8.5 + 16 * 7, -60, 8.5, java.util.Set.of(), 0, 0, true);
                    case "leave-game" -> {
                        c.leave();
                        c = new Client("Carrier");
                    }
                    case "peaceful-late" -> server.setDifficulty(Difficulty.PEACEFUL, true);
                    case "rule-late" -> world.getGameRules().set(GameRules.RAIDS, false, server);
                    case "spectator-late" -> c.player.setGameMode(GameType.SPECTATOR);
                    case "both" -> omen(c, MobEffects.BAD_OMEN, 6000, 2);
                    case "death" -> { c.player.setPermanentlyInvulnerable(false); c.player.setHealth(0); c.player.die(world.damageSources().generic()); }
                    case "lost-village" -> clear(home);
                    case "rejoin" -> {
                        dump.printf("saved %s%n", playerData(c));
                        c.leave();
                        step();
                        c = new Client("Carrier");
                        rejoin(c);
                        dump.printf("loaded %s %s%n", effects(c), playerData(c));
                    }
                    default -> {}
                }
                step();
                if (t == 1) dump.printf("first %s %s%n", c.online ? effects(c) : "-", c.online ? playerData(c) : "-");
                for (var e : c.events) dump.printf("event %d %s%n", tick - start, e);
                c.events.clear();
                var now = c.online ? effects(c).replaceAll(":\\d+(?=[,\\]])", "") : "gone";
                if (!now.equals(last)) dump.printf("effects %d %s%n", tick - start, c.online ? effects(c) : "gone");
                last = now;
                var raids = raids(level).getListOrEmpty("raids");
                if (!raids.isEmpty()) {
                    dump.printf("raid %d %s trigger=%d%n", tick - start, raids, c.online ? c.stat(net.minecraft.stats.Stats.RAID_TRIGGER) : -1);
                    step();
                    dump.printf("raid %d %s%n", tick - start, raids(level).getListOrEmpty("raids"));
                    for (var e : c.events) dump.printf("event %d %s%n", tick - start, e);
                    break;
                }
            }
            dump.printf("end %s %d%n", plot, tick - start);
            if (level != world) for (var each : List.of(home)) level.setBlockAndUpdate(each, Blocks.AIR.defaultBlockState());
            clear(new BlockPos(8, -60, 8));
        }
    }

    /** Starts a raid the way a player does, skipping most of the omen's countdown. */
    static void start(Client c, int amplifier) throws Exception {
        omen(c, MobEffects.BAD_OMEN, 6000, amplifier);
        step();
        step();
        var held = c.player.getEffect(MobEffects.RAID_OMEN);
        if (held == null) throw new IllegalStateException("No Raid Omen");
        c.player.removeEffect(MobEffects.RAID_OMEN);
        omen(c, MobEffects.RAID_OMEN, 2, held.getAmplifier());
        for (int i = 0; i < 4 && raids().getListOrEmpty("raids").isEmpty(); i++) step();
        if (raids().getListOrEmpty("raids").isEmpty()) throw new IllegalStateException("No raid");
    }

    static CompoundTag raid() { return raids().getListOrEmpty("raids").getCompoundOrEmpty(0); }

    static String shown = "";

    /** Prints the saved raid when anything but its clocks changes. */
    static void watch(long start) {
        var now = raid();
        var full = now.toString();
        now.remove("ticks_active");
        int cooldown = now.getIntOr("cooldown_ticks", 0), after = now.getIntOr("post_raid_ticks", 0);
        now.putInt("cooldown_ticks", cooldown == 0 ? 0 : 1);
        now.putInt("post_raid_ticks", after == 0 ? 0 : 1);
        if (!now.toString().equals(shown)) dump.printf("raid %d %s%n", tick - start, full);
        shown = now.toString();
        for (var c : clients) {
            for (var e : c.events) {
                if (e.startsWith("bar=")) {
                    // Only the ends of a steady climb say anything.
                    float value = Float.parseFloat(e.substring(4));
                    boolean steady = c.last >= 0 && Math.abs(value - c.last - 1 / 300f) < 1e-5;
                    c.last = value;
                    if (steady) { c.climbing = true; continue; }
                    c.climbing = false;
                } else if (c.climbing) {
                    dump.printf("event %d %s climbed %s%n", tick - start, c.name, c.last);
                    c.climbing = false;
                }
                dump.printf("event %d %s %s%n", tick - start, c.name, e);
            }
            c.events.clear();
        }
    }

    static void members(long start) {
        for (var r : raiders()) dump.printf("member %d %s %s%n", tick - start, kind(r), save(r));
    }

    static void slay(LivingEntity victim, ServerPlayer killer) {
        victim.setInvulnerableTime(0);
        victim.hurtServer(world, killer == null ? world.damageSources().genericKill() : world.damageSources().playerAttack(killer), 100000);
    }

    /** One whole raid, watched by players at several distances. Args: difficulty, omen amplifier. */
    static void timeline(String[] args) throws Exception {
        force(world, 11);
        server.setDifficulty(Difficulty.valueOf(args[1].toUpperCase(Locale.ROOT)), true);
        var home = new BlockPos(8, -60, 8);
        site(BED, home, true);
        villager(12.5, 12.5);
        var hero = new Client("Hero").join(world, 10.5, -60, 8.5);
        for (int d : new int[]{60, 90, 95, 97, 110, 130}) new Client("At" + d).join(world, 8.5 + d, -60, 8.5);
        for (int i = 0; i < 5; i++) step();
        quiet();
        start(hero, Integer.parseInt(args[2]));
        long start = tick;
        watch(start);
        int waves = 0;
        long spawned = 0;
        for (int t = 1; t <= 6000; t++) {
            step();
            watch(start);
            var now = raiders();
            for (var r : now) r.setNoAi(true);
            if (raid().getIntOr("groups_spawned", 0) != waves) {
                waves = raid().getIntOr("groups_spawned", 0);
                spawned = tick;
                members(start);
            }
            if (!now.isEmpty() && tick - spawned >= 40 && (tick - spawned) % 10 == 0) {
                // One bite first, then the kill, to see what each does to the bar.
                var r = now.getFirst();
                dump.printf("slay %d %s%n", tick - start, kind(r));
                slay(r, hero.player);
            }
            if (raids().getListOrEmpty("raids").isEmpty()) break;
        }
        dump.printf("effects %d %s win=%d trigger=%d%n", tick - start, effects(hero), hero.stat(net.minecraft.stats.Stats.RAID_WIN), hero.stat(net.minecraft.stats.Stats.RAID_TRIGGER));
        dump.printf("raids %s%n", raids());
    }

    static String gear(Mob m) {
        var out = new StringBuilder();
        for (var slot : List.of(EquipmentSlot.MAINHAND, EquipmentSlot.HEAD)) {
            var stack = m.getItemBySlot(slot);
            if (stack.isEmpty()) continue;
            out.append('/').append(BuiltInRegistries.ITEM.getKey(stack.getItem()).getPath());
            for (var e : stack.getEnchantments().entrySet())
                out.append('+').append(e.getKey().unwrapKey().orElseThrow().identifier().getPath()).append(e.getIntValue());
        }
        return out.toString();
    }

    /**
     * Many raids' waves, driving only the raids' own clock. Args: raids per setting, then difficulty:amplifier pairs.
     * A third part, "late", gives the chunk its highest regional difficulty.
     */
    static void waves(String[] args) throws Exception {
        force(world, 11);
        var home = new BlockPos(8, -60, 8);
        for (var setting : List.of(args).subList(2, args.length)) {
            var parts = setting.split(":");
            server.setDifficulty(Difficulty.valueOf(parts[0].toUpperCase(Locale.ROOT)), true);
            boolean late = parts.length > 2;
            if (late) {
                command("time set 10000000");
                for (int x = -11; x <= 11; x++) for (int z = -11; z <= 11; z++) world.getChunk(x, z).setInhabitedTime(3600000);
            }
            site(BED, home, true);
            var c = new Client("Hero").join(world, 10.5, -60, 8.5);
            step();
            for (int sample = 0; sample < Integer.parseInt(args[1]); sample++) {
                omen(c, MobEffects.RAID_OMEN, 1, Integer.parseInt(parts[1]));
                // The omen remembers where it began.
                omen(c, MobEffects.BAD_OMEN, 100, Integer.parseInt(parts[1]));
                c.player.doTick();
                c.player.doTick();
                c.player.removeEffect(MobEffects.RAID_OMEN);
                omen(c, MobEffects.RAID_OMEN, 1, Integer.parseInt(parts[1]));
                c.player.doTick();
                c.player.doTick();
                var before = raid();
                if (before.isEmpty()) throw new IllegalStateException("No raid");
                int waves = 0;
                for (int t = 1; t <= 4000 && raid().getStringOr("status", "").equals("ongoing"); t++) {
                    world.getRaids().tick(world);
                    var groups = raid().getIntOr("groups_spawned", 0);
                    if (groups == waves) continue;
                    waves = groups;
                    var kinds = new TreeMap<String, Integer>();
                    var riders = new ArrayList<String>();
                    var leaders = new ArrayList<String>();
                    var arms = new ArrayList<String>();
                    Vec3 where = null;
                    for (var r : raiders()) {
                        kinds.merge(kind(r), 1, Integer::sum);
                        if (r.getVehicle() != null) riders.add(kind(r) + ">" + kind(r.getVehicle()));
                        if (r.isPatrolLeader()) leaders.add(kind(r));
                        arms.add(kind(r) + gear(r));
                        where = r.position();
                        if (r.getWave() != waves) throw new IllegalStateException("Wave");
                    }
                    dump.printf("wave %s %d %d/%d %s riders=%s leaders=%s at=%s%n", setting, sample, waves, before.getIntOr("group_count", 0),
                        kinds.toString().replace(" ", ""), riders.toString().replace(" ", ""), leaders.toString().replace(" ", ""), at(where));
                    dump.printf("gear %s %d %s%n", setting, waves, String.join(" ", arms));
                    for (var r : raiders()) { r.stopRiding(); slay(r, c.player); }
                }
                dump.printf("end %s %d %s%n", setting, sample, raid().getStringOr("status", ""));
                world.getGameRules().set(GameRules.RAIDS, false, server);
                world.getRaids().tick(world);
                world.getRaids().tick(world);
                world.getGameRules().set(GameRules.RAIDS, true, server);
                var gone = new ArrayList<Entity>();
                for (var e : world.getAllEntities()) if (!(e instanceof ServerPlayer)) gone.add(e);
                gone.forEach(Entity::discard);
                c.player.removeAllEffects();
                c.events.clear();
            }
            c.leave();
            clear(home);
            step();
            dump.flush();
        }
    }

    static final BlockPos HOME = new BlockPos(8, -60, 8);

    static long begin;

    static Client open(int amplifier) throws Exception {
        reset();
        site(BED, HOME, true);
        var hero = new Client("Hero").join(world, 10.5, -60, 8.5);
        step();
        quiet();
        start(hero, amplifier);
        begin = tick;
        shown = "";
        hero.last = -1;
        watch(begin);
        return hero;
    }

    static void run(int ticks) throws Exception {
        for (int i = 0; i < ticks; i++) {
            step();
            for (var r : raiders()) r.setNoAi(true);
            watch(begin);
        }
    }

    /** A raider that may join, as one found in the wild. */
    static Mob volunteer(EntityType<? extends Raider> type, double x, double z) {
        var mob = add(type, x, -60, z);
        ((Raider) mob).setCanJoinRaid(true);
        return mob;
    }

    /** Runs to the next wave. */
    static void wave() throws Exception {
        int before = raid().getIntOr("groups_spawned", 0);
        for (int i = 0; i < 400 && raid().getIntOr("groups_spawned", 0) == before; i++) run(1);
        if (raid().getIntOr("groups_spawned", 0) == before) throw new IllegalStateException("No wave");
    }

    static String raiderRow(Raider r) {
        var n = save(r);
        return kind(r) + " raid=" + n.getIntOr("RaidId", -1) + " wave=" + n.getIntOr("Wave", -1) + " leader=" + n.getBooleanOr("PatrolLeader", false)
            + " patrolling=" + n.getBooleanOr("Patrolling", false) + " join=" + n.getBooleanOr("CanJoinRaid", false) + " persist="
            + n.getBooleanOr("PersistenceRequired", false) + " at=" + at(r.position()) + " hp=" + r.getHealth() + " glow=" + r.isCurrentlyGlowing() + " gear=" + gear(r);
    }

    static void rows(String label) {
        for (var r : raiders()) dump.printf("%s %d %s%n", label, tick - begin, raiderRow(r));
    }

    /** Every way a raid ends, and what moves or changes it meanwhile. */
    static void endings(String[] args) throws Exception {
        force(world, 11);
        for (String plot : List.of(args).subList(1, args.length)) {
            dump.printf("plot %s%n", plot);
            var hero = open(plot.equals("absorb") ? 1 : 0);
            switch (plot) {
                case "early-loss" -> { run(50); clear(HOME); run(50); }
                case "loss" -> { wave(); run(50); clear(HOME); run(700); rows("after"); }
                case "loss-later" -> {
                    wave();
                    for (var r : raiders()) slay(r, hero.player);
                    run(50);
                    clear(HOME);
                    run(700);
                }
                case "peaceful" -> { wave(); run(30); server.setDifficulty(Difficulty.PEACEFUL, true); run(50); }
                case "peaceful-early" -> { run(50); server.setDifficulty(Difficulty.PEACEFUL, true); run(50); }
                case "difficulty" -> { run(50); server.setDifficulty(Difficulty.HARD, true); wave(); run(5); rows("hard"); }
                case "rule" -> { wave(); run(30); world.getGameRules().set(GameRules.RAIDS, false, server); run(50); rows("after"); }
                case "names" -> {
                    wave();
                    while (raiders().size() > 4) slay(raiders().getLast(), hero.player);
                    for (int left = 4; left > 0; left--) {
                        dump.printf("left %d %d%n", tick - begin, raiders().size());
                        run(45);
                        slay(raiders().getLast(), hero.player);
                    }
                    run(45);
                }
                case "health" -> {
                    wave();
                    run(10);
                    var r = raiders().getFirst();
                    r.setHealth(10);
                    run(45);
                    r.setHealth(24);
                    run(45);
                    r.setInvulnerableTime(0);
                    r.hurtServer(world, world.damageSources().playerAttack(hero.player), 5);
                    run(45);
                    // Losing one with no damage at all.
                    r.discard();
                    run(45);
                    var other = raiders().getFirst();
                    other.setInvulnerableTime(0);
                    other.hurtServer(world, world.damageSources().genericKill(), 1000);
                    run(45);
                }
                case "captain" -> {
                    // Does another raider take the banner's place in the raid when the captain dies?
                    wave();
                    run(10);
                    for (var r : raiders()) if (r.isPatrolLeader()) { slay(r, null); break; }
                    run(45);
                    rows("after");
                    for (var e : world.getAllEntities()) if (e instanceof net.minecraft.world.entity.item.ItemEntity item)
                        dump.printf("item %s %d%n", BuiltInRegistries.ITEM.getKey(item.getItem().getItem()), item.getItem().getCount());
                }
                case "join" -> {
                    wave();
                    run(10);
                    for (int d : new int[]{10, 30, 60, 90, 95, 97, 111, 113}) {
                        for (var type : List.of(EntityTypes.PILLAGER, EntityTypes.WITCH, EntityTypes.ILLUSIONER)) {
                            var mob = type.create(world, d == 10 ? EntitySpawnReason.PATROL : EntitySpawnReason.COMMAND);
                            mob.setPos(8.5 - d, -60, 8.5);
                            mob.finalizeSpawn(world, world.getCurrentDifficultyAt(mob.blockPosition()), d == 10 ? EntitySpawnReason.PATROL : EntitySpawnReason.NATURAL, null);
                            world.addFreshEntity(mob);
                        }
                    }
                    var unable = EntityTypes.PILLAGER.create(world, EntitySpawnReason.COMMAND);
                    unable.setPos(8.5, -60, 38.5);
                    unable.setCanJoinRaid(false);
                    world.addFreshEntity(unable);
                    for (int i = 0; i < 45; i++) {
                        step();
                        watch(begin);
                    }
                    rows("joined");
                }
                case "join-between" -> {
                    // Raiders that turn up during the first countdown or between waves.
                    var early = volunteer(EntityTypes.PILLAGER, 30.5, 8.5);
                    for (int i = 0; i < 45; i++) { step(); watch(begin); }
                    rows("countdown");
                    early.discard();
                    wave();
                    for (var r : raiders()) slay(r, hero.player);
                    run(5);
                    volunteer(EntityTypes.PILLAGER, 30.5, 8.5);
                    for (int i = 0; i < 45; i++) { step(); watch(begin); }
                    rows("between");
                    for (var r : raiders()) slay(r, hero.player);
                    run(5);
                }
                case "join-alone" -> {
                    // One at a time, so nobody already in the raid can bring them along.
                    wave();
                    run(10);
                    var first = raiders();
                    for (int d : new int[]{60, 90, 95, 97, 105, 111, 115, 130}) {
                        var mob = volunteer(EntityTypes.PILLAGER, 8.5 + d, 8.5);
                        mob.setNoAi(true);
                        run(45);
                        dump.printf("alone %d %s%n", d, raiderRow((Raider) mob));
                        mob.discard();
                    }
                }
                case "recruit" -> {
                    // Out of the raid's own reach, only another raider can bring one in.
                    wave();
                    run(10);
                    var first = raiders();
                    for (var r : first) if (r != first.getFirst()) r.discard();
                    var member = first.getFirst();
                    int k = 0;
                    for (int d : new int[]{6, 14, 17, 20}) for (boolean up : new boolean[]{false, true}) {
                        member.setNoAi(false);
                        var mob = volunteer(EntityTypes.PILLAGER, 108.5 + (up ? 0 : d), 8.5);
                        if (up) mob.setPos(108.5, -60 + d, 8.5);
                        mob.setNoAi(true);
                        int joined = -1;
                        for (int i = 0; i < 200 && joined < 0; i++) {
                            member.setPos(108.5, -60, 8.5);
                            step();
                            mob.setPos(108.5 + (up ? 0 : d), up ? -60 + d : -60, 8.5);
                            if (save(mob).getIntOr("RaidId", -1) >= 0) joined = i;
                        }
                        dump.printf("recruit %d %b %d%n", d, up, joined);
                        mob.discard();
                    }
                    quiet();
                }
                case "stray" -> {
                    wave();
                    run(10);
                    int d = 100;
                    for (var r : raiders()) { r.setPos(8.5 + d, -60, 8.5); d += 5; }
                    rows("moved");
                    run(100);
                    rows("after");
                }
                case "absorb" -> {
                    var other = new Client("Other").join(world, 20.5, -60, 8.5);
                    run(20);
                    for (int amplifier : new int[]{0, 1, 4}) {
                        omen(other, MobEffects.BAD_OMEN, 6000, amplifier);
                        step();
                        step();
                        dump.printf("other %d %s%n", tick - begin, effects(other));
                        if (!other.player.hasEffect(MobEffects.RAID_OMEN)) continue;
                        int held = other.player.getEffect(MobEffects.RAID_OMEN).getAmplifier();
                        other.player.removeEffect(MobEffects.RAID_OMEN);
                        omen(other, MobEffects.RAID_OMEN, 2, held);
                        run(5);
                        dump.printf("other %d %s trigger=%d%n", tick - begin, effects(other), other.stat(net.minecraft.stats.Stats.RAID_TRIGGER));
                        other.player.removeAllEffects();
                    }
                    wave();
                    omen(other, MobEffects.BAD_OMEN, 6000, 4);
                    step();
                    step();
                    dump.printf("started %d %s%n", tick - begin, effects(other));
                }
                case "absorb-started" -> {
                    wave();
                    var other = new Client("Other").join(world, 20.5, -60, 8.5);
                    run(20);
                    start(other, 2);
                    run(5);
                    dump.printf("other %d %s trigger=%d%n", tick - begin, effects(other), other.stat(net.minecraft.stats.Stats.RAID_TRIGGER));
                }
                case "horn" -> {
                    for (int k = 0; k < 24; k++) {
                        double a = Math.PI * 2 * k / 24, r = 110 + (k % 4) * 8;
                        new Client("R" + k).join(world, 8.5 + Math.cos(a) * r, -60, 8.5 + Math.sin(a) * r);
                    }
                    run(5);
                    quiet();
                    wave();
                    for (var r : raiders()) { dump.printf("spawn %s%n", at(r.position())); break; }
                    for (var c : clients) dump.printf("listener %s %s%n", c.name, at(c.player.position()));
                }
                case "expiry" -> {
                    wave();
                    var r = raiders();
                    for (int i = 0; i < 47000; i++) world.getRaids().tick(world);
                    watch(begin);
                    for (int i = 0; i < 3000 && !raid().isEmpty(); i++) { world.getRaids().tick(world); watch(begin); }
                    rows("after");
                }
                case "asleep", "asleep-wave" -> {
                    // Everybody leaves and the village unloads, in the countdown or with a wave in the field.
                    if (plot.equals("asleep")) run(50); else { wave(); run(10); }
                    hero.player.teleportTo(world, 2000.5, -60, 8.5, java.util.Set.of(), 0, 0, true);
                    for (int x = -11; x <= 11; x++) for (int z = -11; z <= 11; z++) world.setChunkForced(x, z, false);
                    dump.printf("gone %d%n", tick - begin);
                    for (int i = 0; i < 200; i++) {
                        step();
                        watch(begin);
                        if (i % 20 == 19) dump.printf("away %d ticks=%d cooldown=%d loaded=%b total=%.1f raiders=%d%n", tick - begin, raid().getLongOr("ticks_active", -1),
                            raid().getIntOr("cooldown_ticks", -1), world.hasChunk(0, 0), raid().getFloatOr("total_health", -1), raiders().size());
                    }
                    force(world, 11);
                    dump.printf("back %d ticks=%d raiders=%d%n", tick - begin, raid().getLongOr("ticks_active", -1), raiders().size());
                    hero.player.teleportTo(world, 10.5, -60, 8.5, java.util.Set.of(), 0, 0, true);
                    run(45);
                    rows("back");
                    dump.printf("raids %s%n", raids());
                }
                case "unload", "unload-near", "unload-wave", "unload-apart" -> {
                    // The chunks go for good, unlike in the plots above, and come back later. One
                    // player leaves, or both stand in range but too far off to keep the village in. Apart,
                    // one goes for good while it sleeps and another turns up.
                    if (!plot.equals("unload")) travel(hero, 98.5, 8.5);
                    var other = new Client("Other").join(world, 98.5, -60, 12.5);
                    travel(other, 98.5, 12.5);
                    if (plot.equals("unload-wave")) wave();
                    // Just after the bar has been refreshed.
                    while (raid().getLongOr("ticks_active", -1) % 20 != 1 || raid().getLongOr("ticks_active", -1) < 40) run(1);
                    if (plot.equals("unload")) travel(hero, 2000.5, 8.5);
                    for (int x = -11; x <= 11; x++) for (int z = -11; z <= 11; z++) world.setChunkForced(x, z, false);
                    dump.printf("gone %d%n", tick - begin);
                    String state = "";
                    for (int i = 0; i < 400; i++) {
                        if (i == 100 && plot.equals("unload-apart")) {
                            travel(hero, 2000.5, 8.5);
                            travel(new Client("Late").join(world, 98.5, -60, 4.5), 98.5, 4.5);
                        }
                        if (i == 200) {
                            for (int x = -11; x <= 11; x++) for (int z = -11; z <= 11; z++) world.setChunkForced(x, z, true);
                            if (plot.equals("unload")) travel(hero, 10.5, 8.5);
                            dump.printf("back %d%n", tick - begin);
                        }
                        settle();
                        step();
                        watch(begin);
                        var now = "loaded=" + world.hasChunk(0, 0) + " ticking=" + world.shouldTickBlocksAt(ChunkPos.pack(0, 0)) + " raiders=" + raiders().size();
                        if (!now.equals(state) || i % 50 == 0) dump.printf("centre %d ticks=%d cooldown=%d %s%n", tick - begin,
                            raid().getLongOr("ticks_active", -1), raid().getIntOr("cooldown_ticks", -1), now);
                        state = now;
                    }
                    force(world, 11);
                }
                case "expiry-countdown" -> {
                    for (int i = 0; i < 200; i++) world.getRaids().tick(world);
                    watch(begin);
                    run(5);
                }
                case "watchers" -> {
                    // Who sees the bar as they come, go, die, change mode and leave.
                    var other = new Client("Other").join(world, 200.5, -60, 8.5);
                    run(45);
                    for (double x : new double[]{100, 104.4, 104.6, 105, 60}) {
                        other.player.teleportTo(world, x, -60, 8.5, java.util.Set.of(), 0, 0, true);
                        dump.printf("moved %d %s%n", tick - begin, x);
                        run(25);
                    }
                    other.player.setGameMode(GameType.SPECTATOR);
                    dump.printf("spectator %d%n", tick - begin);
                    run(25);
                    other.player.setGameMode(GameType.SURVIVAL);
                    other.leave();
                    other = new Client("Other").join(world, 20.5, -60, 8.5);
                    dump.printf("rejoined %d%n", tick - begin);
                    run(25);
                    other.player.teleportTo(world, 8.5, 90, 8.5, java.util.Set.of(), 0, 0, true);
                    dump.printf("high %d%n", tick - begin);
                    run(25);
                }
                case "heroes" -> {
                    // Who is thanked: helpers who left, died, watch as spectators or stood too far away.
                    var players = new HashMap<String, Client>();
                    for (var name : List.of("Far", "Spectator", "Watcher", "Gone", "Helper")) players.put(name, new Client(name).join(world, 20.5, -60, 8.5));
                    for (int w = 0; w < 5; w++) {
                        wave();
                        run(3);
                        int k = 0;
                        var names = List.of("Far", "Spectator", "Gone", "Helper", "Hero");
                        for (var r : raiders()) {
                            var name = names.get(k++ % names.size());
                            slay(r, name.equals("Hero") ? hero.player : players.get(name).player);
                        }
                        if (w == 3) players.get("Gone").leave();
                        if (w == 4) {
                            players.get("Far").player.teleportTo(world, 168.5, -60, 8.5, java.util.Set.of(), 0, 0, true);
                            players.get("Spectator").player.setGameMode(GameType.SPECTATOR);
                        }
                    }
                    run(60);
                    for (var c : clients) dump.printf("hero %s %s win=%d%n", c.name, effects(c), c.stat(net.minecraft.stats.Stats.RAID_WIN));
                }
                default -> throw new IllegalArgumentException(plot);
            }
            dump.printf("end %s %d%n", plot, tick - begin);
            clear(HOME);
            dump.flush();
        }
        reset();
    }

    /** Where the raid goes when its village shrinks, and how sites weigh on its centre. */
    static void centres(String[] args) throws Exception {
        force(world, 11);
        var sets = List.of(
            List.of(new BlockPos(8, -60, 8), new BlockPos(20, -60, 8)),
            List.of(new BlockPos(8, -60, 8), new BlockPos(20, -58, 9), new BlockPos(-5, -60, 30)),
            List.of(new BlockPos(8, -60, 8), new BlockPos(70, -60, 8)),
            List.of(new BlockPos(8, -60, 8), new BlockPos(74, -60, 8), new BlockPos(75, -60, 8)),
            List.of(new BlockPos(8, -60, 8), new BlockPos(72, -60, 8)),
            List.of(new BlockPos(8, -60, 8), new BlockPos(73, -60, 8)),
            List.of(new BlockPos(8, -60, 8), new BlockPos(55, -60, 55)),
            List.of(new BlockPos(8, -60, 8), new BlockPos(52, -60, 52)),
            List.of(new BlockPos(-8, -60, -8), new BlockPos(-9, -60, -20), new BlockPos(-30, -50, -7)));
        for (var set : sets) for (boolean others : new boolean[]{false, true}) {
            reset();
            for (var p : set) site(BED, p, true);
            // Beds nobody has claimed must not count.
            var free = new BlockPos(30, -60, 40);
            if (others) site(BED, free, false);
            var c = new Client("Hero").join(world, set.getFirst().getX() + 0.5, -60, set.getFirst().getZ() + 0.5);
            step();
            start(c, 0);
            dump.printf("centre %b %s %s%n", others, set.stream().map(BlockPos::toShortString).toList().toString().replace(" ", ""), raid().get("center"));
            for (var p : set) clear(p);
            clear(free);
        }
        for (int d : new int[]{16, 24, 32, 40, 48, 64, 80, 96, 112, 128}) for (int[] axis : new int[][]{{1, 0}, {-1, 0}, {1, 1}}) {
            reset();
            var first = new BlockPos(8, -60, 8);
            var second = first.offset(d * axis[0], 0, d * axis[1]);
            site(BED, first, true);
            var c = new Client("Hero").join(world, 8.5, -60, 8.5);
            step();
            start(c, 0);
            site(BED, second, true);
            for (int i = 0; i < 5; i++) step();
            var before = raid().get("center");
            clear(first);
            var trail = new ArrayList<String>();
            for (int i = 0; i < 25; i++) {
                step();
                var now = raid().getStringOr("status", "gone") + raid().get("center");
                if (trail.isEmpty() || !trail.getLast().endsWith(now)) trail.add(i + ":" + now);
            }
            dump.printf("move %d %d,%d %s %s%n", d, axis[0], axis[1], before, trail.toString().replace(" ", ""));
            clear(second);
        }
        reset();
    }

    static void fill(int x0, int y0, int z0, int x1, int y1, int z1, net.minecraft.world.level.block.state.BlockState state) {
        for (int x = x0; x <= x1; x++) for (int y = y0; y <= y1; y++) for (int z = z0; z <= z1; z++)
            world.setBlock(new BlockPos(x, y, z), state, 18);
    }

    /**
     * Where the first wave lands on different ground. Args: raids per layout, then layouts. Each layout runs from
     * whatever the last one left, so give each its own process.
     */
    static void spawns(String[] args) throws Exception {
        for (var layout : List.of(args).subList(2, args.length)) {
            var parts = layout.split(":");
            int radius = parts[0].equals("near") ? Integer.parseInt(parts[1]) : 11;
            force(world, radius);
            var ring = new ArrayList<BlockPos>();
            if (List.of("water", "leaves", "slab", "snow", "tall", "pit", "roof", "sea").contains(parts[0])) {
                int from = Integer.parseInt(parts[1]), to = Integer.parseInt(parts[2]);
                for (int x = -125; x <= 125; x++) for (int z = -125; z <= 125; z++) {
                    double d = Math.hypot(x, z);
                    if (d >= from && d <= to) ring.add(new BlockPos(8 + x, -61, 8 + z));
                }
                for (var p : ring) switch (parts[0]) {
                    case "water", "sea" -> world.setBlock(p, Blocks.WATER.defaultBlockState(), 18);
                    case "leaves" -> world.setBlock(p, Blocks.OAK_LEAVES.defaultBlockState(), 18);
                    case "slab" -> world.setBlock(p, Blocks.STONE_SLAB.defaultBlockState(), 18);
                    case "snow" -> world.setBlock(p.above(), Blocks.SNOW.defaultBlockState(), 18);
                    case "tall" -> world.setBlock(p.above(), Blocks.STONE.defaultBlockState(), 18);
                    case "roof" -> world.setBlock(p.above(10), Blocks.GLASS.defaultBlockState(), 18);
                    default -> {}
                }
            }
            site(BED, HOME, true);
            // The edge of the world this far east of the village.
            if (parts[0].equals("border")) {
                command("worldborder center " + (8 + Integer.parseInt(parts[1]) - 250) + " 8");
                command("worldborder set 500");
            }
            if (parts[0].equals("claims")) {
                // Claims on a ring stretch the village out to where the wave would land.
                int at = Integer.parseInt(parts[1]);
                for (int k = 0; k < 40; k++) site("bell", new BlockPos(8 + (int) (Math.cos(k * Math.PI / 20) * at), -60, 8 + (int) (Math.sin(k * Math.PI / 20) * at)), true);
            }
            if (parts[0].equals("town"))
                for (int x = -112; x <= 112; x += 32) for (int z = -112; z <= 112; z += 32) site("bell", new BlockPos(8 + x, -60, 8 + z), true);
            step();
            for (int sample = 0; sample < Integer.parseInt(args[1]); sample++) {
                var c = new Client("Hero").join(world, 10.5, -60, 8.5);
                start(c, 0);
                var centre = raid().get("center");
                int waited = 0;
                while (raid().getIntOr("groups_spawned", 0) == 0 && raid().getStringOr("status", "gone").equals("ongoing") && waited < 1500) {
                    world.getRaids().tick(world);
                    waited++;
                }
                var spots = new ArrayList<String>();
                for (var r : raiders()) spots.add(at(r.position()));
                dump.printf("spot %s %d waited=%d cooldown=%d %s centre=%s %s%n", layout, sample, waited, raid().getIntOr("cooldown_ticks", -1),
                    raid().getStringOr("status", "gone"), centre, spots.toString().replace(" ", ""));
                c.leave();
                world.getGameRules().set(GameRules.RAIDS, false, server);
                world.getRaids().tick(world);
                world.getRaids().tick(world);
                world.getGameRules().set(GameRules.RAIDS, true, server);
                raiders().forEach(Entity::discard);
            }
            dump.flush();
        }
    }

    /** Lets a wave land only while the countdown stands at one value, to show the ticks that look for a spot. */
    static void picks(String[] args) throws Exception {
        force(world, 11);
        for (int x = -120; x <= 120; x++) for (int z = -120; z <= 120; z++)
            if (Math.hypot(x, z) >= 3) world.setBlock(new BlockPos(8 + x, -61, 8 + z), Blocks.WATER.defaultBlockState(), 18);
        site(BED, HOME, true);
        step();
        var ring = new ArrayList<BlockPos>();
        for (int x = -112; x <= 112; x++) for (int z = -112; z <= 112; z++) {
            double d = Math.hypot(x, z);
            if (d >= 60 && d <= 112) ring.add(new BlockPos(8 + x, -61, 8 + z));
        }
        for (int open = Integer.parseInt(args[1]); open >= Integer.parseInt(args[2]); open--) {
            var c = new Client("Hero").join(world, 10.5, -60, 8.5);
            start(c, 0);
            int waited = 0;
            while (raid().getIntOr("groups_spawned", 0) == 0 && raid().getStringOr("status", "gone").equals("ongoing") && waited < 700) {
                boolean now = raid().getIntOr("cooldown_ticks", -1) == open;
                if (now) for (var p : ring) world.setBlock(p, Blocks.STONE.defaultBlockState(), 18);
                world.getRaids().tick(world);
                if (now) for (var p : ring) world.setBlock(p, Blocks.WATER.defaultBlockState(), 18);
                waited++;
                if (waited > 290 && open == Integer.parseInt(args[1])) dump.printf("late %d %s%n", waited, raid());
            }
            var r = raiders();
            dump.printf("pick %d waited=%d cooldown=%d %s %s%n", open, waited, raid().getIntOr("cooldown_ticks", -1), raid().getStringOr("status", "gone"),
                r.isEmpty() ? "none" : at(r.getFirst().position()));
            c.leave();
            world.getGameRules().set(GameRules.RAIDS, false, server);
            world.getRaids().tick(world);
            world.getRaids().tick(world);
            world.getGameRules().set(GameRules.RAIDS, true, server);
            raiders().forEach(Entity::discard);
            dump.flush();
        }
    }

    /**
     * The only ground a wave can land on unloads after it has been picked, and other ground turns up in the west.
     * Args: how much of the countdown is left as it goes.
     */
    static void vanish(String[] args) throws Exception {
        force(world, 11);
        for (int x = -120; x <= 120; x++) for (int z = -120; z <= 120; z++)
            if (Math.hypot(x, z) >= 3) world.setBlock(new BlockPos(8 + x, -61, 8 + z), Blocks.WATER.defaultBlockState(), 18);
        for (int x = 80; x <= 112; x++) for (int z = -60; z <= 60; z++) world.setBlock(new BlockPos(8 + x, -61, 8 + z), Blocks.STONE.defaultBlockState(), 18);
        open(0);
        int gone = Integer.parseInt(args[1]);
        while (raid().getIntOr("cooldown_ticks", 0) > gone) run(1);
        for (int x = 5; x <= 11; x++) for (int z = -11; z <= 11; z++) world.setChunkForced(x, z, false);
        for (int x = -112; x <= -10; x++) for (int z = -60; z <= 60; z++) world.setBlock(new BlockPos(8 + x, -61, 8 + z), Blocks.STONE.defaultBlockState(), 18);
        for (int i = 0; i < gone + 5; i++) {
            settle();
            step();
            watch(begin);
            if (i % 20 == 0) dump.printf("east %d %b%n", tick - begin, world.hasChunk(6, 0));
            for (var e : world.getAllEntities()) if (e instanceof Raider) { dump.printf("landed %d %s%n", tick - begin, at(e.position())); i = gone + 5; break; }
        }
        dump.printf("end %d raiders=%d %s%n", tick - begin, raiders().size(), raid());
    }

    static String mind(Mob m) {
        var target = m.getTarget();
        var going = m.getNavigation().getTargetPos();
        return String.format(Locale.ROOT, "%s#%d at=%s to=%s speed=%.3f target=%s", kind(m), m.getId(), at(m.position()),
            m.getNavigation().isDone() ? "-" : going == null ? "?" : going.getX() + "," + going.getY() + "," + going.getZ(),
            m.getMoveControl().getSpeedModifier(), target == null ? "-" : kind(target));
    }

    /**
     * Raiders with their minds on, nobody to fight. Args: difficulty, wave to watch, ticks, extra beds as x,z.
     */
    static void march(String[] args) throws Exception {
        force(world, 11);
        server.setDifficulty(Difficulty.valueOf(args[1].toUpperCase(Locale.ROOT)), true);
        site(BED, HOME, true);
        for (var bed : List.of(args).subList(4, args.length)) {
            var c = bed.split(",");
            site(BED, new BlockPos(Integer.parseInt(c[0]), -60, Integer.parseInt(c[1])), true);
        }
        var hero = new Client("Hero").join(world, 10.5, -60, 8.5);
        step();
        start(hero, 0);
        begin = tick;
        hero.player.setGameMode(GameType.SPECTATOR);
        for (int w = 1; w < Integer.parseInt(args[2]); w++) {
            wave();
            raiders().forEach(r -> { r.stopRiding(); slay(r, null); });
        }
        int before = raid().getIntOr("groups_spawned", 0);
        while (raid().getIntOr("groups_spawned", 0) == before) step();
        long from = tick;
        for (int t = 0; t <= Integer.parseInt(args[3]); t++) {
            if (t < 5 || t % 10 == 0) for (var r : raiders()) dump.printf("mind %d %s%n", tick - from, mind(r));
            step();
        }
        rows("end");
    }

    /**
     * The beds one raider sets out for. It is put back each time it picks one. Args: ticks, where it stands, then
     * claimed beds, all as x,z from the first bed, where the raid is centred.
     */
    static void tour(String[] args) throws Exception {
        force(world, 11);
        var hero = open(0);
        hero.player.setGameMode(GameType.SPECTATOR);
        var beds = new ArrayList<BlockPos>();
        for (var bed : List.of(args).subList(3, args.length)) {
            var c = bed.split(",");
            beds.add(HOME.offset(Integer.parseInt(c[0]), 0, Integer.parseInt(c[1])));
            site(BED, beds.getLast(), true);
            dump.printf("bed %s%n", bed);
        }
        wave();
        var stand = args[2].split(",");
        var spot = new Vec3(8.5 + Integer.parseInt(stand[0]), -60, 11.5 + Integer.parseInt(stand[1]));
        var kept = reserve();
        kept.setNoAi(true);
        var r = (Raider) volunteer(EntityTypes.PILLAGER, spot.x, spot.z);
        for (int i = 0; i < 25; i++) { r.setPos(spot); step(); kept.setNoAi(true); }
        dump.printf("stand %s%n", args[2]);
        dump.printf("centre %s %s%n", raid().get("center"), raiderRow(r));
        var picks = new TreeMap<String, Integer>();
        for (int t = 0; t < Integer.parseInt(args[1]); t++) {
            step();
            var to = r.getNavigation().getTargetPos();
            if (r.getNavigation().isDone() || to == null) continue;
            picks.merge((to.getX() - 8) + "," + (to.getZ() - 8) + String.format(Locale.ROOT, "@%.2f", r.getMoveControl().getSpeedModifier()), 1, Integer::sum);
            r.getNavigation().stop();
            r.setPos(spot);
        }
        for (var pick : picks.entrySet()) dump.printf("pick %s %d%n", pick.getKey(), pick.getValue());
        // What it does as the bed it is walking to goes.
        for (int k = 0; k < 6; k++) {
            r.getNavigation().stop();
            r.setPos(spot);
            BlockPos bed = null;
            for (int i = 0; i < 400 && bed == null; i++) {
                step();
                var to = r.getNavigation().getTargetPos();
                // It walks to the top of the bed.
                if (!r.getNavigation().isDone() && to != null && to.distSqr(r.blockPosition()) > 64
                    && world.getBlockState(to.below()).is(net.minecraft.tags.BlockTags.BEDS)) bed = to.below();
            }
            if (bed == null) { dump.printf("lost none %s %s%n", mind(r), raid()); break; }
            for (int i = 0; i < 5; i++) step();
            clear(bed);
            var trail = new ArrayList<String>();
            for (int i = 0; i < 100; i++) {
                step();
                var now = r.getNavigation().isDone() ? "-" : (r.getNavigation().getTargetPos().getX() - 8) + "," + (r.getNavigation().getTargetPos().getZ() - 8);
                if (trail.isEmpty() || !trail.getLast().endsWith(":" + now)) trail.add(i + ":" + now);
            }
            dump.printf("lost %d,%d %s%n", bed.getX() - 8, bed.getZ() - 8, trail);
            site(BED, bed, true);
        }
    }

    /** Which chunks stay in once nobody is near and nothing is forced: during a raid, then without one. */
    static void held(String[] args) throws Exception {
        force(world, 11);
        open(0);
        for (var c : clients) travel(c, 2000.5, 8.5);
        for (int x = -11; x <= 11; x++) for (int z = -11; z <= 11; z++) world.setChunkForced(x, z, false);
        for (int t = 1; t <= 700; t++) {
            settle();
            step();
            if (t == 400) world.getGameRules().set(GameRules.RAIDS, false, server);
            if (t % 50 != 0) continue;
            int loaded = 0, blocks = 0, entities = 0;
            for (int x = -13; x <= 13; x++) for (int z = -13; z <= 13; z++) {
                if (world.hasChunk(x, z)) loaded++;
                if (world.shouldTickBlocksAt(ChunkPos.pack(x, z))) blocks++;
                if (world.areEntitiesActuallyLoadedAndTicking(new ChunkPos(x, z))) entities++;
            }
            dump.printf("held %d raids=%d loaded=%d blocks=%d entities=%d centre=%b ticks=%d waves=%d%n", t, raids().getListOrEmpty("raids").size(), loaded, blocks,
                entities, world.hasChunk(0, 0), raid().getLongOr("ticks_active", -1), raid().getIntOr("groups_spawned", -1));
        }
    }

    /**
     * How long raiders stay members, and stay at all, once the raid is over or they are in another dimension.
     * Args: ticks, then any of on over lost nether, with -still for raiders without their minds and -reload for ones
     * put back from what was saved of them.
     */
    static void leavers(String[] args) throws Exception {
        force(world, 11);
        var nether = server.getLevel(Level.NETHER);
        ticking.add(nether);
        force(nether, 1);
        for (String plot : List.of(args).subList(2, args.length)) {
            open(0);
            wave();
            boolean still = plot.endsWith("still");
            dump.printf("plot %s raiders=%d%n", plot, raiders().size());
            var group = new ArrayList<Entity>(raiders());
            if (plot.startsWith("nether")) {
                var moved = new ArrayList<Entity>();
                for (var r : group) moved.add(r.teleport(new net.minecraft.world.level.portal.TeleportTransition(nether, new Vec3(8.5, 100, 8.5),
                    Vec3.ZERO, 0, 0, net.minecraft.world.level.portal.TeleportTransition.DO_NOTHING)));
                group = moved;
            }
            if (plot.startsWith("over")) world.getGameRules().set(GameRules.RAIDS, false, server);
            if (plot.startsWith("lost")) { clear(HOME); run(620); }
            if (plot.endsWith("reload")) {
                run(2);
                var again = new ArrayList<Entity>();
                for (var r : group) {
                    var saved = save(r);
                    r.discard();
                    var copy = EntityType.loadEntityRecursive(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), saved), r.level(), EntitySpawnReason.LOAD, e -> e);
                    ((ServerLevel) r.level()).addFreshEntity(copy);
                    again.add(copy);
                }
                group = again;
            }
            // Two that were never in the raid, too far off to be brought in.
            var others = new ArrayList<Mob>(List.of(add(EntityTypes.ZOMBIE, 150.5, -60, 8.5), add(EntityTypes.PILLAGER, 150.5, -60, 12.5)));
            for (var r : group) { ((Mob) r).setNoAi(still); r.setNoGravity(true); }
            for (var c : clients) c.player.teleportTo(plot.startsWith("nether") ? nether : world, 900.5, 100, 8.5, java.util.Set.of(), 0, 0, true);
            String last = "";
            for (int t = 0; t < Integer.parseInt(args[1]); t++) {
                int members = 0, left = 0;
                for (var r : group) if (r != null && !r.isRemoved()) { left++; if (save(r).getIntOr("RaidId", -1) >= 0) members++; }
                var now = "members=" + members + " left=" + left;
                for (var other : others) now += " " + kind(other) + "=" + !other.isRemoved();
                if (!now.equals(last)) dump.printf("tick %d %s%n", t, now);
                last = now;
                step();
            }
            for (var r : group) if (r != null) r.discard();
            others.forEach(Entity::discard);
            clear(HOME);
            dump.flush();
        }
        reset();
    }

    /** Raiders shut out of a house by its door. Args: ticks, then kind:difficulty:wave. */
    static void doors(String[] args) throws Exception {
        force(world, 11);
        for (var plot : List.of(args).subList(2, args.length)) {
            var parts = plot.split(":");
            var hero = open(0);
            fill(4, -60, 4, 12, -56, 12, Blocks.STONE.defaultBlockState());
            fill(5, -60, 5, 11, -57, 11, Blocks.AIR.defaultBlockState());
            site(BED, HOME, true);
            var foot = new BlockPos(12, -60, 8);
            command("setblock 12 -59 8 oak_door[half=upper,facing=east]");
            command("setblock 12 -60 8 oak_door[half=lower,facing=east]");
            command("setblock 12 -59 8 oak_door[half=upper,facing=east]");
            hero.player.setGameMode(GameType.SPECTATOR);
            server.setDifficulty(Difficulty.valueOf(parts[1].toUpperCase(Locale.ROOT)), true);
            for (int w = 0; w < Integer.parseInt(parts[2]); w++) {
                wave();
                if (w + 1 < Integer.parseInt(parts[2])) raiders().forEach(r -> { r.stopRiding(); slay(r, null); });
            }
            for (var r : raiders()) r.discard();
            var type = (EntityType<? extends Raider>) BuiltInRegistries.ENTITY_TYPE.getValue(net.minecraft.resources.Identifier.parse(parts[0]));
            var mob = (Raider) volunteer(type, 22.5, 8.5);
            step();
            for (int i = 0; i < 25 && save(mob).getIntOr("RaidId", -1) < 0; i++) { mob.setPos(22.5, -60, 8.5); step(); }
            dump.printf("door %s %s%n", plot, raiderRow(mob));
            quiet();
            String state = "";
            for (int t = 0; t < Integer.parseInt(args[1]); t++) {
                step();
                var now = world.getBlockState(foot);
                var text = BuiltInRegistries.BLOCK.getKey(now.getBlock()).getPath() + (now.hasProperty(net.minecraft.world.level.block.DoorBlock.OPEN)
                    ? now.getValue(net.minecraft.world.level.block.DoorBlock.OPEN) : "");
                if (!text.equals(state)) dump.printf("block %d %s%n", t, text);
                state = text;
                for (var e : hero.events) if (e.startsWith("crack") || e.startsWith("level")) dump.printf("event %d %s%n", t, e);
                hero.events.clear();
                if (t % 20 == 0) dump.printf("mind %d %s%n", t, mind(mob));
            }
            fill(4, -60, 4, 12, -56, 12, Blocks.AIR.defaultBlockState());
        }
        reset();
    }

    /** Puts a banner some way from a raider and says whether it goes for it. */
    static void fetch(EntityType<? extends Raider> type, double away, int up, boolean captain) throws Exception {
        for (var e : world.getAllEntities()) if (e instanceof net.minecraft.world.entity.item.ItemEntity) e.discard();
        var r = (Raider) volunteer(type, 20.5, 20.5);
        reserve().setPatrolLeader(captain);
        run(25);
        r.setPos(20.5, -60, 20.5);
        r.setNoAi(false);
        var item = new net.minecraft.world.entity.item.ItemEntity(world, 20.5 + away, -60 + up, 20.5,
            Raid.getOminousBannerInstance(world.registryAccess().lookupOrThrow(Registries.BANNER_PATTERN)));
        item.setNoGravity(true);
        item.setDeltaMovement(net.minecraft.world.phys.Vec3.ZERO);
        world.addFreshEntity(item);
        int chased = -1;
        for (int t = 0; t < 60 && item.isAlive(); t++) {
            step();
            var to = r.getNavigation().getTargetPos();
            if (chased < 0 && to != null && !r.getNavigation().isDone() && Math.abs(r.getMoveControl().getSpeedModifier() - 1.15) < 1e-3) chased = t;
        }
        dump.printf("fetch %s away=%.1f up=%d captain=%b chased=%d taken=%b leader=%b%n", kind(r), away, up, captain, chased, !item.isAlive(), r.isPatrolLeader());
        r.discard();
    }

    /** One raider left out of the way, without which the raid would call its next wave. */
    static Raider reserve() {
        for (var r : raiders()) if (r.entityTags().contains("reserve")) return r;
        var kept = raiders().getLast();
        for (var r : raiders()) if (r != kept) { if (r.isPatrolLeader()) slay(r, null); else r.discard(); }
        kept.addTag("reserve");
        kept.setPos(-70.5, -60, 8.5);
        return kept;
    }

    /**
     * Small habits in a raid. Args: one of banner banner-reach banner-kinds
     * witch camp. A plot leaves the server in a state the next can't use.
     */
    static void habits(String[] args) throws Exception {
        force(world, 11);
        for (String plot : List.of(args).subList(1, args.length)) {
            dump.printf("plot %s%n", plot);
            var hero = open(0);
            hero.player.setGameMode(GameType.SPECTATOR);
            wave();
            switch (plot) {
                case "banner" -> {
                    // The captain dies among its raid: who takes the banner, and what they do with it.
                    int k = 0;
                    Raider captain = null;
                    for (var r : raiders()) { r.setPos(40.5 + 3 * k++, -60, 40.5); if (r.isPatrolLeader()) captain = r; }
                    captain.setPos(48.5, -60, 48.5);
                    run(5);
                    slay(captain, null);
                    for (var r : raiders()) r.setNoAi(false);
                    for (int t = 0; t < 300; t++) {
                        step();
                        if (t % 5 == 0) for (var r : raiders()) dump.printf("mind %d %s leader=%b%n", t, mind(r), r.isPatrolLeader());
                        if (t % 5 == 0) for (var e : world.getAllEntities()) if (e instanceof net.minecraft.world.entity.item.ItemEntity item)
                            dump.printf("item %d %s %s%n", t, BuiltInRegistries.ITEM.getKey(item.getItem().getItem()).getPath(), at(item.position()));
                    }
                    rows("banner");
                }
                case "banner-reach" -> {
                    // Which raiders fetch a banner, from how far, with and without a captain about.
                    for (var type : List.of(EntityTypes.PILLAGER, EntityTypes.VINDICATOR, EntityTypes.EVOKER, EntityTypes.WITCH, EntityTypes.RAVAGER))
                        for (double d : type == EntityTypes.PILLAGER ? new double[]{8, 15, 16.5, 18, 24} : new double[]{8}) {
                            fetch(type, d, 0, false);
                            if (type == EntityTypes.PILLAGER && d == 8) { fetch(type, d, 0, true); fetch(type, 2, 6, false); fetch(type, 2, 9, false); }
                        }
                }
                case "banner-kinds" -> {
                    for (int n = 0; n < 4; n++) for (double d : new double[]{3, 8})
                        for (var type : List.of(EntityTypes.VINDICATOR, EntityTypes.EVOKER, EntityTypes.PILLAGER)) fetch(type, d, 0, false);
                }
                case "witch" -> {
                    // A witch beside hurt raiders, in the raid and out of it.
                    for (boolean member : new boolean[]{true, false}) {
                        for (var r : raiders()) if (r != reserve()) r.discard();
                        var hurt = (Raider) volunteer(EntityTypes.RAVAGER, 20.5, 20.5);
                        var witch = (Raider) add(EntityTypes.WITCH, 24.5, -60, 20.5);
                        witch.setCanJoinRaid(member);
                        hurt.setCanJoinRaid(member);
                        run(25);
                        rows("before");
                        witch.setNoAi(false);
                        for (float health : new float[]{100, 60, 4}) {
                            hurt.setHealth(health);
                            for (int t = 0; t < 200; t++) {
                                step();
                                for (var e : world.getAllEntities()) if (e instanceof net.minecraft.world.entity.projectile.Projectile p && e.tickCount <= 1)
                                    dump.printf("throw %b %d %s %s%n", member, t, health, save(p).get("Item"));
                                if (t % 20 == 0) dump.printf("health %b %d %.2f %s%n", member, t, hurt.getHealth(), mind(witch));
                            }
                        }
                        quiet();
                    }
                }
                case "camp" -> {
                    // Do raiders ever leave by themselves, near or far from everybody?
                    hero.player.teleportTo(world, 8.5, 250, 8.5, java.util.Set.of(), 0, 0, true);
                    for (var r : raiders()) r.setNoAi(false);
                    for (int t = 0; t < 1200; t++) step();
                    rows("camp");
                    hero.player.teleportTo(world, 900.5, -60, 8.5, java.util.Set.of(), 0, 0, true);
                    for (int t = 0; t < 300; t++) step();
                    rows("far");
                    watch(begin);
                }
                default -> throw new IllegalArgumentException(plot);
            }
        }
        reset();
    }

    /** Leaves a raid in the middle of its first wave and saves the server. */
    static void leave(String[] args) throws Exception {
        force(world, 11);
        var hero = open(1);
        wave();
        var r = raiders().getFirst();
        r.hurtServer(world, world.damageSources().playerAttack(hero.player), 5);
        run(30);
        rows("left");
        dump.printf("raids %s%n", raids());
        hero.leave();
        server.saveAllChunks(false, true, true);
        server.saveEverything(false, true, true);
        world.getChunkSource().close();
        Files.walk(Path.of("worlds")).filter(f -> f.toString().contains("raid")).forEach(f -> dump.printf("file %s%n", f));
        var file = Files.walk(Path.of("worlds")).filter(f -> f.getFileName().toString().contains("raids")).filter(Files::isRegularFile).findFirst().orElseThrow();
        dump.printf("saved %s%n", net.minecraft.nbt.NbtIo.readCompressed(file, net.minecraft.nbt.NbtAccounter.unlimitedHeap()));
    }

    /** Picks up what `leave` left, first with only the village loaded, then all of it. */
    static void resume(String[] args) throws Exception {
        dump.printf("raids %s%n", raids());
        force(world, 2);
        begin = tick;
        for (int i = 0; i < 30; i++) { step(); watch(begin); }
        rows("village");
        force(world, 11);
        dump.printf("loaded %s%n", raids());
        var hero = new Client("Hero").join(world, 10.5, -60, 8.5);
        for (int i = 0; i < 45; i++) { step(); watch(begin); }
        rows("resumed");
    }

    /** What raiders and villagers do and sound like once a raid is lost or won. */
    static void after(String[] args) throws Exception {
        force(world, 11);
        for (String plot : List.of(args).subList(1, args.length)) {
            reset();
            for (int k = 0; k < 4; k++) site(BED, new BlockPos(8 + 4 * k, -60, 8), true);
            var people = new ArrayList<Mob>();
            for (int k = 0; k < 4; k++) people.add(add(EntityTypes.VILLAGER, 9.5 + 4 * k, -60, 12.5));
            var hero = new Client("Hero").join(world, 10.5, -60, 5.5);
            step();
            start(hero, 0);
            begin = tick;
            wave();
            // Bring the wave in close.
            int k = 0;
            for (var r : raiders()) { r.setNoAi(false); r.setPos(20.5 + 2 * k++, -60, 20.5); }
            var witch = add(EntityTypes.WITCH, 18.5, -60, 24.5);
            for (var r : raiders()) r.setNoAi(true);
            for (int i = 0; i < 25; i++) step();
            rows("before");
            loud = true;
            quiet();
            if (plot.equals("loss")) {
                hero.player.setGameMode(GameType.CREATIVE);
                people.forEach(Entity::discard);
                for (var r : raiders()) r.setNoAi(false);
                for (int b = 0; b < 4; b++) clear(new BlockPos(8 + 4 * b, -60, 8));
            }
            for (int t = 0; t < 700; t++) {
                step();
                for (var e : hero.events) if (!e.startsWith("bar=")) dump.printf("event %d %s%n", t, e);
                hero.events.clear();
                if (plot.equals("loss") && t % 5 == 0) for (var r : raiders()) dump.printf("mind %d %s ground=%b vy=%.4f%n", t, mind(r), r.onGround(), r.getDeltaMovement().y);
            }
            rows("after");
            loud = false;
            witch.discard();
        }
        reset();
    }

    static String playerData(Client c) {
        var tag = save2(c.player);
        var out = new TreeMap<String, String>();
        for (var key : tag.keySet()) if (key.contains("raid") || key.contains("omen") || key.equals("active_effects")) out.put(key, tag.get(key).toString());
        return out.toString().replace(" ", "");
    }

    static CompoundTag save2(Entity e) {
        var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
        e.saveWithoutId(output);
        return output.buildResult();
    }

    static void rejoin(Client c) {
        var profile = new GameProfile(UUID.nameUUIDFromBytes(c.name.getBytes()), c.name);
        c.player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
        // The player file is read by the configuration phase, so load it the same way here.
        try {
            var path = server.getWorldPath(net.minecraft.world.level.storage.LevelResource.PLAYER_DATA_DIR).resolve(profile.id() + ".dat");
            var tag = net.minecraft.nbt.NbtIo.readCompressed(path, net.minecraft.nbt.NbtAccounter.unlimitedHeap());
            c.player.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), tag));
        } catch (java.io.IOException e) { throw new IllegalStateException(e); }
        server.getPlayerList().placeNewPlayer(c, c.player, CommonListenerCookie.createInitial(profile, false));
        c.player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        c.player.setNoGravity(true);
        clients.add(c);
        c.online = true;
    }
}
