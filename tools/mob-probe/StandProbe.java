import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.flag.FeatureFlagSet;
import net.minecraft.world.level.gamerules.GameRules;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.Holder;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.game.*;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.util.ProblemReporter;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.ai.attributes.Attributes;
import net.minecraft.world.entity.ai.goal.GoalSelector;
import net.minecraft.world.entity.SpawnPlacements;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.level.gameevent.BlockPositionSource;
import net.minecraft.world.level.gameevent.GameEvent;
import net.minecraft.world.level.gameevent.GameEventListener;
import net.minecraft.world.level.gameevent.PositionSource;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.levelgen.LegacyRandomSource;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.phys.BlockHitResult;
import net.minecraft.world.phys.Vec3;

/**
 * Runs the plots in a script file and records what each step does to the
 * entities and what every client hears about them. The replay reads the
 * steps back from the recording, so a plot only has to be written once.
 */
final class StandProbe {
    static ServerLevel world;
    static java.io.PrintWriter out;
    static final Map<String, Watcher> clients = new LinkedHashMap<>();
    static final Map<Integer, String> names = new HashMap<>();
    static final Map<Integer, String> shown = new HashMap<>();
    /** Everything seen since the plot began, to find what has gone out of sight. */
    static final Map<String, Entity> met = new HashMap<>();
    static final List<String> events = new ArrayList<>();
    static int now;
    static int sequence;
    static boolean affected;
    static boolean pairingBytes;
    static boolean groupColumns;
    /** The corners of the box whose blocks a plot follows, if it does. */
    static BlockPos[] watched;
    static final Map<String, String> blocks = new LinkedHashMap<>();

    static void run(ServerLevel level, List<String> scripts) throws Exception {
        world = level;
        out = MobProbe.dump;
        var rules = world.getGameRules();
        var server = world.getServer();
        rules.set(GameRules.SPAWN_MOBS, false, server);
        rules.set(GameRules.ADVANCE_TIME, false, server);
        rules.set(GameRules.ADVANCE_WEATHER, false, server);
        rules.set(GameRules.RANDOM_TICK_SPEED, 0, server);
        MobProbe.forceArea(world, 2);
        for (var chunk : new BlockPos[]{new BlockPos(8, 80, 8), new BlockPos(8, 96, 8)})
            world.getChunk(chunk).getListenerRegistry(chunk.getY() >> 4).register(new Ear(chunk));
        for (var name : List.of("Alice", "Bob")) join(name);
        for (var script : scripts) play(Path.of(script));
        // Nobody wants the world, and saving it takes longer than most scripts.
        if (System.getenv("PROBE_DISCARD") != null) Runtime.getRuntime().halt(0);
        // They have no socket for a closing server to shut.
        for (var client : clients.values()) world.getServer().getPlayerList().remove(client.player);
    }

    /** Each script gets a recording of its own, under the same name. */
    static void play(Path script) throws Exception {
        // The clients only see everything from the second plot on.
        out = new java.io.PrintWriter(java.io.Writer.nullWriter());
        step("plot");
        settle();
        try (var file = new java.io.PrintWriter(Files.newBufferedWriter(Path.of(script.getFileName().toString())))) {
            out = file;
            String group = "";
            for (var line : Files.readAllLines(script)) {
                if (line.startsWith("group ")) { group = line.substring(6); continue; }
                if (line.startsWith("each group |")) line = line.replace("each group |", "each " + group + " |");
                line = line.strip();
                if (line.isEmpty() || line.startsWith("#")) continue;
                // each a b c | step $ ; step
                if (line.startsWith("repeat ")) {
                    int bar = line.indexOf('|');
                    int count = Integer.parseInt(line.substring(7, bar).strip());
                    for (int i = 0; i < count; i++)
                        for (var part : line.substring(bar + 1).split(" ; ")) record(part.strip());
                } else if (line.startsWith("each ")) {
                    int bar = line.indexOf('|');
                    for (var value : line.substring(5, bar).strip().split(" "))
                        for (var part : line.substring(bar + 1).split(" ; ")) record(part.strip().replace("$", value));
                } else record(line);
            }
            out.println("# end");
            out.flush();
            if (out.checkError()) throw new java.io.IOException("write failed: " + script.getFileName());
        }
    }

    static void record(String line) throws Exception {
        // Compare the deaths of loose drops at fixed positions, regardless of their scatter.
        if (line.equals("sweep")) {
            record("cmd execute as @e[type=item] run tp @s 6.5 80 8.5");
            record("cmd execute as @e[type=experience_orb] run tp @s 7.5 80 8.5");
            record("cmd kill @e[type=!player]");
            return;
        }
        if (line.startsWith("plot ") && groupColumns) {
            record("cmd fill 7 91 7 9 92 9 air strict");
            groupColumns = false;
        }
        if (line.startsWith("column ")) {
            groupColumns = true;
            record("cmd fill 7 80 7 9 92 9 glass strict");
            record("cmd setblock 8 79 8 " + line.substring(7) + " strict");
            record("cmd fill 8 80 8 8 92 8 bubble_column[drag=" + line.endsWith("magma_block") + "] strict");
            return;
        }
        out.println("> " + line);
        if (line.startsWith("rate ")) return;
        if (affected) out.println("T " + now);
        step(line);
        settle();
    }

    static void join(String name) throws Exception {
        var client = new Watcher();
        clients.put(name, client);
        client.player = client.join(world, new com.mojang.authlib.GameProfile(
            new java.util.UUID(0, clients.size()), name));
        names.put(client.player.getId(), name);
        client.player.setPos(8.5, 80, 5.5);
        client.player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        accept(client.player);
        sendChunks(client);
        client.lines.clear();
        for (var trigger : TRIGGERS) watch(client.player, trigger);
    }

    static void sendChunks(Watcher client) {
        world.getChunkSource().move(client.player);
        for (int i = 0; i < 40; i++) {
            client.player.connection.chunkSender.sendNextChunks(client.player);
            client.player.connection.chunkSender.onChunkBatchReceivedByClient(64);
        }
    }

    static final List<String> TRIGGERS = List.of("effects_changed", "player_interacted_with_entity", "player_hurt_entity", "player_killed_entity");

    /** Waits for a criterion that any entity meets. */
    static net.minecraft.advancements.AdvancementHolder watch(ServerPlayer player, String trigger) {
        var json = com.google.gson.JsonParser.parseString(
            "{\"criteria\":{\"met\":{\"trigger\":\"minecraft:" + trigger + "\"}}}");
        var advancement = net.minecraft.advancements.Advancement.CODEC.parse(
            world.registryAccess().createSerializationContext(com.mojang.serialization.JsonOps.INSTANCE), json).getOrThrow();
        var holder = new net.minecraft.advancements.AdvancementHolder(net.minecraft.resources.Identifier.parse("probe:" + trigger), advancement);
        var criterion = advancement.criteria().get("met");
        listen(player, holder, criterion);
        return holder;
    }

    @SuppressWarnings({"unchecked", "rawtypes"})
    static void listen(ServerPlayer player, net.minecraft.advancements.AdvancementHolder holder, net.minecraft.advancements.triggers.Criterion criterion) {
        ((Map) player.getAdvancements().getTriggerMapForType(criterion.trigger())).put(
            new net.minecraft.server.PlayerAdvancements.TriggerInstanceKey(holder, "met"), criterion.triggerInstance());
    }

    /** Writes down the criteria each player has met since the last look. */
    static void criteria() {
        for (var entry : clients.entrySet()) {
            var player = entry.getValue().player;
            for (var trigger : TRIGGERS) {
                var holder = watch(player, trigger);
                if (!player.getAdvancements().getOrStartProgress(holder).isDone()) continue;
                out.println("C " + entry.getKey() + " " + trigger);
                player.getAdvancements().revoke(holder, "met");
                watch(player, trigger);
            }
        }
    }

    static void accept(ServerPlayer player) throws Exception {
        var pending = net.minecraft.server.network.ServerGamePacketListenerImpl.class.getDeclaredField("awaitingPositionFromClient");
        pending.setAccessible(true);
        pending.set(player.connection, null);
    }

    /** Writes down why a command failed. */
    static final net.minecraft.commands.CommandSource COMPLAINTS = new net.minecraft.commands.CommandSource() {
        @Override public void sendSystemMessage(net.minecraft.network.chat.Component text) {
            out.println("M " + text.getContents() + " " + text.getSiblings().stream().map(part -> part.getContents()).toList());
        }
        @Override public boolean acceptsSuccess() { return false; }
        @Override public boolean acceptsFailure() { return true; }
        @Override public boolean shouldInformAdmins() { return false; }
    };

    static net.minecraft.world.entity.EntityType<?> kind(String name) {
        return BuiltInRegistries.ENTITY_TYPE.getValue(net.minecraft.resources.Identifier.withDefaultNamespace(name));
    }

    static void command(String line) {
        var server = world.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSource(COMPLAINTS)
            .withCallback((ok, value) -> out.println("R " + ok + " " + value)), line);
    }

    static void step(String line) throws Exception {
        var words = line.split(" ");
        now = 0;
        switch (words[0]) {
            case "plot" -> reset();
            case "builder" -> {
                var player = clients.get(words[1]).player;
                world.getServer().getPlayerList().getOps().add(new net.minecraft.server.players.ServerOpListEntry(
                    new net.minecraft.server.players.NameAndId(player.getGameProfile()),
                    net.minecraft.server.permissions.LevelBasedPermissionSet.GAMEMASTER, false));
            }
            case "place" -> {
                var player = clients.get(words[1]).player;
                var pos = new BlockPos(8, 80, 8);
                world.setBlockAndUpdate(pos, net.minecraft.world.level.block.Blocks.AIR.defaultBlockState());
                blocks.clear();
                var tag = net.minecraft.nbt.TagParser.parseCompoundFully(line.split(" ", 3)[2]);
                var ops = world.registryAccess().createSerializationContext(net.minecraft.nbt.NbtOps.INSTANCE);
                var stack = net.minecraft.world.item.ItemStack.CODEC.parse(ops, tag).getOrThrow();
                out.println("I " + stack(stack));
                player.setItemInHand(net.minecraft.world.InteractionHand.MAIN_HAND, stack);
                step(words[1] + " use 8 79 8 up 0.5 1 0.5");
                settle();
                tick();
            }
            case "cmd" -> command(line.substring(4));
            case "freeze" -> {
                var clock = world.getServer().tickRateManager();
                clock.setFrozen(Boolean.parseBoolean(words[1]));
                clock.tick();
            }
            case "edge" -> {
                for (var entity : entities()) entity.setPos(9.0 + entity.getBbWidth() / 2.0 - 0.03, 85.7, 8.5);
            }
            // put pig{Age:-9} 8.5 80 8.5: a summon that fits in one word for "each"
            case "put" -> {
                int brace = words[1].indexOf('{');
                var data = brace < 0 ? "" : " " + words[1].substring(brace);
                command("summon " + (brace < 0 ? words[1] : words[1].substring(0, brace)) + " " + String.join(" ", words[2], words[3], words[4]) + data);
            }
            // Separate the pair before their random turns and pushes can move the landings.
            case "drop" -> {
                var goals = Mob.class.getDeclaredField("goalSelector");
                goals.setAccessible(true);
                double x = 7.5;
                for (var entity : entities()) if (entity instanceof Mob mob) {
                    ((GoalSelector) goals.get(mob)).removeAllGoals(g -> true);
                    mob.getAttribute(Attributes.MOVEMENT_SPEED).setBaseValue(0);
                    mob.setPos(x, mob.getY(), mob.getZ());
                    x += 2;
                }
            }
            // rules sulfur_cube NATURAL 8 80 8: which of 64 seeds let one spawn there
            case "rules" -> {
                var type = kind(words[1]);
                var reason = EntitySpawnReason.valueOf(words[2]);
                var pos = new BlockPos((int) number(words, 3), (int) number(words, 4), (int) number(words, 5));
                long passed = 0;
                for (int i = 0; i < 64; i++)
                    if (SpawnPlacements.checkSpawnRules(type, world, reason, pos, new LegacyRandomSource(i * 7919L))) passed |= 1L << i;
                out.println("P " + SpawnPlacements.isSpawnPositionOk(type, world, pos) + " " + Long.toHexString(passed));
            }
            case "tick" -> {
                for (int i = 0; i < Integer.parseInt(words[1]); i++) tick();
            }
            case "improved" -> {
                out.println("cart_steps");
                var data = world.getServer().getWorldData();
                data.setDataConfiguration(data.getDataConfiguration().expandFeatures(
                    FeatureFlagSet.of(FeatureFlags.MINECART_IMPROVEMENTS)));
                // GameTestServer built its rules before the experiment was enabled.
                var rules = GameRules.class.getDeclaredField("rules");
                rules.setAccessible(true);
                var expanded = world.getGameRules().copy(world.enabledFeatures());
                rules.set(world.getGameRules(), rules.get(expanded));
            }
            case "seedhook" -> clients.get("Alice").player.fishing.getRandom().setSeed(42);
            case "speed" -> {
                for (var entity : entities()) entity.setDeltaMovement(number(words, 1), number(words, 2), number(words, 3));
            }
            case "hazards", "travel" -> {
                if (words[0].equals("travel")) for (var entity : entities())
                    out.println("phase " + name(entity.getId()) + " " + (entity.getId() & 3));
                for (int i = 0; i < Integer.parseInt(words[1]); i++) {
                    tick();
                    states();
                    blocks();
                    for (var entity : entities()) {
                        var tag = saved(entity);
                        var metadata = entity.getEntityData().getNonDefaultValues();
                        byte flags = 0;
                        if (metadata != null) for (var field : metadata)
                            if (field.id() == 0) flags = (byte)field.value();
                        out.println("late " + name(entity.getId()) + " " + flags);
                        out.println("D " + now + " " + name(entity.getId()) + " " + MobProbeName.of(entity)
                            + " " + tag.get("Health") + " " + tag.get("Fire") + " " + motion(entity)
                            + " " + (words[0].equals("travel") ? entity.onGround() : tag.get("Item")));
                    }
                    out.println("end " + now);
                }
            }
            case "trace" -> {
                for (int i = 0; i < Integer.parseInt(words[1]); i++) { tick(); states(); blocks(); }
            }
            // store {..}: puts data in storage for a command to copy from
            case "store" -> world.getServer().getCommandStorage().set(
                net.minecraft.resources.Identifier.parse("probe:odd"), unreal(line.substring(6)));
            // peek e1: what it holds, though no loaded chunk may have it
            case "peek" -> out.println("P " + saved(met.get(words[1])));
            // select Alice 8 80 8 @e[dx=1]: whom that picks from there, or what is wrong with it
            case "select" -> {
                var who = words[1].equals("console") ? world.getServer().createCommandSourceStack()
                    : clients.get(words[1]).player.createCommandSourceStack();
                var at = new net.minecraft.world.phys.Vec3(number(words, 2), number(words, 3), number(words, 4));
                var found = new ArrayList<String>();
                var listener = new net.minecraft.commands.CommandSource() {
                    @Override public void sendSystemMessage(net.minecraft.network.chat.Component text) {
                        var uuid = java.util.regex.Pattern.compile("\\[I; ?(-?\\d+), ?(-?\\d+), ?(-?\\d+), ?(-?\\d+)\\]").matcher(text.getString());
                        if (!uuid.find()) {
                            out.println("P " + text.getContents() + " " + text.getSiblings().stream().map(part -> part.getContents()).toList());
                            return;
                        }
                        var words = java.util.stream.IntStream.rangeClosed(1, 4).map(i -> Integer.parseInt(uuid.group(i))).toArray();
                        found.add(name(world.getEntity(net.minecraft.core.UUIDUtil.uuidFromIntArray(words)).getId()));
                    }
                    @Override public boolean acceptsSuccess() { return true; }
                    @Override public boolean acceptsFailure() { return true; }
                    @Override public boolean shouldInformAdmins() { return false; }
                };
                world.getServer().getCommands().performPrefixedCommand(who.withSource(listener).withPosition(at)
                    .withPermission(net.minecraft.server.permissions.PermissionSet.ALL_PERMISSIONS),
                    "execute as " + line.split(" ", 6)[5] + " run data get entity @s UUID");
                out.println("P [" + String.join(", ", found) + "]");
            }
            // load marker {..}: what comes of one read from a save
            case "load" -> {
                var tag = unreal(line.split(" ", 3)[2]);
                tag.putString("id", "minecraft:" + words[1]);
                tag.putIntArray("UUID", new int[]{1, 2, 3, 4});
                if (!tag.contains("Pos")) tag.put("Pos", list(8.5, 80, 8.5));
                if (!tag.contains("Motion")) tag.put("Motion", list(0, 0, 0));
                if (!tag.contains("Rotation")) tag.put("Rotation", unreal("{r:[0f,0f]}").get("r"));
                var loaded = net.minecraft.world.entity.EntityType.loadEntityRecursive(tag, world,
                    new net.minecraft.world.entity.EntitySpawnRequest(net.minecraft.world.entity.EntitySpawnReason.LOAD, false),
                    entity -> entity);
                out.println("P " + (loaded == null ? "none" : saved(loaded)));
            }
            // reload e1: takes it out as an unloading chunk would and puts it back as a loading one does
            case "reload" -> {
                var old = world.getEntity(id(words[1]));
                var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                old.save(output);
                old.remove(Entity.RemovalReason.UNLOADED_TO_CHUNK);
                var loaded = net.minecraft.world.entity.EntityType.loadEntityRecursive(output.buildResult(), world,
                    new net.minecraft.world.entity.EntitySpawnRequest(net.minecraft.world.entity.EntitySpawnReason.LOAD, false), entity -> entity);
                world.addLegacyChunkEntities(java.util.stream.Stream.of(loaded));
            }
            // watch 0 79 0 15 90 15: follows the blocks in a box and the players near them
            case "watch" -> {
                watched = new BlockPos[]{new BlockPos((int) number(words, 1), (int) number(words, 2), (int) number(words, 3)),
                    new BlockPos((int) number(words, 4), (int) number(words, 5), (int) number(words, 6))};
                blocks.clear();
                out.println("G " + world.getGameTime());
            }
            // grid 5 12 0.5 80 84 0.5 5 12 0.5 item {..}: which of many still entities a tick sets moving,
            // or for dizzy, which have an effect after ten.
            // A block pushes out an item stuck in it at random, which can come to a little less than 0.1,
            // so those are drawn as S or s.
            case "grid", "dizzy" -> {
                var nbt = String.join(" ", List.of(words).subList(11, words.length));
                var all = new HashMap<Vec3, Entity>();
                map(words, 1, (x, y, z) -> {
                    var tag = net.minecraft.nbt.TagParser.parseCompoundFully(nbt);
                    tag.putString("id", "minecraft:" + words[10]);
                    tag.put("Pos", list(x, y, z));
                    var entity = net.minecraft.world.entity.EntityType.loadEntityRecursive(tag, world,
                        new net.minecraft.world.entity.EntitySpawnRequest(net.minecraft.world.entity.EntitySpawnReason.LOAD, false), e -> e);
                    world.addFreshEntity(entity);
                    all.put(new Vec3(x, y, z), entity);
                    return ' ';
                });
                var stuck = new java.util.HashSet<Entity>();
                for (var entity : all.values())
                    if (entity instanceof ItemEntity && !world.noCollision(entity, entity.getBoundingBox().deflate(1e-7))) stuck.add(entity);
                boolean dizzy = words[0].equals("dizzy");
                for (int i = 0; i < (dizzy ? 10 : 1); i++) tick();
                map(words, 1, (x, y, z) -> {
                    var entity = all.get(new Vec3(x, y, z));
                    if (stuck.contains(entity)) return entity.getDeltaMovement().y > 0.09 ? 'S' : 's';
                    return (dizzy ? !((net.minecraft.world.entity.LivingEntity) entity).getActiveEffects().isEmpty()
                        : entity.getDeltaMovement().y > 0.1) ? '#' : '.';
                });
                for (var entity : all.values()) entity.discard();
            }
            // affected: events also name the block they are about, for the rest of the run
            case "affected" -> affected = true;
            case "pairing_bytes" -> pairingBytes = true;
            // chance: which events come of the rest of the plot is certain, but not when, where or how often
            case "chance" -> {}
            // matrix uses: tries every one of something and writes down the events
            case "matrix" -> {
                affected = true;
                EventProbe.matrix(world, clients.get("Alice").player, words[1]);
            }
            case "join" -> join(words[1]);
            case "force_square" -> MobProbe.forceArea(world, Integer.parseInt(words[1]));
            case "simulation" -> world.getChunkSource().setSimulationDistance(Integer.parseInt(words[1]));
            case "limits" -> {
                for (var client : clients.values()) sendChunks(client);
                for (int x = 0; x <= 10; x++) {
                    var pos = new BlockPos(x * 16, 80, 8);
                    out.printf("chunk %d %b %b %b%n", x, world.isPositionEntityTicking(pos),
                        world.getChunkSource().getChunkNow(x, 0) != null, clients.get("Alice").sent.contains(x));
                }
            }
            // view 20: how many chunks each player sees, for tracking ranges
            case "view" -> {
                int distance = Integer.parseInt(words[1]);
                world.getServer().getPlayerList().setViewDistance(distance);
                for (var client : clients.values()) {
                    var old = client.player.clientInformation();
                    client.player.updateOptions(new net.minecraft.server.level.ClientInformation(old.language(), distance, old.chatVisibility(),
                        old.chatColors(), old.modelCustomisation(), old.mainHand(), old.textFilteringEnabled(), old.allowsListing(), old.particleStatus()));
                    world.getChunkSource().move(client.player);
                }
            }
            case "leave" -> {
                var client = clients.remove(words[1]);
                world.getServer().getPlayerList().remove(client.player);
            }
            default -> act(clients.get(words[0]), words);
        }
    }

    interface Look { char at(double x, double y, double z) throws Exception; }

    /** Draws a look at each place in a box, one line for each row along x. */
    static void map(String[] words, int at, Look look) throws Exception {
        double[] n = new double[9];
        for (int i = 0; i < 9; i++) n[i] = number(words, at + i);
        for (double y = n[3]; y <= n[4]; y += n[5]) for (double z = n[6]; z <= n[7]; z += n[8]) {
            var row = new StringBuilder();
            for (double x = n[0]; x <= n[1]; x += n[2]) row.append(look.at(x, y, z));
            if (!row.toString().isBlank()) out.println("Q " + y + " " + z + " " + row);
        }
    }

    static void act(Watcher client, String[] words) throws Exception {
        var player = client.player;
        var off = words[words.length - 1].equals("off");
        var hand = off ? InteractionHand.OFF_HAND : InteractionHand.MAIN_HAND;
        // Nothing came of the step before, so there is nothing to click.
        if (words.length > 2 && words[2].equals("last") && entities().stream().allMatch(e -> e instanceof ItemEntity)) return;
        switch (words[1]) {
            case "at" -> {
                player.setPos(number(words, 2), number(words, 3), number(words, 4));
                if (words.length > 5) {
                    player.setYRot((float) number(words, 5));
                    player.setXRot((float) number(words, 6));
                    if (affected) player.setYHeadRot(player.getYRot());
                }
                world.getChunkSource().move(player);
                accept(player);
            }
            // move 8.5 80 6: a step the client reports, with the end of its tick
            case "move" -> {
                accept(player);
                player.connection.handleMovePlayer(new ServerboundMovePlayerPacket.Pos(
                    number(words, 2), number(words, 3), number(words, 4), true, false));
                player.connection.handleClientTickEnd(ServerboundClientTickEndPacket.INSTANCE);
                clients.get(words[0]).moved = true;
            }
            case "sprint" -> player.setSprinting(Boolean.parseBoolean(words[2]));
            case "sneak" -> player.setShiftKeyDown(Boolean.parseBoolean(words[2]));
            case "input" -> player.connection.handlePlayerInput(new ServerboundPlayerInputPacket(
                new net.minecraft.world.entity.player.Input(false, false, false, false, false, words[2].equals("sneak"), false)));
            case "use" -> {
                var pos = new BlockPos((int) number(words, 2), (int) number(words, 3), (int) number(words, 4));
                var at = new Vec3(pos.getX() + number(words, 6), pos.getY() + number(words, 7), pos.getZ() + number(words, 8));
                player.connection.handleUseItemOn(new ServerboundUseItemOnPacket(hand,
                    new BlockHitResult(at, Direction.byName(words[5]), pos, false), ++sequence));
            }
            case "line" -> player.fishing.setDeltaMovement(number(words, 2), number(words, 3), number(words, 4));
            case "air" -> player.connection.handleUseItem(new ServerboundUseItemPacket(hand, ++sequence, player.getYRot(), player.getXRot()));
            // release: the use key let go of. hold 1: another slot of the hotbar
            case "release" -> player.connection.handlePlayerAction(new net.minecraft.network.protocol.game.ServerboundPlayerActionPacket(
                net.minecraft.network.protocol.game.ServerboundPlayerActionPacket.Action.RELEASE_USE_ITEM, BlockPos.ZERO, Direction.DOWN, ++sequence));
            case "hold" -> player.connection.handleSetCarriedItem(
                new net.minecraft.network.protocol.game.ServerboundSetCarriedItemPacket(Integer.parseInt(words[2])));
            case "tap" -> player.connection.handleInteract(new ServerboundInteractPacket(id(words[2]), hand,
                new Vec3(number(words, 3), number(words, 4), number(words, 5)), player.isShiftKeyDown()));
            case "pick", "pickdata" -> player.connection.handlePickItemFromEntity(
                new ServerboundPickItemFromEntityPacket(id(words[2]), words[1].equals("pickdata")));
            // click 5 0 PICKUP: a click on a slot of the open menu, or their own
            case "click" -> player.containerMenu.clicked(Integer.parseInt(words[2]), Integer.parseInt(words[3]),
                net.minecraft.world.inventory.ContainerInput.valueOf(words[4]), player);
            // menu: opens that of the newest entity
            case "menu" -> {
                var last = entities().getLast();
                if (last instanceof net.minecraft.world.entity.HasCustomInventoryScreen mount) mount.openCustomInventoryScreen(player);
            }
            // leap 100: the jump key let go of on a mount, with the charge it had
            case "leap" -> player.connection.handlePlayerCommand(new ServerboundPlayerCommandPacket(player,
                ServerboundPlayerCommandPacket.Action.START_RIDING_JUMP, Integer.parseInt(words[2])));
            case "hit" -> player.connection.handleAttack(new ServerboundAttackPacket(id(words[2])));
            default -> throw new IllegalArgumentException(String.join(" ", words));
        }
    }

    /** Reads a compound, with "NaN" and "Infinity" in a list standing for the numbers no command can write. */
    static net.minecraft.nbt.CompoundTag unreal(String text) throws Exception {
        var tag = net.minecraft.nbt.TagParser.parseCompoundFully(text);
        for (var key : List.of("Pos", "Motion", "Rotation")) {
            if (!(tag.get(key) instanceof net.minecraft.nbt.ListTag old)) continue;
            var list = new net.minecraft.nbt.ListTag();
            for (var part : old) {
                var word = part.asString().orElse("");
                list.add(List.of("NaN", "Infinity", "-Infinity").contains(word)
                    ? net.minecraft.nbt.DoubleTag.valueOf(Double.parseDouble(word)) : part);
            }
            tag.put(key, list);
        }
        return tag;
    }

    static net.minecraft.nbt.ListTag list(double... numbers) {
        var list = new net.minecraft.nbt.ListTag();
        for (var number : numbers) list.add(net.minecraft.nbt.DoubleTag.valueOf(number));
        return list;
    }

    static net.minecraft.nbt.CompoundTag saved(Entity entity) {
        var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
        entity.saveWithoutId(output);
        var tag = output.buildResult();
        tag.remove("UUID");
        return tag;
    }

    static double number(String[] words, int index) { return Double.parseDouble(words[index]); }

    static int id(String name) {
        // The newest entity other than a drop.
        if (name.equals("last")) return entities().stream().filter(e -> !(e instanceof ItemEntity)).toList().getLast().getId();
        return names.entrySet().stream().filter(e -> e.getValue().equals(name)).findFirst().orElseThrow().getKey();
    }

    /** One tick in the server's own order: the level, then each connection. */
    static void tick() throws Exception {
        pass();
        events();
    }

    /** A tick that keeps what it heard to itself. */
    static void pass() throws Exception {
        now++;
        MinecraftClock.advance(world);
        for (var client : clients.values()) {
            // A client that stands still says so, or its last step counts again.
            if (!client.moved) client.player.connection.handleClientTickEnd(ServerboundClientTickEndPacket.INSTANCE);
            client.moved = false;
        }
        world.tick(() -> true);
        for (var client : List.copyOf(clients.values())) {
            client.player.connection.tick();
            accept(client.player);
        }
    }

    static void events() {
        for (var line : events) out.println("V " + now + " " + line);
        events.clear();
        for (var entry : clients.entrySet()) {
            for (var line : entry.getValue().lines) out.println(entry.getKey() + " " + now + " " + line);
            entry.getValue().lines.clear();
        }
    }

    static void settle() {
        label();
        events();
        states();
        blocks();
        criteria();
        for (var entry : clients.entrySet()) {
            var player = entry.getValue().player;
            var held = "main " + stack(player.getMainHandItem()) + " off " + stack(player.getOffhandItem())
                + " riding " + (player.getVehicle() == null ? "-" : name(player.getVehicle().getId()));
            if (!held.equals(entry.getValue().held)) out.println("H " + entry.getKey() + " " + held);
            entry.getValue().held = held;
            var counted = counts(player);
            for (var stat : counted.entrySet())
                if (!stat.getValue().equals(entry.getValue().counts.get(stat.getKey())))
                    out.println("Z " + entry.getKey() + " " + stat.getKey() + " " + stat.getValue());
            entry.getValue().counts = counted;
        }
    }

    /** The statistics about items, blocks and entities, and those that aren't about time or distance. */
    static Map<String, Integer> counts(ServerPlayer player) {
        var all = new java.util.TreeMap<String, Integer>();
        for (var type : BuiltInRegistries.STAT_TYPE) counts(player, type, all);
        return all;
    }

    static <T> void counts(ServerPlayer player, net.minecraft.stats.StatType<T> type, Map<String, Integer> all) {
        for (var stat : type) {
            int value = player.getStats().getValue(stat);
            var name = stat.getName();
            if (value != 0 && !name.contains("time") && !name.contains("one_cm")) all.put(name, value);
        }
    }

    static List<Entity> entities() {
        var all = new ArrayList<Entity>();
        for (var entity : world.getAllEntities()) if (!(entity instanceof Player)) all.add(entity);
        all.sort(java.util.Comparator.comparingInt(Entity::getId));
        return all;
    }

    static void label() { for (var entity : entities()) met.put(name(entity.getId()), entity); }

    static String name(int id) {
        return names.computeIfAbsent(id, i -> "e" + (names.size() - clients.size() + 1));
    }

    static void states() {
        var present = new java.util.HashSet<Integer>();
        for (var entity : entities()) {
            present.add(entity.getId());
            String text;
            if (entity instanceof ItemEntity item) {
                text = "item " + stack(item.getItem());
            } else {
                text = MobProbeName.of(entity) + " " + saved(entity);
            }
            if (!text.equals(shown.put(entity.getId(), text))) out.println("E " + now + " " + name(entity.getId()) + " " + text);
        }
        for (var id : new ArrayList<>(shown.keySet())) {
            if (!present.contains(id)) {
                shown.remove(id);
                out.println("E " + now + " " + name(id) + " gone");
            }
        }
    }

    static boolean watched(BlockPos pos) {
        return watched != null && net.minecraft.world.level.levelgen.structure.BoundingBox.fromCorners(watched[0], watched[1]).isInside(pos);
    }

    static String motion(Entity entity) {
        var at = entity.position();
        var by = entity.getDeltaMovement();
        return String.format(java.util.Locale.ROOT, "%.6f,%.6f,%.6f %.12f,%.12f,%.12f %.4f", at.x, at.y, at.z, by.x, by.y, by.z, entity.fallDistance);
    }

    /** Writes down each watched block, block entity, pending tick, player and entity that has changed. */
    static void blocks() {
        if (watched == null) return;
        var seen = new LinkedHashMap<String, String>();
        for (var pos : BlockPos.betweenClosed(watched[0], watched[1])) {
            var at = pos.getX() + " " + pos.getY() + " " + pos.getZ();
            var state = world.getBlockState(pos);
            if (!state.isAir()) seen.put("B " + at, net.minecraft.commands.arguments.blocks.BlockStateParser.serialize(state));
            var entity = world.getBlockEntity(pos);
            if (entity != null) seen.put("N " + at, entity.saveWithoutMetadata(world.registryAccess()).toString());
            var ticks = new ArrayList<String>();
            if (world.getBlockTicks().hasScheduledTick(pos, state.getBlock())) ticks.add("block");
            if (world.getFluidTicks().hasScheduledTick(pos, state.getFluidState().getType())) ticks.add("fluid");
            if (!ticks.isEmpty()) seen.put("T " + at, String.join(" ", ticks));
        }
        for (var entry : clients.entrySet()) {
            var player = entry.getValue().player;
            seen.put("S " + entry.getKey(), motion(player) + " " + player.getHealth() + " " + player.getActiveEffects());
        }
        for (var entity : entities()) seen.put("K " + name(entity.getId()), motion(entity));
        for (var key : blocks.keySet()) if (!seen.containsKey(key)) out.println(key.charAt(0) + " " + now + key.substring(1) + " none");
        for (var entry : seen.entrySet())
            if (!entry.getValue().equals(blocks.get(entry.getKey())))
                out.println(entry.getKey().charAt(0) + " " + now + entry.getKey().substring(1) + " " + entry.getValue());
        blocks.clear();
        blocks.putAll(seen);
    }

    static String stack(net.minecraft.world.item.ItemStack stack) {
        return stack.isEmpty() ? "-" : MobProbe.stackBytes(world, stack);
    }

    static void reset() throws Exception {
        watched = null;
        for (var client : clients.values()) {
            // The dead neither ride nor eat, however well they are made after.
            if (affected && client.player.isDeadOrDying()) throw new IllegalStateException("a player died in the last plot");
            client.player.stopRiding();
            client.player.setShiftKeyDown(false);
            client.player.setSprinting(false);
            client.player.getInventory().clearContent();
            client.player.removeAllEffects();
            client.player.setHealth(20);
            // Event plots replay independently. A previous meal must not move the starvation clock.
            if (affected) {
                client.player.setInvulnerableTime(0);
                var food = unreal("{foodLevel:10,foodSaturationLevel:5f,foodExhaustionLevel:0f,foodTickTimer:0}");
                client.player.getFoodData().readAdditionalSaveData(net.minecraft.world.level.storage.TagValueInput.create(
                    ProblemReporter.DISCARDING, world.registryAccess(), food));
            }
            client.player.clearFire();
            var from = client.player.chunkPosition();
            client.player.setPos(8.5, 80, 5.5);
            // A range plot can leave the floor outside the client's sent chunks.
            if (!from.equals(client.player.chunkPosition())) sendChunks(client);
            client.player.setYRot(0);
            client.player.setXRot(0);
            client.player.setDeltaMovement(Vec3.ZERO);
            client.held = null;
            accept(client.player);
        }
        // A dying cube splits as it goes.
        for (int i = 0; i < 2; i++) for (var entity : entities()) entity.discard();
        command("fill 0 78 0 15 90 15 air");
        command("fill 0 79 0 15 79 15 stone");
        // What stood on the old floor may have dropped as an item.
        if (affected) for (var entity : entities()) entity.discard();
        for (int i = 0; i < 2; i++) tick();
        names.clear();
        shown.clear();
        met.clear();
        for (var entry : clients.entrySet()) {
            names.put(entry.getValue().player.getId(), entry.getKey());
            entry.getValue().lines.clear();
        }
        events.clear();
    }

    static final class MinecraftClock {
        static java.lang.reflect.Field field;
        static void advance(ServerLevel world) throws Exception {
            if (field == null) {
                field = net.minecraft.server.MinecraftServer.class.getDeclaredField("tickCount");
                field.setAccessible(true);
            }
            field.setInt(world.getServer(), field.getInt(world.getServer()) + 1);
        }
    }

    static final class MobProbeName {
        static String of(Entity entity) { return BuiltInRegistries.ENTITY_TYPE.getKey(entity.getType()).getPath(); }
    }

    /** Hears every game event near the plot. */
    record Ear(BlockPos at) implements GameEventListener {
        @Override public PositionSource getListenerSource() { return new BlockPositionSource(at); }
        @Override public int getListenerRadius() { return 8; }
        @Override public boolean handleGameEvent(ServerLevel level, Holder<GameEvent> event, GameEvent.Context context, Vec3 pos) {
            if (BlockPos.containing(pos).getY() >> 4 != at.getY() >> 4) return false;
            var source = context.sourceEntity();
            if (affected) {
                events.add(EventProbe.row(source, context.affectedState(), event, pos));
                return false;
            }
            events.add(event.unwrapKey().orElseThrow().identifier().getPath() + " " + MobProbe.vector(pos) + " "
                + (source == null ? "-" : source instanceof Player ? names.get(source.getId()) : MobProbeName.of(source)));
            return false;
        }
    }

    /** Keeps the packets about entities, sounds and particles as their wire bytes. */
    static final class Watcher extends MobProbe.CombatClient {
        final List<String> lines = new ArrayList<>();
        ServerPlayer player;
        String held;
        Map<String, Integer> counts = Map.of();
        /** Its last step came with the end of its tick. */
        boolean moved;
        final java.util.Set<Integer> sent = new java.util.HashSet<>();

        @Override public void send(Packet<?> packet, io.netty.channel.ChannelFutureListener listener, boolean flush) {
            switch (packet) {
                case ClientboundLevelChunkWithLightPacket chunk -> { if (chunk.z() == 0) sent.add(chunk.x()); }
                case ClientboundBundlePacket bundle -> bundle.subPackets().forEach(this::send);
                case ClientboundSoundPacket p -> add("sound", ClientboundSoundPacket.STREAM_CODEC, p, 0, 8,
                    p.getSound().value().location().getPath() + " " + p.getSource() + " " + p.getX() + "," + p.getY() + "," + p.getZ() + " " + p.getVolume() + " " + p.getPitch());
                case ClientboundSoundEntityPacket p -> add("voice", ClientboundSoundEntityPacket.STREAM_CODEC, p, 0, 8,
                    p.getSound().value().location().getPath() + " " + p.getSource() + " " + name(p.getId()) + " " + p.getVolume() + " " + p.getPitch());
                case ClientboundLevelParticlesPacket p -> add("particles", ClientboundLevelParticlesPacket.STREAM_CODEC, p, 0, 0, p.toString());
                case ClientboundLevelEventPacket p -> add("level", ClientboundLevelEventPacket.STREAM_CODEC, p, 0, 0, p.toString());
                case ClientboundEntityEventPacket p -> {
                    var entity = p.getEntity(world);
                    if (entity != null) lines.add("event " + name(entity.getId()) + " " + p.getEventId());
                }
                case ClientboundAddEntityPacket p -> {
                    if (!names.containsKey(p.getId()) && world.getEntity(p.getId()) == null) return;
                    lines.add("add " + name(p.getId()) + " " + BuiltInRegistries.ENTITY_TYPE.getKey(p.getType()).getPath() + " "
                        + MobProbe.vector(new Vec3(p.getX(), p.getY(), p.getZ())) + " " + p.getYRot() + " " + p.getXRot()
                        + " " + p.getYHeadRot() + " " + p.getData());
                    if (pairingBytes) add("spawn " + name(p.getId()), ClientboundAddEntityPacket.STREAM_CODEC, p, p.getId(), 0, "");
                }
                case ClientboundRemoveEntitiesPacket p -> p.entityIds().forEach((int id) -> lines.add("remove " + name(id)));
                case ClientboundSetEntityDataPacket p -> {
                    if (!mine(p.id()))
                        add("data " + name(p.id()), ClientboundSetEntityDataPacket.STREAM_CODEC, p, p.id(), 0, p.packedItems().toString());
                }
                case ClientboundSetEquipmentPacket p -> add("equip " + name(p.getEntity()), ClientboundSetEquipmentPacket.STREAM_CODEC, p, p.getEntity(), 0, p.getSlots().toString());
                case ClientboundUpdateAttributesPacket p -> {
                    if (!mine(p.getEntityId()))
                        add("attributes " + name(p.getEntityId()), ClientboundUpdateAttributesPacket.STREAM_CODEC, p, p.getEntityId(), 0, p.getValues().toString());
                }
                case ClientboundDamageEventPacket p -> lines.add("damage " + name(p.entityId()) + " " + p.sourceType().value().msgId());
                case ClientboundHurtAnimationPacket p -> lines.add("hurt " + name(p.id()));
                case ClientboundSetEntityMotionPacket p -> lines.add("motion " + name(p.id()) + " " + MobProbe.vector(p.movement()));
                case ClientboundPlayerPositionPacket p -> lines.add("correction " + p.change());
                case ClientboundSetPassengersPacket p -> lines.add("riders " + name(p.getVehicle()) + " "
                    + java.util.Arrays.stream(p.getPassengers()).mapToObj(StandProbe::name).toList());
                case ClientboundEntityPositionSyncPacket p -> add("sync " + name(p.id()), ClientboundEntityPositionSyncPacket.STREAM_CODEC, p, p.id(), 0, p.position().toString());
                case ClientboundSetCameraPacket p -> {
                    var entity = p.getEntity(world);
                    lines.add("camera " + (entity == null ? "-" : name(entity.getId())));
                }
                case ClientboundAnimatePacket p -> lines.add("animate " + name(p.getId()) + " " + p.getAction());
                case ClientboundTeleportEntityPacket p -> add("teleport " + name(p.id()), ClientboundTeleportEntityPacket.STREAM_CODEC, p, p.id(), 0, p.change().toString());
                case ClientboundMoveMinecartPacket p -> {
                    var buffer = new RegistryFriendlyByteBuf(Unpooled.buffer(), world.registryAccess());
                    ClientboundMoveMinecartPacket.STREAM_CODEC.encode(buffer, p);
                    lines.add("steps " + name(buffer.readVarInt()) + " " + ByteBufUtil.hexDump(buffer));
                    buffer.release();
                }
                case ClientboundMoveEntityPacket p -> {
                    var entity = p.getEntity(world);
                    if (entity != null && !mine(entity.getId())) lines.add("move " + name(entity.getId()) + " " + p.getPositionDelta()
                        + " " + p.getYRot() + " " + p.getXRot() + " " + p.hasPosition() + " " + p.hasRotation() + " " + p.isOnGround());
                }
                case ClientboundOpenSignEditorPacket p when watched != null -> lines.add("editor " + p);
                case ClientboundBlockUpdatePacket p when watched(p.getPos()) -> lines.add("block " + p.getPos().toShortString() + " " + p.getBlockState());
                case ClientboundSectionBlocksUpdatePacket p when watched != null ->
                    p.runUpdates((pos, state) -> {
                        if (watched(pos)) lines.add("block " + pos.toShortString() + " " + state);
                    });
                case ClientboundBlockEntityDataPacket p when watched(p.getPos()) -> lines.add("entity " + p.getPos().toShortString() + " " + p.getTag());
                case ClientboundBlockEventPacket p when watched(p.getPos()) ->
                    lines.add("action " + p.getPos().toShortString() + " " + p.getB0() + " " + p.getB1());
                case ClientboundUpdateMobEffectPacket p when watched != null -> lines.add("effect " + name(p.getEntityId()) + " "
                    + p.getEffect().unwrapKey().orElseThrow().identifier().getPath() + " " + p.getEffectAmplifier() + " " + p.getEffectDurationTicks()
                    + " " + p.isEffectAmbient() + " " + p.isEffectVisible() + " " + p.effectShowsIcon() + " " + p.shouldBlend());
                case ClientboundRemoveMobEffectPacket p when watched != null -> lines.add("cured " + name(p.entityId()));
                default -> {}
            }
        }

        boolean mine(int id) { return names.containsKey(id) && clients.containsKey(names.get(id)); }

        @SuppressWarnings({"unchecked", "rawtypes"})
        void add(String kind, net.minecraft.network.codec.StreamCodec codec, Packet<?> packet, int id, int tail, String note) {
            var buffer = new RegistryFriendlyByteBuf(Unpooled.buffer(), world.registryAccess());
            codec.encode(buffer, packet);
            if (id != 0) buffer.readVarInt();
            var hex = ByteBufUtil.hexDump(buffer, buffer.readerIndex(), buffer.readableBytes() - tail);
            buffer.release();
            lines.add(kind + " " + hex + " # " + note);
        }
    }
}
