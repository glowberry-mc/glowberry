import com.mojang.authlib.GameProfile;
import io.netty.buffer.ByteBufUtil;
import java.io.PrintWriter;
import java.nio.file.Files;
import net.minecraft.network.protocol.game.ClientboundAddEntityPacket;
import net.minecraft.server.level.ServerEntity;
import net.minecraft.world.entity.UpdateInterval;
import java.util.UUID;
import net.minecraft.core.Direction;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.properties.BedPart;
import net.minecraft.world.phys.BlockHitResult;
import io.netty.buffer.Unpooled;
import java.nio.file.Path;
import java.util.Comparator;
import java.util.Optional;
import java.util.stream.StreamSupport;
import net.minecraft.SharedConstants;
import net.minecraft.server.Bootstrap;
import net.minecraft.core.BlockPos;
import net.minecraft.core.particles.ExplosionParticleInfo;
import net.minecraft.core.particles.ParticleTypes;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.game.ClientboundExplodePacket;
import net.minecraft.network.protocol.game.ClientboundSetEntityDataPacket;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.sounds.SoundEvents;
import net.minecraft.util.ProblemReporter;
import net.minecraft.util.random.WeightedList;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.boss.enderdragon.EndCrystal;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.entity.ai.attributes.Attributes;
import net.minecraft.world.level.Explosion;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.ServerExplosion;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.TagValueInput;
import net.minecraft.world.phys.Vec3;

/** Runs real blasts on a temporary game-test world with no network listener. */
public final class ExplosionProbe {
    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("explosion");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            if (args.length > 0 && args[0].equals("end")) {
                end(server.getLevel(Level.END), args.length > 1 ? args[1] : "active");
                server.close();
                System.exit(0);
            }
            var world = server.overworld();
            if (args.length > 0 && (args[0].equals("wind") || args[0].equals("charged"))) {
                wind(world, args[0].equals("charged"));
                server.close();
                System.exit(0);
            }
            if (args.length > 0 && args[0].equals("wither")) {
                wither(world);
                server.close();
                System.exit(0);
            }
            if (args.length > 0 && args[0].equals("containers")) {
                containers(world);
                server.close();
                System.exit(0);
            }
            crater(world, false, 3, 80);
            crater(world, false, 6, 112);
            crater(world, true, 3, 144);
            crater(world, true, 6, 176);
            damage(world);
            fluidShield(world);
            wire(world);
            try (var out = new PrintWriter("respawn-blasts.txt")) {
                for (var key : java.util.List.of(Level.NETHER, Level.END)) {
                    var level = server.getLevel(key);
                    invalidSpawn(out, level, Blocks.BED.red(), 160, -1, false);
                    invalidSpawn(out, level, Blocks.STRAW_BED, 192, -1, false);
                }
                invalidSpawn(out, world, Blocks.RESPAWN_ANCHOR, 160, -1, false);
                for (int level = 0; level <= 15; level++) {
                    for (boolean column : new boolean[]{false, true}) {
                        invalidSpawn(out, world, Blocks.RESPAWN_ANCHOR, 272, level, column);
                    }
                }
            }
            server.close();
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }


    private static void end(ServerLevel level, String layout) throws Exception {
        loadEntities(level);
        var profile = new GameProfile(UUID.randomUUID(), "End");
        var player = new ServerPlayer(level.getServer(), level, profile, ClientInformation.createDefault());
        var blasts = new java.util.ArrayList<ClientboundExplodePacket>();
        player.connection = new ServerGamePacketListenerImpl(level.getServer(), new Connection(PacketFlow.SERVERBOUND),
            player, CommonListenerCookie.createInitial(profile, false)) {
            @Override public void send(Packet<?> packet) {
                if (packet instanceof ClientboundExplodePacket blast) blasts.add(blast);
            }
        };
        player.setPos(8.5, 100, 8.5);
        level.addNewPlayer(player);
        var origin = new BlockPos(0, 80, 0);
        for (var pos : BlockPos.betweenClosed(origin.offset(-4, -2, -4), origin.offset(4, 0, 4))) {
            level.setBlockAndUpdate(pos, Blocks.END_STONE.defaultBlockState());
        }
        if (layout.equals("active")) {
            var registry = level.registryAccess().lookupOrThrow(net.minecraft.core.registries.Registries.FEATURE);
            var feature = registry.getValue(net.minecraft.resources.Identifier.parse("end_podium_active"));
            feature.place(level, level.getChunkSource().getGenerator(), level.getRandom(), origin);
        }
        System.out.println("seed " + level.getSeed());
        if (layout.equals("torch")) level.setBlockAndUpdate(origin.above(), Blocks.TORCH.defaultBlockState());
        var fight = level.getDragonFight();
        fight.skipArenaLoadedCheck();
        for (int i = 0; i < 40; i++) fight.tick();
        System.out.println("previous " + fight.hasPreviouslyKilledDragon() + " dragon " + fight.dragonUUID());
        for (var entity : level.getAllEntities()) {
            if (entity instanceof net.minecraft.world.entity.boss.enderdragon.EnderDragon dragon) {
                fight.setDragonKilled(dragon);
                break;
            }
        }
        for (int y = 1; y < 128; y++) {
            if (level.getBlockState(new BlockPos(2, y, 0)).is(Blocks.END_PORTAL)) System.out.println("exit " + y);
        }
        var crystal = new EndCrystal(level, 8.5, 96, 8.5);
        crystal.setYRot(279.75f);
        var type = crystal.getType();
        System.out.println("tracking " + type.clientTrackingRange() + " " + crystal.getBoundingBox());
        var tracker = new ServerEntity(level, crystal, UpdateInterval.periodic(type.updateInterval()), type.trackDeltas(), null);
        var buf = new RegistryFriendlyByteBuf(Unpooled.buffer(), level.registryAccess());
        ClientboundAddEntityPacket.STREAM_CODEC.encode(buf, (ClientboundAddEntityPacket)crystal.getAddEntityPacket(tracker));
        Files.write(Path.of("spawn.bin"), ByteBufUtil.getBytes(buf));
        Files.writeString(Path.of("entity-id.txt"), Integer.toString(crystal.getId()));
        buf.clear();
        crystal.setShowBottom(false);
        crystal.setBeamTarget(new BlockPos(-42, 99, 7));
        var data = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, level.registryAccess());
        crystal.saveWithoutId(data);
        var nbt = data.buildResult();
        nbt.putString("id", "minecraft:end_crystal");
        net.minecraft.nbt.NbtIo.writeCompressed(nbt, Path.of("crystal.dat"));
        var values = crystal.getEntityData().getNonDefaultValues();
        ClientboundSetEntityDataPacket.STREAM_CODEC.encode(buf, new ClientboundSetEntityDataPacket(crystal.getId(), values));
        Files.write(Path.of("metadata.bin"), ByteBufUtil.getBytes(buf));
        buf.release();
        level.setBlockAndUpdate(crystal.blockPosition().below(), Blocks.BEDROCK.defaultBlockState());
        level.addFreshEntity(crystal);
        var other = new EndCrystal(level, 9.5, 96, 8.5);
        level.addFreshEntity(other);
        crystal.tick();
        boolean fire = level.getBlockState(crystal.blockPosition()).is(Blocks.FIRE);
        crystal.hurtServer(level, level.damageSources().playerAttack(player), 1);
        try (var out = new PrintWriter("hit.txt")) {
            out.println(fire + " " + crystal.isRemoved() + " " + other.isRemoved());
            for (var blast : blasts) out.println(blast.center() + " " + blast.radius());
        }
        level.removePlayerImmediately(player, net.minecraft.world.entity.Entity.RemovalReason.DISCARDED);
    }

    private static void invalidSpawn(PrintWriter out, ServerLevel world, Block kind, int y, int level, boolean column) {
        var site = new BlockPos(8, y, 8);
        var floor = BlockPos.betweenClosed(site.offset(-10, -1, -10), site.offset(10, -1, 10));
        for (var pos : floor) {
            world.setBlock(pos, Blocks.DIRT.defaultBlockState(), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
        }
        var state = kind.defaultBlockState();
        if (kind == Blocks.RESPAWN_ANCHOR) {
            state = state.setValue(BlockStateProperties.RESPAWN_ANCHOR_CHARGES, 1);
            if (level >= 0) {
                // Reuse this floor, clearing any fire from the preceding blast.
                for (var pos : floor) {
                    world.setBlock(pos.above(), Blocks.AIR.defaultBlockState(), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                }
                var flow = Blocks.WATER.defaultBlockState().setValue(BlockStateProperties.LEVEL, level);
                world.setBlock(site.east(), flow, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                if (column) {
                    world.setBlock(site.east().below(), Blocks.WATER.defaultBlockState(), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                }
            }
        } else {
            state = state.setValue(BlockStateProperties.HORIZONTAL_FACING, Direction.NORTH);
            world.setBlock(site.south(), state.setValue(BlockStateProperties.BED_PART, BedPart.FOOT),
                Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
            state = state.setValue(BlockStateProperties.BED_PART, BedPart.HEAD);
        }
        world.setBlock(site, state, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
        var profile = new GameProfile(UUID.randomUUID(), "Blast");
        var player = new ServerPlayer(world.getServer(), world, profile, ClientInformation.createDefault());
        var blasts = new java.util.ArrayList<ClientboundExplodePacket>();
        player.connection = new ServerGamePacketListenerImpl(world.getServer(), new Connection(PacketFlow.SERVERBOUND),
            player, CommonListenerCookie.createInitial(profile, false)) {
            @Override public void send(Packet<?> packet) {
                if (packet instanceof ClientboundExplodePacket blast) blasts.add(blast);
            }
        };
        player.setPos(8.5, y + 15, 8.5);
        world.addNewPlayer(player);
        var click = new BlockHitResult(Vec3.atCenterOf(site), Direction.UP, site, false);
        world.getRandom().setSeed(42);
        state.useWithoutItem(world, player, click);
        out.printf("%s %s %d,%b %b", world.dimension().identifier(), kind.getDescriptionId(), level, column, world.getBlockState(site).is(kind));
        if (blasts.isEmpty()) {
            out.print(" none");
        } else {
            var blast = blasts.getFirst();
            out.printf(" %s %s %s %s %d", blast.center().x, blast.center().y - y, blast.center().z, blast.radius(), blast.blockCount());
        }
        for (var pos : floor) {
            if (column && pos.equals(site.east().below())) continue;
            if (!world.getBlockState(pos).is(Blocks.DIRT)) out.printf(" %d,%d", pos.getX(), pos.getZ());
        }
        out.println();
    }

    private static void crater(ServerLevel world, boolean stone, int power, int y) {
        var material = stone ? Blocks.STONE : Blocks.DIRT;
        var from = new BlockPos(-4, stone ? y - 7 : y - 1, -4);
        var to = new BlockPos(20, stone ? y + 7 : y - 1, 20);
        for (var pos : BlockPos.betweenClosed(from, to)) {
            world.setBlockAndUpdate(pos, material.defaultBlockState());
        }
        world.getRandom().setSeed(42);
        var blast = new ServerExplosion(world, null, null, null,
            new Vec3(8.5, y, 8.5), power, false, Explosion.BlockInteraction.DESTROY);
        int reached = blast.explode();
        var destroyed = StreamSupport.stream(BlockPos.betweenClosed(from, to).spliterator(), false)
            .filter(pos -> world.getBlockState(pos).isAir()).map(BlockPos::immutable)
            .sorted(Comparator.<BlockPos>comparingInt(BlockPos::getX).thenComparingInt(BlockPos::getY).thenComparingInt(BlockPos::getZ))
            .toList();
        long hash = 0xcbf29ce484222325L;
        for (var pos : destroyed) {
            for (int coordinate : new int[]{pos.getX(), pos.getY() - y, pos.getZ()}) {
                hash = (hash ^ Integer.toUnsignedLong(coordinate)) * 0x100000001b3L;
            }
        }
        System.out.printf("crater %s power %d reached %d destroyed %d hash %016x%n",
            stone ? "stone" : "ground", power, reached, destroyed.size(), hash);
    }

    private static void damage(ServerLevel world) {
        var centre = new Vec3(8.5, 208.0, 8.5);
        var pigs = new net.minecraft.world.entity.animal.pig.Pig[3];
        var offsets = new Vec3[]{new Vec3(-3, 0, 0), new Vec3(0, 0, -5), new Vec3(3, 0, 0)};
        for (int i = 0; i < pigs.length; i++) {
            var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
            pig.getAttribute(Attributes.MAX_HEALTH).setBaseValue(100);
            pig.setHealth(100);
            pig.setPos(centre.add(offsets[i]));
            world.addFreshEntity(pig);
            pigs[i] = pig;
        }
        for (var pos : BlockPos.betweenClosed(new BlockPos(10, 207, 7), new BlockPos(10, 210, 9))) {
            world.setBlockAndUpdate(pos, Blocks.STONE.defaultBlockState());
        }
        world.explode(null, centre.x, centre.y, centre.z, 3, Level.ExplosionInteraction.NONE);
        for (var pig : pigs) {
            System.out.printf("pig %s exposure %.9f damage %.9f impulse %s%n", pig.position().subtract(centre),
                ServerExplosion.getSeenPercent(centre, pig), 100 - pig.getHealth(), pig.getDeltaMovement());
            pig.discard();
        }
    }

    private static void fluidShield(ServerLevel world) {
        var wet = new BlockPos(8, 240, 8);
        world.setBlockAndUpdate(wet, Blocks.OAK_SLAB.defaultBlockState().setValue(BlockStateProperties.WATERLOGGED, true));
        var dry = wet.offset(1, 0, 0);
        world.setBlockAndUpdate(dry, Blocks.OAK_SLAB.defaultBlockState());
        world.getRandom().setSeed(42);
        world.explode(null, 9.5, 240.6, 8.5, 6, Level.ExplosionInteraction.BLOCK);
        System.out.printf("waterlogged slab holds %s, dry slab breaks %s%n",
            world.getBlockState(wet).is(Blocks.OAK_SLAB), world.getBlockState(dry).isAir());
    }

    private static void wire(ServerLevel world) {
        var buffer = new RegistryFriendlyByteBuf(Unpooled.buffer(), world.registryAccess());
        var particles = WeightedList.<ExplosionParticleInfo>builder()
            .add(new ExplosionParticleInfo(ParticleTypes.POOF, 0.5f, 1.0f))
            .add(new ExplosionParticleInfo(ParticleTypes.SMOKE, 1.0f, 1.0f))
            .build();
        ClientboundExplodePacket.STREAM_CODEC.encode(buffer, new ClientboundExplodePacket(
            new Vec3(8.5, 80, 8.5), 3, 321, Optional.of(ParticleTypes.EXPLOSION_EMITTER),
            Optional.of(SoundEvents.GENERIC_EXPLODE), particles));
        System.out.println("explode packet " + ByteBufUtil.hexDump(buffer));
        buffer.clear();

        var creeper = EntityTypes.CREEPER.create(world, EntitySpawnReason.COMMAND);
        var nbt = new CompoundTag();
        nbt.putBoolean("powered", true);
        nbt.putBoolean("ignited", true);
        creeper.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), nbt));
        creeper.setSwellDir(1);
        var data = creeper.getEntityData().getNonDefaultValues().stream()
            .filter(value -> value.id() >= 16 && value.id() <= 18).toList();
        ClientboundSetEntityDataPacket.STREAM_CODEC.encode(buffer, new ClientboundSetEntityDataPacket(7, data));
        System.out.println("creeper metadata " + ByteBufUtil.hexDump(buffer));
        buffer.release();
    }
    private static void loadEntities(ServerLevel world) throws Exception {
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
            for (int i = 0; i < 64 && world.getChunkSource().pollTask(); i++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Chunk never started ticking");
        }
    }

    static void containers(ServerLevel world) throws Exception {
        loadEntities(world);
        var server = world.getServer();
        var src = server.createCommandSourceStack().withSuppressedOutput();
        var player = new ServerPlayer(server, world, new GameProfile(UUID.randomUUID(), "Miner"),
            ClientInformation.createDefault());
        player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND),
            player, CommonListenerCookie.createInitial(player.getGameProfile(), false)) {
            @Override public void send(Packet<?> packet) {}
        };
        player.setPos(4.5, 140, 6.5);
        world.addNewPlayer(player);
        player.connection.handleAcceptPlayerLoad(new net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket());
        var pos = new BlockPos(4, 140, 4);
        server.getCommands().performPrefixedCommand(src, "gamerule block_drops false");
        var plots = new java.util.ArrayList<String>();
        for (var block : "chest trapped_chest copper_chest barrel dispenser dropper hopper brewing_stand crafter furnace smoker blast_furnace campfire soul_campfire oak_shelf shulker_box red_shulker_box".split(" ")) {
            plots.add(block + "{Items:[{Slot:0b,id:diamond,count:3}]}");
        }
        plots.add("lectern[has_book=true]{Book:{id:writable_book,count:1}}");
        plots.add("decorated_pot{item:{id:diamond,count:3}}");
        plots.add("chiseled_bookshelf[slot_0_occupied=true]{Items:[{Slot:0b,id:book,count:1}]}");
        plots.add("jukebox[has_record=true]{RecordItem:{id:music_disc_cat,count:1}}");
        try (var out = new PrintWriter("containers.txt")) {
            for (var mode : java.util.List.of("tnt", "mob", "mine", "creative")) {
                player.setGameMode(mode.equals("mine") ? net.minecraft.world.level.GameType.SURVIVAL
                    : net.minecraft.world.level.GameType.CREATIVE);
                for (var plot : plots) {
                    server.getCommands().performPrefixedCommand(src, "setblock 4 140 4 " + plot);
                    if (world.getBlockEntity(pos) == null) throw new IllegalStateException(plot);
                    if (mode.equals("mine") || mode.equals("creative")) {
                        player.setItemInHand(net.minecraft.world.InteractionHand.MAIN_HAND,
                            new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.DIAMOND_PICKAXE));
                        player.gameMode.destroyBlock(pos);
                    } else {
                        world.explode(null, 4.5, 140.5, 4.5, 4, mode.equals("tnt")
                            ? Level.ExplosionInteraction.TNT : Level.ExplosionInteraction.MOB);
                    }
                    if (!world.isEmptyBlock(pos)) throw new IllegalStateException(mode + " " + plot);
                    var drops = new java.util.TreeMap<String, Integer>();
                    for (var entity : world.getAllEntities()) {
                        if (entity instanceof net.minecraft.world.entity.item.ItemEntity item && !item.isRemoved()) {
                            var stack = item.getItem();
                            var id = net.minecraft.core.registries.BuiltInRegistries.ITEM.getKey(stack.getItem());
                            drops.merge(id.toString(), stack.getCount(), Integer::sum);
                            item.discard();
                        }
                    }
                    out.println(mode + " " + plot + " " + drops);
                }
            }
        }
    }

    static void wither(ServerLevel world) throws Exception {
        loadEntities(world);
        var server = world.getServer();
        var src = server.createCommandSourceStack().withSuppressedOutput();
        var profile = new GameProfile(UUID.randomUUID(), "Witness");
        var player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
        var blasts = new java.util.ArrayList<ClientboundExplodePacket>();
        player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND),
                player, CommonListenerCookie.createInitial(profile, false)) {
            @Override public void send(Packet<?> packet) {
                if (packet instanceof ClientboundExplodePacket blast) blasts.add(blast);
            }
        };
        player.setPos(20.5, 100, 8.5);
        world.addNewPlayer(player);
        player.connection.handleAcceptPlayerLoad(new net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket());
        try (var out = new PrintWriter("wither.txt")) {
            world.getGameRules().set(net.minecraft.world.level.gamerules.GameRules.SPAWN_MOBS, false, server);
            for (var kind : java.util.List.of("spawn", "black", "blue", "protected")) {
                world.getGameRules().set(net.minecraft.world.level.gamerules.GameRules.MOB_GRIEFING, !kind.equals("protected"), server);
                var wall = new BlockPos(12, 100, 8);
                world.setBlockAndUpdate(wall, Blocks.OBSIDIAN.defaultBlockState());
                String command = kind.equals("spawn") ? "summon wither 8.5 100 8.5 {Invul:1}"
                    : "summon wither_skull 8.5 100 8.5 {Motion:[0.1d,0d,0d],dangerous:" + (kind.equals("black") ? 0 : 1) + "b}";
                server.getCommands().performPrefixedCommand(src, command);
                var entity = world.getEntities(player, new net.minecraft.world.phys.AABB(8, 99, 8, 9, 101, 9)).getFirst();
                for (int t = 0; t < 30 && blasts.isEmpty(); t++) {
                    out.printf("flight %s %d %.9f%n", kind, t, entity.getX());
                    world.tickNonPassenger(entity);
                }
                var blast = blasts.removeLast();
                out.printf("blast %s %.6f %.6f %.1f %s%n", kind, blast.center().x, blast.center().y, blast.radius(), world.isEmptyBlock(wall));
                entity.discard();
            }
        }
    }

    static void wind(ServerLevel world, boolean charged) throws Exception {
        loadEntities(world);
        try (var out = new PrintWriter(charged ? "charged.txt" : "wind.txt")) {
            var profile = new GameProfile(UUID.randomUUID(), "Wind");
            var player = new ServerPlayer(world.getServer(), world, profile, ClientInformation.createDefault());
            var pushes = new java.util.ArrayList<Vec3>();
            var blasts = new java.util.ArrayList<ClientboundExplodePacket>();
            player.connection = new ServerGamePacketListenerImpl(world.getServer(), new Connection(PacketFlow.SERVERBOUND),
                    player, CommonListenerCookie.createInitial(profile, false)) {
                @Override public void send(Packet<?> packet) {
                    if (packet instanceof ClientboundExplodePacket blast) blasts.add(blast);
                    if (packet instanceof net.minecraft.network.protocol.game.ClientboundAddEntityMotionPacket movement)
                        pushes.add(movement.impulse());
                }
            };
            player.setPos(8.5, 100, 8.5);
            world.addNewPlayer(player);
            player.connection.handleAcceptPlayerLoad(new net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket());
            player.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);
            world.setBlockAndUpdate(new BlockPos(8, 99, 8), Blocks.STONE.defaultBlockState());
            if (charged) {
                player.setPos(10.5, 100, 8.5);
                for (int seed = -1; seed < 8; seed++) {
                    var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
                    pig.setPos(8.5, 100, 8.5);
                    pig.setNoGravity(true);
                    world.addFreshEntity(pig);
                    if (seed >= 0) pig.addEffect(new net.minecraft.world.effect.MobEffectInstance(
                        net.minecraft.world.effect.MobEffects.WIND_CHARGED, 100));
                    pig.getRandom().setSeed(seed);
                    world.getRandom().setSeed(seed);
                    pig.hurtServer(world, world.damageSources().generic(), 50);
                    int tick = 0;
                    while (blasts.isEmpty() && tick < 20) {
                        world.tickNonPassenger(pig);
                        tick++;
                    }
                    out.printf("charged %d %d %d", seed, tick, blasts.size());
                    for (var blast : blasts) out.printf(" %s %s %s %s %s", blast.center().y, blast.radius(),
                        pushes.isEmpty() ? Vec3.ZERO : pushes.removeLast(),
                        net.minecraft.core.registries.BuiltInRegistries.PARTICLE_TYPE.getKey(blast.explosionParticle().orElseThrow().getType()),
                        blast.explosionSound().orElseThrow().value().location());
                    out.println();
                    blasts.clear();
                    pig.discard();
                }
                return;
            }
            for (double distance : new double[] {0, 0.5, 1, 1.5, 2, 2.4, 2.5, 3}) {
                player.setPos(8.5 + distance, 100, 8.5);
                player.setDeltaMovement(Vec3.ZERO);
                var shot = EntityTypes.WIND_CHARGE.create(world, EntitySpawnReason.COMMAND);
                shot.setOwner(player);
                shot.setPos(8.5, 100.9, 8.5);
                shot.setDeltaMovement(0, -1.5, 0);
                world.getRandom().setSeed(42);
                world.addFreshEntity(shot);
                world.tickNonPassenger(shot);
                var blast = blasts.removeLast();
                if (distance == 0) out.printf("effects %s %s%n", net.minecraft.core.registries.BuiltInRegistries.PARTICLE_TYPE
                        .getKey(blast.explosionParticle().orElseThrow().getType()), blast.explosionSound().orElseThrow().value().location());
                var impulse = pushes.isEmpty() ? player.getDeltaMovement() : pushes.removeLast();
                out.printf("wind %s %s %s %s %s %s %d%n", distance, blast.center().y, blast.radius(),
                    impulse.x, impulse.y, player.getHealth(), blast.blockCount());
                if (distance <= 1.0) {
                    double landing = 100 - distance * 6;
                    player.setPos(8.5 + distance, landing, 8.5);
                    player.causeFallDamage(12, 1, world.damageSources().fall());
                    out.printf("fall %s %s%n", landing, player.getHealth());
                    player.setHealth(20);
                    player.setInvulnerableTime(0);
                }
            }
        }
    }
}
