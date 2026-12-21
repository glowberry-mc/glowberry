import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.Connection;
import net.minecraft.network.chat.contents.TranslatableContents;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.ClientboundAddEntityPacket;
import net.minecraft.network.protocol.game.ClientboundBundlePacket;
import net.minecraft.network.protocol.game.ClientboundGameEventPacket;
import net.minecraft.network.protocol.game.ClientboundSetTimePacket;
import net.minecraft.network.protocol.game.ClientboundSystemChatPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.stats.Stats;
import net.minecraft.world.Difficulty;
import net.minecraft.world.effect.MobEffectInstance;
import net.minecraft.world.effect.MobEffects;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.MobCategory;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.enchantment.Enchantments;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LocalMobCapCalculator;
import net.minecraft.world.level.NaturalSpawner;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.properties.BedPart;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.block.state.properties.SlabType;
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
            if (args.length != 0 && args[0].equals("categories")) {
                categories(server.overworld());
                System.exit(0);
            }
            if (args.length != 0 && args[0].equals("animal-light")) {
                animalLight(server.overworld());
                System.exit(0);
            }
            if (args.length != 0 && args[0].equals("cart")) {
                cart(server.overworld());
                System.exit(0);
            }
            if (args.length != 0 && args[0].equals("pearls")) {
                pearls(server.overworld());
                System.exit(0);
            }
            if (args.length != 0) {
                reload(server.overworld());
                System.exit(0);
            }
            try (var out = new PrintWriter("respawn.txt");
                 var binding = new PrintWriter("bind.txt")) {
                for (var key : List.of(Level.OVERWORLD, Level.NETHER)) {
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
                            if (System.getenv("GLOWBERRY_BORDER_PLOT") != null) {
                                var source = server.createCommandSourceStack();
                                for (String cmd : List.of("worldborder center 8 8", "worldborder set 4")) {
                                    server.getCommands().performPrefixedCommand(source, cmd);
                                }
                                log.println("border");
                                radius(log, world, player);
                                server.getCommands().performPrefixedCommand(source, "worldborder set 59999968");
                                server.getCommands().performPrefixedCommand(source, "worldborder center 0.0 0.0");
                            }
                        }
                    } else {
                        sample(out, world, player, "empty", 45, false, false);
                        sample(out, world, player, "empty", 45, true, true);
                    }
                }
            }
            scenarios(server.overworld());
            // Leave the completed save untouched by logout or shutdown.
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    // Straddle chunk boundaries with the bed and the exit.
    static final BlockPos EDGE = new BlockPos(31, 160, 15);
    static final GameProfile PROFILE = new GameProfile(new UUID(0, 75), "Resting");

    static class Recorder extends Connection {
        final List<Packet<?>> packets = new ArrayList<>();

        Recorder() { super(PacketFlow.SERVERBOUND); }
        @Override public <T extends net.minecraft.network.PacketListener> void setupInboundProtocol(
            net.minecraft.network.ProtocolInfo<T> protocol, T listener) {}
        @Override public void send(Packet<?> packet, io.netty.channel.ChannelFutureListener listener, boolean flush) {
            if (packet instanceof ClientboundBundlePacket bundle) bundle.subPackets().forEach(this::send);
            else packets.add(packet);
        }

        void progress(PrintWriter log, String action) {
            log.print(action);
            for (var packet : packets) {
                if (packet instanceof ClientboundSystemChatPacket chat && chat.overlay()
                    && chat.content().getContents() instanceof TranslatableContents text
                    && text.getKey().startsWith("sleep.")) {
                    log.print(" " + text.getKey());
                    for (var arg : text.getArgs()) log.print(" " + arg);
                }
            }
            log.println();
            packets.clear();
        }
    }

    static ServerPlayer connect(ServerLevel world, GameProfile profile, Recorder recorder) {
        var server = world.getServer();
        var player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
        player.setPos(10.5, 160, 8.5);
        server.getPlayerList().placeNewPlayer(recorder, player, CommonListenerCookie.createInitial(profile, false));
        player.setGameMode(GameType.SURVIVAL);
        player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        return player;
    }

    static void bed(ServerLevel world, BlockPos head) {
        var bed = Blocks.BED.red().defaultBlockState().setValue(BlockStateProperties.HORIZONTAL_FACING, Direction.NORTH);
        world.setBlock(head, bed.setValue(BlockStateProperties.BED_PART, BedPart.HEAD), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
        world.setBlock(head.south(), bed.setValue(BlockStateProperties.BED_PART, BedPart.FOOT), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
    }

    static void use(ServerLevel world, ServerPlayer player, BlockPos head) {
        player.setPos(head.getX() + 1.5, head.getY(), head.getZ() + 0.5);
        player.setRespawnPosition(null, false);
        var click = new BlockHitResult(Vec3.atCenterOf(head), Direction.UP, head, false);
        world.getBlockState(head).useWithoutItem(world, player, click);
    }

    static void conditions(PrintWriter log, ServerLevel world, ServerPlayer player) {
        for (var kind : List.of(Blocks.STONE, Blocks.GLASS, Blocks.OAK_SLAB, Blocks.OAK_TRAPDOOR,
                Blocks.OAK_FENCE, Blocks.OAK_SIGN, Blocks.CHEST, Blocks.OAK_LEAVES, Blocks.GLOWSTONE, Blocks.ICE)) {
            for (boolean top : kind == Blocks.OAK_SLAB ? new boolean[]{false, true} : new boolean[]{false}) {
                var state = kind.defaultBlockState();
                if (top) state = state.setValue(BlockStateProperties.SLAB_TYPE, SlabType.TOP);
                for (var half : List.of(SITE, SITE.south())) {
                    world.setBlock(half.above(), state, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                    use(world, player, SITE);
                    log.printf("roof %s %b %b %b %b%n", BuiltInRegistries.BLOCK.getKey(kind), top, half.equals(SITE),
                        player.getRespawnConfig() != null, player.isSleeping());
                    if (player.isSleeping()) player.stopSleepInBed(true, true);
                    world.setBlock(half.above(), Blocks.AIR.defaultBlockState(), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                }
            }
        }
        for (var type : List.of(EntityTypes.ZOMBIE, EntityTypes.HOGLIN, EntityTypes.ZOGLIN,
                EntityTypes.PIGLIN, EntityTypes.PIGLIN_BRUTE, EntityTypes.SLIME, EntityTypes.GHAST,
                EntityTypes.MAGMA_CUBE, EntityTypes.ENDERMAN, EntityTypes.ZOMBIFIED_PIGLIN)) {
            for (double y : type == EntityTypes.ZOMBIE ? new double[]{153, 153.1, 160, 164.9, 165, 165.1} : new double[]{160}) {
                var mob = type.create(world, EntitySpawnReason.COMMAND);
                mob.setPos(11.5, y, 8.5);
                if (!world.addFreshEntity(mob)) throw new AssertionError(type);
                if (world.getEntity(mob.getId()) == null) throw new AssertionError("Mob outside ticking area");
                use(world, player, SITE);
                log.printf("mob %s %s %b %b%n", EntityType.getKey(type), y, player.getRespawnConfig() != null, player.isSleeping());
                if (player.isSleeping()) player.stopSleepInBed(true, true);
                mob.discard();
            }
        }
    }

    static void hits(PrintWriter log, ServerLevel world, ServerPlayer player) {
        var boots = new ItemStack(Items.DIAMOND_BOOTS);
        boots.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.FROST_WALKER), 1);
        var sources = world.damageSources();
        for (String kind : new String[]{"normal", "zero", "cooldown", "immune", "creative", "fire_resistance"}) {
            player.setInvulnerableTime(0);
            player.setHealth(20);
            var source = sources.magic();
            switch (kind) {
                case "cooldown" -> player.hurtServer(world, source, 3);
                case "immune" -> {
                    player.setItemSlot(EquipmentSlot.FEET, boots);
                    source = sources.hotFloor();
                }
                case "creative" -> player.setGameMode(GameType.CREATIVE);
                case "fire_resistance" -> {
                    player.addEffect(new MobEffectInstance(MobEffects.FIRE_RESISTANCE, 100));
                    source = sources.onFire();
                }
            }
            use(world, player, SITE);
            if (!player.isSleeping()) throw new AssertionError(kind);
            float health = player.getHealth();
            player.hurtServer(world, source, kind.equals("zero") ? 0 : 1);
            log.printf("%s %s %b%n", kind, health - player.getHealth(), player.isSleeping());
            if (player.isSleeping()) player.stopSleepInBed(true, true);
            player.setItemSlot(EquipmentSlot.FEET, ItemStack.EMPTY);
            player.setGameMode(GameType.SURVIVAL);
            player.removeAllEffects();
        }
    }

    static void villager(PrintWriter log, ServerLevel world, ServerPlayer player) {
        var villager = EntityTypes.VILLAGER.create(world, EntitySpawnReason.COMMAND);
        villager.setPos(8.5, 160, 8.5);
        world.addFreshEntity(villager);
        villager.startSleeping(SITE);
        if (!villager.isSleeping()) throw new AssertionError();
        world.destroyBlock(SITE, false);
        log.printf("broken %b%n", villager.isSleeping());
        villager.tick();
        log.printf("tick %b%n", villager.isSleeping());
        bed(world, SITE);
        use(world, player, SITE);
        log.printf("replaced %b %b%n", villager.isSleeping(), player.isSleeping());
        if (player.isSleeping()) player.stopSleepInBed(true, true);
        villager.startSleeping(SITE);
        world.destroyBlock(SITE, false);
        bed(world, SITE);
        use(world, player, SITE);
        log.printf("immediate %b %b%n", villager.isSleeping(), player.isSleeping());
        villager.tick();
        log.printf("next %b %b%n", villager.isSleeping(), player.isSleeping());
        if (player.isSleeping()) player.stopSleepInBed(true, true);
        villager.discard();
    }

    static void progress(PrintWriter log, ServerLevel world, ServerPlayer player, Recorder recorder, ServerPlayer other) {
        var second = SITE.west(2);
        bed(world, second);
        recorder.packets.clear();
        use(world, player, SITE);
        recorder.progress(log, "first");
        use(world, other, second);
        recorder.progress(log, "second");
        other.stopSleepInBed(true, true);
        recorder.progress(log, "wake");
        other.setGameMode(GameType.SPECTATOR);
        recorder.progress(log, "spectator");
        other.setGameMode(GameType.SURVIVAL);
        recorder.progress(log, "survival");
        use(world, other, second);
        recorder.progress(log, "again");
        world.getServer().getPlayerList().remove(other);
        recorder.progress(log, "disconnect");
        player.stopSleepInBed(true, true);
        recorder.progress(log, "last");
        var newcomer = connect(world, new GameProfile(UUID.randomUUID(), "New"), new Recorder());
        recorder.progress(log, "empty_join");
        use(world, player, SITE);
        recorder.progress(log, "restart");
        world.getServer().getPlayerList().remove(newcomer);
        recorder.progress(log, "awake_leave");
        player.stopSleepInBed(true, true);
        recorder.progress(log, "end");
        use(world, player, SITE);
        recorder.progress(log, "alone");
        var late = connect(world, new GameProfile(UUID.randomUUID(), "Late"), new Recorder());
        recorder.progress(log, "awake_join");
        bed(world, second);
        use(world, late, second);
        recorder.progress(log, "both");
        late.setGameMode(GameType.SPECTATOR);
        recorder.progress(log, "sleeping_spectator");
        for (int i = 0; i < 102; i++) {
            world.tick(() -> true);
            player.doTick();
        }
        recorder.progress(log, "dawn");
    }

    static ServerPlayer deathPackets(PrintWriter log, ServerLevel world, ServerPlayer player,
                                    Recorder recorder, ServerPlayer other) {
        var server = world.getServer();
        var list = server.getPlayerList();
        world.getWeatherData().setRaining(true);
        world.setRainLevel(1);
        world.updateSkyBrightness();
        player.setRespawnPosition(new ServerPlayer.RespawnConfig(
            LevelData.RespawnData.of(world.dimension(), SITE, 90, 0), false), false);
        world.getChunkSource().move(other);
        world.tick(() -> true);
        player.setPos(520.5, 160, 8.5);
        world.getChunkSource().move(player);
        world.tick(() -> true);
        if (!player.getChunkTrackingView().contains(32, 0)) throw new AssertionError("Player did not leave spawn");
        player.kill(world);
        recorder.packets.clear();
        var back = list.respawn(player, false, Entity.RemovalReason.KILLED);
        back.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        for (int i = 0; i < 20; i++) {
            for (int task = 0; task < 64 && world.getChunkSource().pollTask(); task++) {}
            world.tick(() -> true);
            back.doTick();
            other.doTick();
            world.getChunkSource().move(back);
            back.connection.chunkSender.sendNextChunks(back);
            back.connection.chunkSender.onChunkBatchReceivedByClient(10);
        }
        log.printf("%s %b %b %b %b %b%n", world.dimension().identifier(), back.getChunkTrackingView().contains(0, 0),
            back.getChunkTrackingView().contains(32, 0),
            recorder.packets.stream().anyMatch(p -> p instanceof ClientboundSetTimePacket),
            recorder.packets.stream().anyMatch(p -> p instanceof ClientboundGameEventPacket e
                && e.getEvent() == ClientboundGameEventPacket.START_RAINING),
            recorder.packets.stream().anyMatch(p -> p instanceof ClientboundAddEntityPacket a && a.getId() == other.getId()));
        return back;
    }

    static void reload(ServerLevel world) throws Exception {
        try (var log = new PrintWriter("reload.txt")) {
            var list = world.getServer().getPlayerList();
            var saved = list.loadPlayerData(new net.minecraft.server.players.NameAndId(PROFILE)).orElseThrow();
            var pos = saved.getIntArray("sleeping_pos").orElseThrow();
            log.printf("%d %d %d %d %b %b%n", pos[0], pos[1], pos[2], saved.getShort("SleepTimer").orElseThrow(),
                world.getBlockState(EDGE).getValue(BlockStateProperties.OCCUPIED),
                world.getBlockState(EDGE.south()).getValue(BlockStateProperties.OCCUPIED));
            var player = new ServerPlayer(world.getServer(), world, PROFILE, ClientInformation.createDefault());
            player.load(net.minecraft.world.level.storage.TagValueInput.create(net.minecraft.util.ProblemReporter.DISCARDING,
                world.registryAccess(), saved));
            list.placeNewPlayer(new Recorder(), player, CommonListenerCookie.createInitial(PROFILE, false));
            log.printf("%b %b %b %s %s %s %s %s%n", player.isSleeping(),
                world.getBlockState(EDGE).getValue(BlockStateProperties.OCCUPIED),
                world.getBlockState(EDGE.south()).getValue(BlockStateProperties.OCCUPIED),
                player.getX(), player.getY(), player.getZ(), player.getYRot(), player.getXRot());
        }
    }

    static void awaitTicking(ServerLevel world, List<ChunkPos> chunks) throws Exception {
        var server = world.getServer();
        var runTasks = GameTestServer.class.getDeclaredMethod("waitUntilNextTick");
        runTasks.setAccessible(true);
        var clock = net.minecraft.server.MinecraftServer.class.getDeclaredField("tickCount");
        clock.setAccessible(true);
        var poll = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        long deadline = System.nanoTime() + 90_000_000_000L;
        while (!chunks.stream().allMatch(world::areEntitiesActuallyLoadedAndTicking)) {
            runTasks.invoke(server);
            clock.setInt(server, clock.getInt(server) + 1);
            for (int i = 0; i < 256 && (boolean)poll.invoke(server); i++) {}
            for (int task = 0; task < 64 && world.getChunkSource().pollTask(); task++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Fixture chunk never started ticking");
        }
    }

    static void prepare(ServerLevel world) throws Exception {
        world.setChunkForced(0, 0, true);
        if (world.dimension() == Level.OVERWORLD) awaitTicking(world, List.of(new ChunkPos(0, 0)));
        for (var pos : BlockPos.betweenClosed(SITE.offset(-3, -1, -3), SITE.offset(3, 0, 3))) {
            world.setBlock(pos, (pos.getY() == 159 ? Blocks.STONE : Blocks.AIR).defaultBlockState(), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
        }
    }

    static Recorder connected() {
        return new Recorder() {
            @Override public boolean isConnected() { return true; }
            @Override public void flushChannel() {}
        };
    }

    static Entity launch(ServerPlayer player) {
        var world = player.level();
        var hand = net.minecraft.world.InteractionHand.MAIN_HAND;
        var stack = new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.ENDER_PEARL, 2);
        player.setItemInHand(hand, stack);
        player.gameMode.useItem(player, world, stack, hand);
        var pearl = world.getEntities(player, player.getBoundingBox().inflate(2),
            e -> e.getType() == net.minecraft.world.entity.EntityTypes.ENDER_PEARL).getFirst();
        pearl.setDeltaMovement(0, 0, 1);
        world.tickNonPassenger(pearl);
        return pearl;
    }

    static void land(PrintWriter out, String action, ServerPlayer player, Entity pearl, ServerLevel world) {
        player.setDeltaMovement(0.5, 0.2, -0.3);
        pearl.setPos(8.5, 160.5, 8.5);
        pearl.setDeltaMovement(0, -1, 0);
        world.tickNonPassenger(pearl);
        var v = player.getDeltaMovement();
        out.printf("%s %s %s %s %s %b %s %s %s %s%n", action, player.getX(), player.getY(), player.getZ(),
            player.getHealth(), pearl.isRemoved(), player.level().dimension().identifier(), v.x, v.y, v.z);
    }

    static void categories(ServerLevel world) throws Exception {
        prepare(world);
        var visitor = player(world, "Visitor", GameType.SURVIVAL);
        visitor.setPos(8.5, 160, 5);
        world.addNewPlayer(visitor);
        var server = world.getServer();
        server.setDifficulty(Difficulty.NORMAL, true);
        var area = new net.minecraft.world.phys.AABB(SITE).inflate(12);
        try (var out = new PrintWriter("categories.txt")) {
            var attribute = net.minecraft.world.attribute.EnvironmentAttributes.NATURAL_MOB_SPAWNS;
            for (var biome : world.registryAccess().lookupOrThrow(Registries.BIOME).listElements().toList()) {
                var settings = biome.value().getAttributes().get(attribute);
                if (settings == null) continue;
                var lists = settings.applyModifier(net.minecraft.world.level.biome.MobSpawnSettings.EMPTY);
                for (var category : MobCategory.values()) {
                    int ticket = 0;
                    for (var row : lists.getMobsToSpawn(category).unwrap()) {
                        var spawn = row.value();
                        out.printf("pack %s %d %d %s %d %d %d%n", biome.getRegisteredName(), category.ordinal(),
                            ticket, BuiltInRegistries.ENTITY_TYPE.getKey(spawn.type()), row.weight(),
                            spawn.count().minInclusive(), spawn.count().maxInclusive());
                        ticket += row.weight();
                    }
                }
                for (var type : BuiltInRegistries.ENTITY_TYPE) {
                    var cost = lists.getMobSpawnCost(type);
                    if (cost == null) continue;
                    var field = new net.minecraft.world.level.PotentialCalculator();
                    for (int n = 0; n < 3; n++) {
                        for (int x = 0; x <= 20; x++) {
                            double energy = field.getPotentialEnergyChange(SITE.east(x), cost.charge());
                            out.printf("density %s %s %d %d %s%n", biome.getRegisteredName(),
                                BuiltInRegistries.ENTITY_TYPE.getKey(type), n, x, energy <= cost.energyBudget());
                        }
                        field.addCharge(SITE.above(n), cost.charge());
                    }
                }
            }
            for (var scenario : List.of("day", "allow", "sky", "block", "solid", "near", "outside", "husk", "equipment",
                "midnight", "storm", "peaceful")) {
                server.setDifficulty(scenario.equals("peaceful") ? Difficulty.PEACEFUL : Difficulty.NORMAL, true);
                server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(),
                    "time set " + (scenario.equals("midnight") ? 18000 : 6000));
                boolean storm = scenario.equals("storm");
                world.getWeatherData().setRaining(storm);
                world.getWeatherData().setThundering(storm);
                world.setRainLevel(storm ? 1 : 0);
                world.setThunderLevel(storm ? 1 : 0);
                world.updateSkyBrightness();
                world.setBlock(SITE, Blocks.AIR.defaultBlockState(), 3);
                world.setBlock(SITE.east(2), (scenario.equals("solid") ? Blocks.STONE : Blocks.AIR).defaultBlockState(), 3);
                var rules = switch (scenario) {
                    case "day" -> "";
                    case "midnight", "storm" -> ",custom_spawn_rules:{sky_light_limit:{min_inclusive:0,max_inclusive:4}}";
                    case "sky" -> ",custom_spawn_rules:{sky_light_limit:{min_inclusive:0,max_inclusive:14}}";
                    case "block" -> ",custom_spawn_rules:{block_light_limit:{min_inclusive:1,max_inclusive:15}}";
                    default -> ",custom_spawn_rules:{}";
                };
                var gear = scenario.equals("equipment") ? ",equipment:{mainhand:{id:'minecraft:diamond_sword',count:1}}" : "";
                var commands = server.getCommands();
                var source = server.createCommandSourceStack();
                if (scenario.equals("near") || scenario.equals("outside"))
                    commands.performPrefixedCommand(source, "summon zombie " + (scenario.equals("near") ? "13.2" : "13.4") + " 160 8.5");
                if (scenario.equals("husk")) commands.performPrefixedCommand(source, "summon husk 12 160 8.5");
                var nbt = "{Delay:0s,SpawnCount:1s,MaxNearbyEntities:1s,"
                    + "MinSpawnDelay:3s,MaxSpawnDelay:3s,SpawnData:{entity:{id:'minecraft:zombie',Pos:[10.5d,160.0d,8.5d]"
                    + gear + "}" + rules + "}}";
                commands.performPrefixedCommand(source, "setblock 8 160 8 spawner" + nbt);
                var block = (net.minecraft.world.level.block.entity.SpawnerBlockEntity)world.getBlockEntity(SITE);
                net.minecraft.world.level.block.entity.SpawnerBlockEntity.serverTick(world, SITE, world.getBlockState(SITE), block);
                var spawned = world.getEntities(visitor, area, e -> e.position().equals(new Vec3(10.5,160,8.5)));
                boolean equipped = spawned.stream().anyMatch(e -> ((net.minecraft.world.entity.Mob)e).getMainHandItem().is(Items.DIAMOND_SWORD));
                out.printf("spawner %s %d %s %d %s%n", scenario, spawned.size(), equipped,
                    block.saveWithoutMetadata(world.registryAccess()).getIntOr("Delay", -1), nbt);
                world.getEntities(visitor, area).forEach(Entity::discard);
            }
            var field = Level.class.getDeclaredField("random");
            field.setAccessible(true);
            var rng = new net.minecraft.world.level.levelgen.LegacyRandomSource(0);
            field.set(world, rng);
            var source = server.createCommandSourceStack().withSuppressedOutput();
            for (String mode : List.of("trial_chamber", "trial_chamber_ranged", "trial_chamber_melee", "search", "bare", "hard")) {
                server.setDifficulty(mode.equals("hard") ? Difficulty.HARD : Difficulty.NORMAL, true);
                boolean table = mode.startsWith("trial");
                if (table) server.getCommands().performPrefixedCommand(source,
                    "random reset minecraft:equipment/" + mode + " 42 false true");
                for (int seed = 0; seed < (table ? 30 : 120); seed++) {
                    world.setBlock(SITE, Blocks.AIR.defaultBlockState(), 3);
                    String chances = switch (seed % 3) {
                        case 0 -> ",slot_drop_chances:0.25f";
                        case 1 -> ",slot_drop_chances:{head:0.1f,mainhand:0.7f}";
                        default -> "";
                    };
                    String gear = table ? ",equipment:{loot_table:'minecraft:equipment/" + mode + "'" + chances + "}" : "";
                    String entity = table ? ",Pos:[10.5d,160.0d,8.5d]" : mode.equals("search") ? ",NoAI:1b" : "";
                    String nbt = "{Delay:0s,SpawnCount:1s,MinSpawnDelay:3s,MaxSpawnDelay:73s,SpawnData:{entity:{id:'minecraft:zombie'"
                        + entity + "},custom_spawn_rules:{}" + gear + "}}";
                    server.getCommands().performPrefixedCommand(source, "setblock 8 160 8 spawner" + nbt);
                    var block = (net.minecraft.world.level.block.entity.SpawnerBlockEntity)world.getBlockEntity(SITE);
                    if (System.getenv("GLOWBERRY_SPAWNER_OBSTACLE") != null) {
                        double[][] spots = {{6.5, 7.5}, {9.5, 9.5}, {10.5, 6.5}, {7.5, 10.5}, {8.5, 11.5}};
                        var spot = spots[seed % spots.length];
                        server.getCommands().performPrefixedCommand(source,
                            "summon cow " + spot[0] + " 160 " + spot[1] + " {NoAI:1b}");
                        out.printf("obstacle %s %s%n", spot[0], spot[1]);
                    }
                    rng.setSeed(seed * 104729L + 31);
                    net.minecraft.world.level.block.entity.SpawnerBlockEntity.serverTick(world, SITE, world.getBlockState(SITE), block);
                    var spawned = world.getEntities(visitor, area, e -> e.getType() == EntityTypes.ZOMBIE);
                    out.printf("trial %s %d %s %d %d", mode, seed * 104729L + 31, nbt,
                        block.saveWithoutMetadata(world.registryAccess()).getIntOr("Delay", -1), rng.nextInt());
                    for (var e : spawned) {
                        var saved = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                            net.minecraft.util.ProblemReporter.DISCARDING, world.registryAccess());
                        e.saveWithoutId(saved);
                        var data = saved.buildResult();
                        out.printf(" %s %s %s %s %s %s", e.getX(), e.getY(), e.getZ(), ((net.minecraft.world.entity.Mob)e).isBaby(),
                            data.getCompoundOrEmpty("equipment"), data.getCompoundOrEmpty("drop_chances"));
                    }
                    out.println();
                    world.getEntities(visitor, area).forEach(Entity::discard);
                }
            }
        }
    }

    static void awaitLight(ServerLevel world, int cx, int cz) throws InterruptedException {
        var light = world.getChunkSource().getLightEngine();
        for (int dx = -1; dx <= 1; dx++) {
            for (int dz = -1; dz <= 1; dz++) {
                var ready = light.waitForPendingTasks(cx + dx, cz + dz);
                for (int i = 0; i < 30000 && !ready.isDone(); i++) {
                    light.tryScheduleUpdate();
                    world.getChunkSource().pollTask();
                    Thread.sleep(1);
                }
                if (!ready.isDone()) throw new IllegalStateException("Light did not settle");
            }
        }
    }

    static void animalLight(ServerLevel world) throws Exception {
        prepare(world);
        var visitor = player(world, "Visitor", GameType.SURVIVAL);
        visitor.setPos(8.5, 160, 5);
        world.addNewPlayer(visitor);
        var server = world.getServer();
        var commands = server.getCommands();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        server.setDifficulty(Difficulty.NORMAL, true);
        var leaves = Blocks.OAK_LEAVES.defaultBlockState().setValue(BlockStateProperties.PERSISTENT, true);
        var air = Blocks.AIR.defaultBlockState();
        var target = SITE.east(2);
        var spawnerArea = new net.minecraft.world.phys.AABB(SITE).inflate(12);

        try (var out = new PrintWriter("animal-light.txt")) {
            // 1. Spawners set to farm animals across day/night, sky/block light and floors.
            for (var time : List.of("day", "night")) {
                commands.performPrefixedCommand(source, "time set " + (time.equals("night") ? 18000 : 6000));
                world.updateSkyBrightness();
                int darken = world.getSkyDarken();
                for (int sky : new int[]{0, 8, 9, 15}) {
                    int leafY = sky == 15 ? -1 : target.getY() + 14 - sky;
                    for (int y : new int[]{target.getY() + 5, target.getY() + 6, target.getY() + 14}) {
                        var state = y == leafY ? leaves : air;
                        for (int x = -8; x <= 28; x++) {
                            for (int z = -8; z <= 28; z++) {
                                world.setBlock(new BlockPos(x, y, z), state, 2);
                            }
                        }
                    }
                    for (int blockLight : new int[]{0, 8, 9, 15}) {
                        world.setBlock(target, blockLight == 15
                            ? Blocks.LIGHT.defaultBlockState().setValue(BlockStateProperties.LEVEL, 15) : air, 2);
                        world.setBlock(target.above(2), blockLight == 8 || blockLight == 9
                            ? Blocks.LIGHT.defaultBlockState().setValue(BlockStateProperties.LEVEL, blockLight + 2) : air, 2);
                        awaitLight(world, target.getX() >> 4, target.getZ() >> 4);
                        int gotSky = world.getBrightness(net.minecraft.world.level.LightLayer.SKY, target);
                        int gotBlock = world.getBrightness(net.minecraft.world.level.LightLayer.BLOCK, target);
                        if (gotSky != sky || gotBlock != blockLight) {
                            throw new AssertionError("spawner light mismatch: want sky=" + sky + " block=" + blockLight
                                + " got sky=" + gotSky + " block=" + gotBlock);
                        }
                        for (var animal : List.of("minecraft:cow", "minecraft:sheep", "minecraft:pig", "minecraft:chicken", "minecraft:mooshroom")) {
                            var floors = animal.equals("minecraft:mooshroom")
                                ? List.of(Blocks.MYCELIUM, Blocks.GRASS_BLOCK, Blocks.STONE)
                                : List.of(Blocks.GRASS_BLOCK, Blocks.STONE);
                            for (var floor : floors) {
                                world.setBlock(target.below(), floor.defaultBlockState(), 2);
                                world.setBlock(SITE, air, 3);
                                var nbt = "{Delay:0s,SpawnCount:1s,MaxNearbyEntities:1s,MinSpawnDelay:3s,MaxSpawnDelay:3s,"
                                    + "SpawnData:{entity:{id:'" + animal + "',Pos:[10.5d,160.0d,8.5d]}}}";
                                commands.performPrefixedCommand(source, "setblock 8 160 8 spawner" + nbt);
                                var be = (net.minecraft.world.level.block.entity.SpawnerBlockEntity) world.getBlockEntity(SITE);
                                net.minecraft.world.level.block.entity.SpawnerBlockEntity.serverTick(world, SITE, world.getBlockState(SITE), be);
                                var spawned = world.getEntities(visitor, spawnerArea, e -> e.position().equals(new Vec3(10.5, 160, 8.5)));
                                out.printf("spawner %s %s %s %d %d %d %d%n",
                                    animal, BuiltInRegistries.BLOCK.getKey(floor), time, sky, blockLight, darken, spawned.size());
                                world.getEntities(visitor, spawnerArea).forEach(Entity::discard);
                            }
                        }
                    }
                }
            }

            // 2. Chunk population in plains chunk (1, -3) with seed 42 (4 pigs on lit grass).
            var origin = new ChunkPos(1, -3);
            int minX = origin.getMinBlockX();
            int minZ = origin.getMinBlockZ();
            for (int cx = origin.x() - 1; cx <= origin.x() + 1; cx++) {
                for (int cz = origin.z() - 1; cz <= origin.z() + 1; cz++) {
                    world.getChunk(cx, cz);
                }
            }
            commands.performPrefixedCommand(source, "fillbiome " + minX + " 60 " + minZ + " " + (minX + 15) + " 70 " + (minZ + 15) + " minecraft:plains");
            commands.performPrefixedCommand(source, "fillbiome " + minX + " 312 " + minZ + " " + (minX + 15) + " 319 " + (minZ + 15) + " minecraft:plains");
            var popArea = new net.minecraft.world.phys.AABB(minX - 2, 60, minZ - 2, minX + 18, 80, minZ + 18);
            var probePos = new BlockPos(minX + 6, 64, minZ + 3);
            for (var time : List.of("day", "night")) {
                commands.performPrefixedCommand(source, "time set " + (time.equals("night") ? 18000 : 6000));
                world.updateSkyBrightness();
                int darken = world.getSkyDarken();
                for (var floor : List.of(Blocks.GRASS_BLOCK, Blocks.STONE)) {
                    for (int x = minX - 16; x <= minX + 31; x++) {
                        for (int z = minZ - 16; z <= minZ + 31; z++) {
                            world.setBlock(new BlockPos(x, 63, z), floor.defaultBlockState(), 2);
                            for (int y = 64; y <= 67; y++) {
                                world.setBlock(new BlockPos(x, y, z), air, 2);
                            }
                        }
                    }
                    for (int sky : new int[]{0, 8, 9, 15}) {
                        int leafY = sky == 15 ? -1 : 64 + 14 - sky;
                        for (int y : new int[]{64 + 5, 64 + 6, 64 + 14}) {
                            var state = y == leafY ? leaves : air;
                            for (int x = minX - 16; x <= minX + 31; x++) {
                                for (int z = minZ - 16; z <= minZ + 31; z++) {
                                    world.setBlock(new BlockPos(x, y, z), state, 2);
                                }
                            }
                        }
                        for (int blockLight : new int[]{0, 8, 9, 15}) {
                            var atY64 = blockLight == 15
                                ? Blocks.LIGHT.defaultBlockState().setValue(BlockStateProperties.LEVEL, 15) : air;
                            var atY66 = blockLight == 8 || blockLight == 9
                                ? Blocks.LIGHT.defaultBlockState().setValue(BlockStateProperties.LEVEL, blockLight + 2) : air;
                            for (int x = minX; x <= minX + 15; x++) {
                                for (int z = minZ; z <= minZ + 15; z++) {
                                    world.setBlock(new BlockPos(x, 64, z), atY64, 2);
                                    world.setBlock(new BlockPos(x, 66, z), atY66, 2);
                                }
                            }
                            awaitLight(world, origin.x(), origin.z());
                            int gotSky = world.getBrightness(net.minecraft.world.level.LightLayer.SKY, probePos);
                            int gotBlock = world.getBrightness(net.minecraft.world.level.LightLayer.BLOCK, probePos);
                            if (gotSky != sky || gotBlock != blockLight) {
                                throw new AssertionError("population light mismatch: want sky=" + sky + " block=" + blockLight
                                    + " got sky=" + gotSky + " block=" + gotBlock);
                            }
                            var random = new net.minecraft.world.level.levelgen.WorldgenRandom(
                                new net.minecraft.world.level.levelgen.LegacyRandomSource(0));
                            random.setDecorationSeed(42L, minX, minZ);
                            NaturalSpawner.spawnMobsForChunkGeneration(world, origin.getWorldPosition().atY(world.getMaxY()), origin, random);
                            var spawned = world.getEntities(visitor, popArea);
                            out.printf("population minecraft:plains %s %s %d %d %d %d%n",
                                BuiltInRegistries.BLOCK.getKey(floor), time, sky, blockLight, darken, spawned.size());
                            spawned.forEach(Entity::discard);
                        }
                    }
                }
            }

            // 3. Striped light in chunk population: dark at first sample (22, 64, -45), lit at second (23, 64, -46).
            commands.performPrefixedCommand(source, "time set 6000");
            world.updateSkyBrightness();
            for (int x = minX - 16; x <= minX + 31; x++) {
                for (int z = minZ - 16; z <= minZ + 31; z++) {
                    world.setBlock(new BlockPos(x, 63, z), Blocks.GRASS_BLOCK.defaultBlockState(), 2);
                    for (int y = 64; y <= 67; y++) {
                        world.setBlock(new BlockPos(x, y, z), air, 2);
                    }
                    world.setBlock(new BlockPos(x, 64 + 5, z), air, 2);
                    world.setBlock(new BlockPos(x, 64 + 6, z), air, 2);
                    world.setBlock(new BlockPos(x, 64 + 14, z), leaves, 2);
                }
            }
            world.setBlock(new BlockPos(minX + 7, 66, minZ + 2),
                Blocks.LIGHT.defaultBlockState().setValue(BlockStateProperties.LEVEL, 11), 2);
            awaitLight(world, origin.x(), origin.z());
            var darkFirst = new BlockPos(minX + 6, 64, minZ + 3);
            var litSecond = new BlockPos(minX + 7, 64, minZ + 2);
            var random = new net.minecraft.world.level.levelgen.WorldgenRandom(
                new net.minecraft.world.level.levelgen.LegacyRandomSource(0));
            random.setDecorationSeed(42L, minX, minZ);
            NaturalSpawner.spawnMobsForChunkGeneration(world, origin.getWorldPosition().atY(world.getMaxY()), origin, random);
            var striped = world.getEntities(visitor, popArea);
            out.printf("population-striped %d %d %d %d %d%n",
                world.getBrightness(net.minecraft.world.level.LightLayer.SKY, darkFirst),
                world.getBrightness(net.minecraft.world.level.LightLayer.BLOCK, darkFirst),
                world.getBrightness(net.minecraft.world.level.LightLayer.SKY, litSecond),
                world.getBrightness(net.minecraft.world.level.LightLayer.BLOCK, litSecond),
                striped.size());
            striped.forEach(Entity::discard);

            // 4. Half-lit chunk (sky 0, block light 15 at y=66 over x=11..15, so x<=6 is dark (<=8) and x>=7 is lit (>=9)):
            // pins stop vs step on dark first samples (including seed 42 at x=6).
            world.setBlock(new BlockPos(minX + 7, 66, minZ + 2), air, 2);
            var light15 = Blocks.LIGHT.defaultBlockState().setValue(BlockStateProperties.LEVEL, 15);
            for (int x = minX + 11; x <= minX + 15; x++) {
                for (int z = minZ; z <= minZ + 15; z++) {
                    world.setBlock(new BlockPos(x, 66, z), light15, 2);
                }
            }
            awaitLight(world, origin.x(), origin.z());
            var darkEdge = new BlockPos(minX + 6, 64, minZ + 3);
            var litEdge = new BlockPos(minX + 7, 64, minZ + 3);
            if (world.getBrightness(net.minecraft.world.level.LightLayer.SKY, darkEdge) != 0
                || world.getBrightness(net.minecraft.world.level.LightLayer.BLOCK, darkEdge) != 8
                || world.getBrightness(net.minecraft.world.level.LightLayer.SKY, litEdge) != 0
                || world.getBrightness(net.minecraft.world.level.LightLayer.BLOCK, litEdge) != 9) {
                throw new AssertionError("half-lit edge mismatch");
            }
            for (long seed = 1; seed <= 64; seed++) {
                var halfRandom = new net.minecraft.world.level.levelgen.WorldgenRandom(
                    new net.minecraft.world.level.levelgen.LegacyRandomSource(0));
                halfRandom.setDecorationSeed(seed, minX, minZ);
                NaturalSpawner.spawnMobsForChunkGeneration(world, origin.getWorldPosition().atY(world.getMaxY()), origin, halfRandom);
                var halfLit = world.getEntities(visitor, popArea);
                out.printf("population-half-lit %d %d%n", seed, halfLit.size());
                halfLit.forEach(Entity::discard);
            }
        }
    }

    static void cart(ServerLevel world) throws Exception {
        prepare(world);
        var server = world.getServer();
        var visitor = player(world, "Visitor", GameType.SURVIVAL);
        world.addNewPlayer(visitor);
        world.setBlock(SITE.below(), Blocks.STONE.defaultBlockState(), 2);
        world.setBlock(SITE, Blocks.RAIL.defaultBlockState(), 2);
        world.setBlock(SITE.east(2).below(), Blocks.GRASS_BLOCK.defaultBlockState(), 2);
        var area = new net.minecraft.world.phys.AABB(SITE).inflate(12);
        try (var out = new PrintWriter("spawner-cart.txt")) {
            for (var scenario : List.of("near", "far", "disabled", "blocked")) {
                visitor.setPos(8.5, 160, scenario.equals("far") ? 30 : 5);
                world.setBlock(SITE.east(2), (scenario.equals("blocked") ? Blocks.STONE : Blocks.AIR).defaultBlockState(), 2);
                world.getGameRules().set(GameRules.SPAWNER_BLOCKS_WORK, !scenario.equals("disabled"), server);
                server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
                    "summon spawner_minecart 8.5 160 8.5 {Delay:2s,SpawnCount:1s,MaxNearbyEntities:1s,"
                    + "MinSpawnDelay:3s,MaxSpawnDelay:3s,SpawnData:{entity:{id:'minecraft:pig',Pos:[10.5d,160.0d,8.5d]}}}");
                var cart = world.getEntities(visitor, area, e -> e.getType() == EntityTypes.SPAWNER_MINECART).getFirst();
                for (int tick = 1; tick <= 8; tick++) {
                    world.tickNonPassenger(cart);
                    var saved = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                        net.minecraft.util.ProblemReporter.DISCARDING, world.registryAccess());
                    cart.saveWithoutId(saved);
                    var pigs = world.getEntities(visitor, area, e -> e.getType() == EntityTypes.PIG);
                    out.printf("%s %d %d %d%n", scenario, tick, saved.buildResult().getIntOr("Delay", -1), pigs.size());
                    for (var pig : pigs) {
                        if (!pig.position().equals(new Vec3(10.5, 160, 8.5))) throw new AssertionError(pig.position());
                    }
                }
                world.getEntities(visitor, area).forEach(Entity::discard);
            }
        }
    }

    static void pearls(ServerLevel world) throws Exception {
        prepare(world);
        var server = world.getServer();
        var list = server.getPlayerList();
        try (var out = new PrintWriter("pearls.txt")) {
            var recorder = connected();
            var player = connect(world, PROFILE, recorder);
            var pearl = launch(player);
            for (var packet : recorder.packets) {
                if (packet instanceof net.minecraft.network.protocol.game.ClientboundCooldownPacket cooldown) {
                    var buffer = new net.minecraft.network.RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), world.registryAccess());
                    net.minecraft.network.protocol.game.ClientboundCooldownPacket.STREAM_CODEC.encode(buffer, cooldown);
                    out.println("cooldown " + io.netty.buffer.ByteBufUtil.hexDump(buffer));
                    buffer.release();
                }
            }
            var tag = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                net.minecraft.util.ProblemReporter.DISCARDING, world.registryAccess());
            player.saveWithoutId(tag);
            var entries = tag.buildResult().getListOrEmpty("ender_pearls");
            var entry = entries.getCompoundOrEmpty(0);
            out.printf("save %d %s %s%n", entries.size(), entry.getStringOr("id", "-"),
                entry.getStringOr("ender_pearl_dimension", "-"));
            land(out, "impact", player, pearl, world);
            list.remove(player);
            for (boolean vanish : new boolean[]{true, false}) {
                world.getGameRules().set(GameRules.ENDER_PEARLS_VANISH_ON_DEATH, vanish, server);
                player = connect(world, new GameProfile(UUID.randomUUID(), vanish ? "Vanish" : "Keep"), connected());
                player.setPos(8.5, 160, 8.5);
                pearl = launch(player);
                player.kill(world);
                world.tickNonPassenger(pearl);
                out.printf("death %b %b%n", vanish, pearl.isRemoved());
                player.connection.handleClientCommand(new net.minecraft.network.protocol.game.ServerboundClientCommandPacket(
                    net.minecraft.network.protocol.game.ServerboundClientCommandPacket.Action.PERFORM_RESPAWN));
                player = list.getPlayer(player.getUUID());
                player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
                if (!pearl.isRemoved()) {
                    player.setPos(5.5, 160, 5.5);
                    land(out, "respawn", player, pearl, world);
                }
                list.remove(player);
            }
            world.getGameRules().set(GameRules.FALL_DAMAGE, false, server);
            player = connect(world, new GameProfile(UUID.randomUUID(), "NoFall"), connected());
            land(out, "no_fall", player, launch(player), world);
            list.remove(player);
            world.getGameRules().set(GameRules.FALL_DAMAGE, true, server);
            var profile = new GameProfile(UUID.randomUUID(), "Travel");
            player = connect(world, profile, connected());
            pearl = launch(player);
            list.remove(player);
            out.printf("logout %b%n", pearl.isRemoved());
            var saved = list.loadPlayerData(new net.minecraft.server.players.NameAndId(profile)).orElseThrow();
            player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
            player.load(net.minecraft.world.level.storage.TagValueInput.create(net.minecraft.util.ProblemReporter.DISCARDING,
                world.registryAccess(), saved));
            recorder = connected();
            list.placeNewPlayer(recorder, player, CommonListenerCookie.createInitial(profile, false));
            player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
            player.loadAndSpawnEnderPearls(net.minecraft.world.level.storage.TagValueInput.create(
                net.minecraft.util.ProblemReporter.DISCARDING, world.registryAccess(), saved));
            var restored = world.getEntities(player, player.getBoundingBox().inflate(10),
                e -> e.getType() == net.minecraft.world.entity.EntityTypes.ENDER_PEARL);
            out.printf("login %d%n", restored.size());
            var traveller = restored.getFirst();
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
                "execute in minecraft:the_nether run teleport Travel 8.5 160 8.5");
            out.printf("away %s%n", player.level().dimension().identifier());

            traveller.setNoGravity(true);
            traveller.setDeltaMovement(0, 0, 0);
            world.setChunkForced(0, 0, false);
            int before = traveller.tickCount;
            for (int i = 0; i < 100; i++) world.tick(() -> true);
            out.printf("ticking %b%n", traveller.tickCount - before == 100);
            traveller.setPos(8.5, 162, 8.5);
            traveller.setDeltaMovement(80, 0, 0);
            world.tickNonPassenger(traveller);
            out.printf("fast %s %s%n", traveller.getX(), traveller.getDeltaMovement().x);
            recorder.packets.clear();
            land(out, "return", player, traveller, world);
            for (var packet : recorder.packets) {
                if (packet instanceof net.minecraft.network.protocol.game.ClientboundPlayerPositionPacket move)
                    out.printf("flags %d%n", net.minecraft.world.entity.Relative.pack(move.relatives()));
            }
            crossDimensionSpawn(out, world, player);
            // Only force the starting chunks until the player has thrown each pearl.
            var chunks = new ArrayList<ChunkPos>();
            for (int i = 1; i <= 17; i++) {
                chunks.add(new ChunkPos(4 * i, 0));
                world.setChunkForced(4 * i, 0, true);
            }
            awaitTicking(world, chunks);
            var pearls = new ArrayList<Entity>();
            for (var chunk : chunks) {
                player.setPos(chunk.getMinBlockX() + 8.5, 170, 8.5);
                var distant = launch(player);
                distant.setNoGravity(true);
                distant.setDeltaMovement(0, 0, 0.2);
                pearls.add(distant);
                world.setChunkForced(chunk.x(), chunk.z(), false);
                while (player.getCooldowns().isOnCooldown(player.getMainHandItem())) player.getCooldowns().tick();
            }
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
                "execute in minecraft:the_nether run teleport Travel 5.5 160 6.5");
            for (int i = 0; i < 100; i++) {
                for (int task = 0; task < 64 && world.getChunkSource().pollTask(); task++) {}
                world.tick(() -> true);
            }
            out.printf("concurrent %d%n", pearls.stream().filter(p -> !p.isRemoved() && p.getZ() >= 16).count());
        }
    }

    // Keep the launch, departure and impact positions distinct.
    static void crossDimensionSpawn(PrintWriter out, ServerLevel world, ServerPlayer player) {
        var server = world.getServer();
        var nether = server.getLevel(Level.NETHER);
        var area = player.getBoundingBox().inflate(12);
        for (var level : List.of(world, nether))
            level.getEntities(player, area, e -> e.getType() == EntityTypes.ENDERMITE).forEach(Entity::discard);
        player.setGameMode(GameType.CREATIVE);
        for (int trial = 0; trial < 512; trial++) {
            player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
            player.setPos(10.5, 160, 8.5);
            var pearl = launch(player);
            while (player.getCooldowns().isOnCooldown(player.getMainHandItem())) player.getCooldowns().tick();
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
                "execute in minecraft:the_nether run teleport Travel 5.5 160 6.5");
            pearl.setPos(8.5, 160.5, 8.5);
            pearl.setDeltaMovement(0, -1, 0);
            world.tickNonPassenger(pearl);
            for (var level : List.of(world, nether)) {
                for (var mite : level.getEntities(player, area, e -> e.getType() == EntityTypes.ENDERMITE)) {
                    out.printf("mite %s %s %s %s%n", level.dimension().identifier(), mite.getX(), mite.getY(), mite.getZ());
                    return;
                }
            }
        }
        throw new AssertionError("No endermite from 512 returns");
    }

    static void scenarios(ServerLevel world) throws Exception {
        var server = world.getServer();
        for (var old : List.copyOf(world.players())) world.removePlayerImmediately(old, Entity.RemovalReason.DISCARDED);
        server.setDifficulty(Difficulty.NORMAL, true);
        world.getGameRules().set(GameRules.PLAYERS_SLEEPING_PERCENTAGE, 100, server);
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(), "time set 18000");
        world.updateSkyBrightness();
        prepare(world);
        bed(world, SITE);
        var recorder = new Recorder();
        var player = connect(world, PROFILE, recorder);
        player.setPos(9.5, 160, 8.5);
        for (int i = 0; i < 70; i++) {
            world.tick(() -> true);
            player.doTick();
        }
        try (var log = new PrintWriter("conditions.txt")) { conditions(log, world, player); }
        try (var log = new PrintWriter("hits.txt")) { hits(log, world, player); }
        try (var log = new PrintWriter("villager.txt")) { villager(log, world, player); }
        var other = connect(world, new GameProfile(UUID.randomUUID(), "Other"), new Recorder());
        try (var log = new PrintWriter("packets.txt")) {
            player = deathPackets(log, world, player, recorder, other);
            var nether = server.getLevel(Level.NETHER);
            var away = new Recorder();
            var traveller = connect(nether, new GameProfile(UUID.randomUUID(), "Traveller"), away);
            var local = connect(nether, new GameProfile(UUID.randomUUID(), "Local"), new Recorder());
            prepare(nether);
            nether.setBlock(SITE, Blocks.RESPAWN_ANCHOR.defaultBlockState()
                .setValue(BlockStateProperties.RESPAWN_ANCHOR_CHARGES, 2), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
            deathPackets(log, nether, traveller, away, local);
        }
        try (var log = new PrintWriter("progress.txt")) { progress(log, world, player, recorder, other); }
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(), "time set 18000");
        world.updateSkyBrightness();
        for (var pos : BlockPos.betweenClosed(EDGE.offset(-2, -1, -2), EDGE.offset(2, -1, 2))) {
            world.setBlock(pos, Blocks.STONE.defaultBlockState(), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
        }
        bed(world, EDGE);
        player.setYRot(90);
        use(world, player, EDGE);
        player.doTick();
        player.doTick();
        server.saveEverything(true, true, true);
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
                for (var p : List.of(sleeper, awake, observer)) {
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
        for (var kind : List.of(Blocks.BED.red(), Blocks.STRAW_BED)) {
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
