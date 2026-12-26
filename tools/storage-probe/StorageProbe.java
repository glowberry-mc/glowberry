import com.mojang.authlib.GameProfile;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.List;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.world.phys.BlockHitResult;
import net.minecraft.world.phys.Vec3;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.nbt.NbtOps;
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
import net.minecraft.world.InteractionHand;
import net.minecraft.world.effect.MobEffects;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.entity.*;
import net.minecraft.world.level.storage.LevelStorageSource;

/** Record container titles, lock refusals and saved items without a network client. */
public final class StorageProbe {
    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("storage");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            try (var out = new PrintWriter("vanilla.tsv")) {
                var probe = new StorageProbe(out, server.overworld());
                if (args.length > 0 && args[0].equals("boats")) probe.boats();
                else if (args.length > 0 && args[0].equals("bundles")) probe.bundles();
                else if (args.length > 0 && args[0].equals("beacon")) probe.beacon();
                else if (args.length > 0 && args[0].equals("crafter")) probe.crafter();
                else if (args.length > 0 && args[0].equals("jukebox")) probe.jukebox();
                else if (args.length > 0 && args[0].equals("archaeology")) probe.archaeology(Path.of(args[1]));
                else if (args.length > 0 && args[0].equals("archextra")) probe.archextra();
                else if (args.length > 0 && args[0].equals("potproj")) probe.potproj();
                else if (args.length > 0 && args[0].equals("potdrops")) probe.potdrops();
                else if (args.length > 0 && args[0].equals("brew")) probe.brew(Path.of(args[1]));
                else probe.run();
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
    private final BlockPos pos = new BlockPos(0, 140, 0);

    private StorageProbe(PrintWriter out, ServerLevel world) {
        this.out = out;
        this.world = world;
        buffer = new RegistryFriendlyByteBuf(Unpooled.buffer(), world.registryAccess());
    }

    private void brew(Path template) throws Exception {
        var player = reader("listener");
        var blocks = net.minecraft.nbt.NbtIo.readCompressed(template,
            net.minecraft.nbt.NbtAccounter.uncompressedQuota()).getListOrEmpty("blocks");
        for (int i = 0; i < blocks.size(); i++) {
            var tag = blocks.getCompoundOrEmpty(i).getCompoundOrEmpty("nbt");
            if (!tag.getStringOr("id", "").equals("minecraft:brewing_stand")) continue;
            world.setBlockAndUpdate(pos, Blocks.BREWING_STAND.defaultBlockState());
            var stand = (BrewingStandBlockEntity) world.getBlockEntity(pos);
            for (var input : List.of(stand.saveWithoutMetadata(world.registryAccess()), tag)) {
                out.println("input " + input);
                stand.loadWithComponents(net.minecraft.world.level.storage.TagValueInput.create(
                    net.minecraft.util.ProblemReporter.DISCARDING, world.registryAccess(), input));
                out.println("saved " + stand.saveWithoutMetadata(world.registryAccess()));
                recording = true;
                player.openMenu(stand);
                player.closeContainer();
                recording = false;
            }
            world.getServer().getPlayerList().remove(player);
            return;
        }
        throw new AssertionError("No brewing stand in " + template);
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
                if (recording && name.equals("listener") && packet instanceof ClientboundContainerSetDataPacket data)
                    out.println("property " + data.getId() + " " + data.getValue());
                if (recording && packet instanceof ClientboundLevelEventPacket event
                        && (name.equals("listener") || name.equals("witness")))
                    out.println(name + " " + event.getType() + " " + event.getData());
                if (recording && name.equals("witness")) {
                    if (packet instanceof ClientboundBlockEntityDataPacket e && e.getPos().equals(pos)) out.println("preview " + e.getTag());
                    if (packet instanceof ClientboundBlockEventPacket e) out.println("wobble " + e.getB0() + " " + e.getB1());
                    if (packet instanceof ClientboundLevelParticlesPacket e) {
                        ClientboundLevelParticlesPacket.STREAM_CODEC.encode(buffer, e);
                        out.println("particles " + ByteBufUtil.hexDump(buffer));
                    }
                }
                if (recording && name.equals("crafter")) {
                    if (packet instanceof ClientboundContainerSetDataPacket data) out.println("data " + data.getId() + " " + data.getValue());
                    if (packet instanceof ClientboundContainerSetSlotPacket slot) out.println("slot " + slot.getSlot() + " " + slot.getItem());
                    if (packet instanceof ClientboundContainerSetContentPacket full) out.println("slots " + full.items().size());
                }
                if (recording && name.equals("beacon")) {
                    if (packet instanceof ClientboundContainerSetDataPacket data) out.println("data " + data.getId() + " " + data.getValue());
                    if (packet instanceof ClientboundContainerSetSlotPacket slot) out.println("slot " + slot.getSlot() + " " + slot.getItem());
                    if (packet instanceof ClientboundUpdateMobEffectPacket effect)
                        out.println("effect " + effect.getEffect().getRegisteredName() + " " + effect.getEffectAmplifier() + " " + effect.getEffectDurationTicks());
                    if (packet instanceof ClientboundSoundPacket sound) out.println("sound " + sound.getSound().value().location());
                    if (packet instanceof ClientboundLevelEventPacket event) out.println("event " + event);
                }
                if (packet instanceof ClientboundOpenScreenPacket screen) {
                    ClientboundOpenScreenPacket.STREAM_CODEC.encode(buffer, screen);
                    out.println("menu\t" + ByteBufUtil.hexDump(buffer));
                } else if (packet instanceof ClientboundSystemChatPacket chat && chat.overlay()) {
                    ClientboundSystemChatPacket.STREAM_CODEC.encode(buffer, chat);
                    out.println("locked\t" + ByteBufUtil.hexDump(buffer));
                } else if (packet instanceof ClientboundSoundPacket sound) {
                    if (recording && name.equals("witness")) out.println("heard\t" + sound.getSound().value().location());
                    if (recording && name.equals("bundles")) out.println("self\t" + sound.getSound().value().location());
                    if (sound.getSound().value().location().getPath().equals("block.chest.locked")) {
                        ClientboundSoundPacket.STREAM_CODEC.encode(buffer, sound);
                        // Exclude the random seed.
                        out.println("sound\t" + ByteBufUtil.hexDump(buffer, 0, buffer.readableBytes() - 8));
                    }
                }
            }
        };
        player.setPos(0.5, 140, 2.5);
        server.getPlayerList().placeNewPlayer(connection, player, CommonListenerCookie.createInitial(profile, false));
        player.setGameMode(GameType.SURVIVAL);
        player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        return player;
    }

    private void item(String label, ItemStack stack) {
        buffer.clear();
        ItemStack.OPTIONAL_STREAM_CODEC.encode(buffer, stack);
        out.println(label + "\t" + ByteBufUtil.hexDump(buffer) + "\t" +
            ItemStack.CODEC.encodeStart(world.registryAccess().createSerializationContext(NbtOps.INSTANCE), stack).getOrThrow());
    }

    private void key(String filter, String item) throws Exception {
        var ops = world.registryAccess().createSerializationContext(NbtOps.INSTANCE);
        var codec = net.minecraft.advancements.predicates.ItemPredicate.CODEC;
        var predicate = codec.parse(ops, net.minecraft.nbt.TagParser.parseCompoundFully(filter)).getOrThrow();
        var stack = ItemStack.CODEC.parse(ops, net.minecraft.nbt.TagParser.parseCompoundFully(item)).getOrThrow();
        out.println("key\t" + codec.encodeStart(ops, predicate).getOrThrow() + "\t" +
            ItemStack.CODEC.encodeStart(ops, stack).getOrThrow() + "\t" + predicate.test(stack));
    }

    private BlockEntity reload(BlockEntity entity) {
        var saved = entity.saveWithFullMetadata(world.registryAccess());
        world.removeBlockEntity(pos);
        var loaded = BlockEntity.loadStatic(pos, world.getBlockState(pos), saved, world.registryAccess());
        world.setBlockEntity(loaded);
        return loaded;
    }

    private void beacon() throws Exception {
        var player = reader("beacon");
        world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
        var chunks = new java.util.ArrayList<net.minecraft.world.level.ChunkPos>();
        for (int x = 0; x <= 3; x++) {
            world.setChunkForced(x, 0, true);
            chunks.add(new net.minecraft.world.level.ChunkPos(x, 0));
        }
        var server = world.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
            "fillbiome 0 132 0 63 147 15 minecraft:plains");
        var tasks = GameTestServer.class.getDeclaredMethod("waitUntilNextTick");
        tasks.setAccessible(true);
        var clock = net.minecraft.server.MinecraftServer.class.getDeclaredField("tickCount");
        clock.setAccessible(true);
        var poll = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        long deadline = System.nanoTime() + 90_000_000_000L;
        while (!chunks.stream().allMatch(world::areEntitiesActuallyLoadedAndTicking)) {
            tasks.invoke(world.getServer());
            clock.setInt(world.getServer(), clock.getInt(world.getServer()) + 1);
            for (int i = 0; i < 256 && (boolean)poll.invoke(world.getServer()); i++) {}
            for (int task = 0; task < 64 && world.getChunkSource().pollTask(); task++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Fixture chunk never started ticking");
        }
        player.setPos(0.5, 140, 2.5);
        var time = world.getServer().getWorldData().overworldData();
        recording = true;
        world.setBlockAndUpdate(pos, Blocks.BEACON.defaultBlockState());
        var beacon = (BeaconBlockEntity)world.getBlockEntity(pos);
        var effects = BeaconBlockEntity.BEACON_EFFECTS.stream().flatMap(List::stream).toList();
        out.println("powers " + effects.stream().map(e -> e.getRegisteredName()).toList());
        time.setGameTime(1);
        BeaconBlockEntity.tick(world, pos, beacon.getBlockState(), beacon);
        for (int level = 1; level <= 4; level++) {
            for (int x = -level; x <= level; x++) for (int z = -level; z <= level; z++)
                world.setBlockAndUpdate(pos.offset(x, -level, z), Blocks.IRON_BLOCK.defaultBlockState());
            for (var primary : effects) {
                for (var second : effects) {
                    if (BeaconBlockEntity.validateEffects(primary, second, level))
                        out.println("valid " + level + " " + effects.indexOf(primary) + " " + effects.indexOf(second));
                }
                if (BeaconBlockEntity.validateEffects(primary, null, level))
                    out.println("valid " + level + " " + effects.indexOf(primary) + " -1");
            }
            time.setGameTime(level * 160);
            BeaconBlockEntity.tick(world, pos, beacon.getBlockState(), beacon);
            out.println("base " + beacon.saveWithoutMetadata(world.registryAccess()));
            out.println("comparator " + beacon.getBlockState().hasAnalogOutputSignal());
            player.openMenu(beacon);
            var slot = player.containerMenu.getSlot(0);
            for (var item : BuiltInRegistries.ITEM)
                if (slot.mayPlace(new ItemStack(item))) out.println("pay " + BuiltInRegistries.ITEM.getKey(item));
            slot.set(new ItemStack(Items.DIAMOND));
            player.containerMenu.broadcastChanges();
            if (level == 1) {
                var illegal = new ServerboundSetBeaconPacket(Optional.of(MobEffects.STRENGTH), Optional.empty());
                buffer.clear();
                ServerboundSetBeaconPacket.STREAM_CODEC.encode(buffer, illegal);
                var hex = ByteBufUtil.hexDump(buffer);
                player.connection.handleSetBeaconPacket(illegal);
                player.containerMenu.broadcastChanges();
                out.println("illegal " + hex + " " + slot.getItem().getCount() + " " + beacon.getUpdateTag(world.registryAccess()));
            }
            var request = new ServerboundSetBeaconPacket(Optional.of(MobEffects.SPEED),
                level == 4 ? Optional.of(MobEffects.SPEED) : Optional.empty());
            buffer.clear();
            ServerboundSetBeaconPacket.STREAM_CODEC.encode(buffer, request);
            out.println("request " + ByteBufUtil.hexDump(buffer));
            player.connection.handleSetBeaconPacket(request);
            player.containerMenu.broadcastChanges();
            player.closeContainer();
            time.setGameTime(level * 160 + 80);
            BeaconBlockEntity.tick(world, pos, beacon.getBlockState(), beacon);
            var speed = player.getEffect(MobEffects.SPEED);
            out.println("speed " + speed.getAmplifier() + " " + speed.getDuration() + " " + speed.isAmbient() + " " + speed.isVisible());
            out.println("chosen " + beacon.saveWithoutMetadata(world.registryAccess()) + " " + beacon.getUpdateTag(world.registryAccess()));
            player.removeAllEffects();
        }
        beacon = (BeaconBlockEntity)reload(beacon);
        out.println("reload " + beacon.saveWithoutMetadata(world.registryAccess()));
        for (int x : new int[]{49, 50, 51, 0}) {
            player.setPos(x + 0.5, x == 0 ? 240 : 140, 0.5);
            for (int t = 0; t < 2; t++) {
                time.setGameTime(time.getGameTime() + 80);
                BeaconBlockEntity.tick(world, pos, beacon.getBlockState(), beacon);
            }
            out.println("reach " + x + " " + player.hasEffect(MobEffects.SPEED));
            player.removeAllEffects();
        }
        for (int y : new int[]{319,320,321,400,574,575,576,600}) {
            time.setGameTime(time.getGameTime() + 80);
            player.setPos(0.5, y, 0.5);
            BeaconBlockEntity.tick(world, pos, beacon.getBlockState(), beacon);
            out.println("height " + y + " " + player.hasEffect(MobEffects.SPEED));
            player.removeAllEffects();
        }
        player.setPos(0.5, 140, 2.5);
        world.setBlockAndUpdate(pos.above(), BuiltInRegistries.BLOCK.getValue(net.minecraft.resources.Identifier.parse("red_stained_glass")).defaultBlockState());
        for (var block : List.of(BuiltInRegistries.BLOCK.getValue(net.minecraft.resources.Identifier.parse("blue_stained_glass_pane")), Blocks.BEDROCK, Blocks.TINTED_GLASS, Blocks.STONE, Blocks.AIR)) {
            world.setBlockAndUpdate(pos.above(3), block.defaultBlockState());
            // These are the inputs the client receives to draw the coloured sections.
            for (int height : new int[]{1,3}) {
                var at = pos.above(height);
                buffer.clear();
                ClientboundBlockUpdatePacket.STREAM_CODEC.encode(buffer, new ClientboundBlockUpdatePacket(world, at));
                out.println("filter " + height + " " + BuiltInRegistries.BLOCK.getKey(world.getBlockState(at).getBlock())
                    + " " + ByteBufUtil.hexDump(buffer));
            }
            for (int i = 0; i < 2; i++) {
                time.setGameTime(time.getGameTime() + 80);
                BeaconBlockEntity.tick(world, pos, beacon.getBlockState(), beacon);
                out.println("beam " + BuiltInRegistries.BLOCK.getKey(block) + " " + player.hasEffect(MobEffects.SPEED) + " " +
                    beacon.getBeamSections().stream().map(s -> Integer.toHexString(s.getColor()) + "/" + s.getHeight()).toList()
                    + " " + beacon.saveWithoutMetadata(world.registryAccess()));
                player.removeAllEffects();
            }
        }
        recording = false;
        var award = server.getAdvancements().get(net.minecraft.resources.Identifier.withDefaultNamespace("nether/create_beacon"));
        var progress = player.getAdvancements();

        // The plot straddles four chunks. Revoke the award after activation
        // so a repeat on the next base check is visible in the recording.
        for (int[] point : new int[][]{
            {0,0}, {-11,0}, {-10,0}, {9,0}, {10,0}, {0,-11}, {0,-10}, {0,-9},
            {0,4}, {0,5}, {0,6}, {0,7}, {0,8}, {0,9}
        }) {
            for (var key : award.value().criteria().keySet()) progress.revoke(award, key);
            player.setPos(point[0]+0.5, 140+point[1], 0.5);
            boolean tall = point[0] == 0 && point[1] == 0;
            world.setBlockAndUpdate(pos.above(19), (tall ? Blocks.GLASS : Blocks.AIR).defaultBlockState());
            beacon = (BeaconBlockEntity)reload(beacon);
            for (int i = 1; i <= (tall ? 7 : 3); i++) {
                if (i == 3 && !tall)
                    for (var key : award.value().criteria().keySet()) progress.revoke(award, key);
                time.setGameTime(time.getGameTime()+80);
                recording = true;
                BeaconBlockEntity.tick(world, pos, beacon.getBlockState(), beacon);
                recording = false;
                out.println("column " + point[0] + " " + point[1] + " " + i + " " + !beacon.getBeamSections().isEmpty()
                    + " " + progress.getOrStartProgress(award).isDone() + " " + beacon.getUpdateTag(world.registryAccess()));
            }
        }
        player.removeAllEffects();
        player.setPos(0.5,140,2.5);
        recording = true;
        out.println("remove");
        for (var p : BlockPos.betweenClosed(pos.offset(-1,-1,-1), pos.offset(1,1,1)))
            world.setBlockAndUpdate(p, Blocks.WATER.defaultBlockState());
        world.setBlockAndUpdate(pos, Blocks.CONDUIT.defaultBlockState());
        var conduit = (ConduitBlockEntity)world.getBlockEntity(pos);
        out.println("comparator " + conduit.getBlockState().hasAnalogOutputSignal());
        var mob = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
        world.setBlockAndUpdate(pos.east(4), Blocks.WATER.defaultBlockState());
        mob.setPos(4.5, 140, 0.5);
        world.addFreshEntity(mob);
        mob.setNoAi(true);
        out.println("tracked " + (world.getEntity(mob.getUUID()) != null));
        world.tickNonPassenger(mob);
        player.setPos(1.5, 140, 0.5);
        player.doTick();
        out.println("wet " + player.isInWater() + " " + mob.isInWater());
        var passive = EntityTypes.COW.create(world, EntitySpawnReason.COMMAND);
        var dry = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
        world.setBlockAndUpdate(pos.east(5), Blocks.WATER.defaultBlockState());
        passive.setPos(5.5,140,0.5);
        dry.setPos(6.5,140,0.5);
        for (var other : List.of(passive, dry)) {
            other.setNoAi(true);
            world.addFreshEntity(other);
            world.tickNonPassenger(other);
        }
        var frame = new java.util.ArrayList<BlockPos>();
        for (int x = -2; x <= 2; x++) for (int y = -2; y <= 2; y++) for (int z = -2; z <= 2; z++)
            if (x*y*z == 0 && Math.max(Math.abs(x), Math.max(Math.abs(y), Math.abs(z))) == 2)
                frame.add(pos.offset(x,y,z));
        boolean restored = false;
        for (int count : new int[]{15,16,21,28,35,41,42,42,16,0}) {
            for (int i = 0; i < frame.size(); i++)
                world.setBlockAndUpdate(frame.get(i), (i < count ? Blocks.PRISMARINE : Blocks.AIR).defaultBlockState());
            time.setGameTime(time.getGameTime() + 40);
            ConduitBlockEntity.serverTick(world, pos, conduit.getBlockState(), conduit);
            var power = player.getEffect(MobEffects.CONDUIT_POWER);
            if (power != null) {
                player.setAirSupply(200);
                player.doTick();
                out.println("underwater " + player.getAirSupply() + " " + player.hasEffect(MobEffects.NIGHT_VISION)
                    + " " + power.isAmbient() + " " + power.isVisible());
                player.setPos(1.5, 140, 0.5);
            }
            out.println("frame " + count + " " + conduit.isActive() + " " + conduit.isHunting() + " " +
                mob.getHealth() + " " + mob.isAlive() + " " + conduit.saveWithoutMetadata(world.registryAccess()) + " " + conduit.getUpdateTag(world.registryAccess()));
            player.removeAllEffects();
            if (count == 42 && !restored) {
                conduit = (ConduitBlockEntity)reload(conduit);
                restored = true;
            }
            if (count == 21) {
                for (int x : new int[]{7, 47, 48, 49, 6}) {
                    player.setPos(x + 0.5, 140, 0.5);
                    player.doTick();
                    world.setRainLevel(x == 6 ? 0 : 1);
                    time.setGameTime(time.getGameTime() + 40);
                    ConduitBlockEntity.serverTick(world, pos, conduit.getBlockState(), conduit);
                    out.println("rain " + x + " " + player.isInWaterOrRain() + " " + player.hasEffect(MobEffects.CONDUIT_POWER));
                    player.removeAllEffects();
                }
                player.setPos(1.5, 140, 0.5);
                player.doTick();
                world.setBlockAndUpdate(pos.below(), Blocks.GLASS.defaultBlockState());
                time.setGameTime(time.getGameTime() + 40);
                ConduitBlockEntity.serverTick(world, pos, conduit.getBlockState(), conduit);
                out.println("dry " + conduit.isActive());
                world.setBlockAndUpdate(pos.below(), Blocks.WATER.defaultBlockState());
            }
        }
        recording = false;
        for (var at : frame) world.setBlockAndUpdate(at, Blocks.PRISMARINE.defaultBlockState());
        for (int i = 0; i < 16; i++) {
            if (i == 8) {
                world.setBlockAndUpdate(pos.east(6), Blocks.WATER.defaultBlockState());
                world.tickNonPassenger(dry);
            }
            world.removeBlockEntity(pos);
            world.setBlockEntity(new ConduitBlockEntity(pos, world.getBlockState(pos)));
            conduit = (ConduitBlockEntity)world.getBlockEntity(pos);
            time.setGameTime(time.getGameTime()+40);
            ConduitBlockEntity.serverTick(world, pos, conduit.getBlockState(), conduit);
            var tag = conduit.getUpdateTag(world.registryAccess());
            var victim = tag.read("Target", net.minecraft.core.UUIDUtil.CODEC).orElseThrow();
            out.println("target " + dry.isInWaterOrRain() + " " + (victim.equals(mob.getUUID()) ? "first"
                : victim.equals(dry.getUUID()) ? "second" : "passive"));
        }
        world.setRainLevel(1);
        world.setBlockAndUpdate(pos.east(6), Blocks.STONE.defaultBlockState());
        world.tickNonPassenger(dry);
        out.println("exposed " + world.isRainingAt(dry.blockPosition()) + " " + world.isRainingAt(BlockPos.containing(dry.getEyePosition())) + " " + dry.isInWaterOrRain());
        // Observe registration order after a real level tick, independently of
        // the individual ticker calls used to isolate structure changes above.
        var ticking = net.minecraft.world.level.Level.class.getDeclaredField("blockEntityTickers");
        ticking.setAccessible(true);
        var blocks = List.of(Blocks.BEACON, Blocks.HOPPER, Blocks.CONDUIT, Blocks.FURNACE);
        for (int i = 0; i < blocks.size(); i++)
            world.setBlockAndUpdate(pos.east(8 + i), blocks.get(i).defaultBlockState());
        world.tick(() -> true);
        for (var entry : (List<?>)ticking.get(world)) {
            var ticker = (TickingBlockEntity)entry;
            var at = ticker.getPos();
            if (at.getX() >= 8 && at.getX() <= 11 && at.getY() == 140 && at.getZ() == 0)
                out.println("order " + BuiltInRegistries.BLOCK.getKey(world.getBlockState(at).getBlock()));
        }
        world.getServer().getPlayerList().remove(player);
    }

    private boolean recording;

    private void bundles() throws Exception {
        var player = reader("bundles");
        var witness = reader("witness");
        player.setNoGravity(true);
        var menu = player.inventoryMenu;
        var ops = world.registryAccess().createSerializationContext(NbtOps.INSTANCE);
        var hashes = world.registryAccess().createSerializationContext(net.minecraft.util.HashOps.CRC32C_INSTANCE);
        recording = true;
        for (String step : List.of(
                "9 stick 1 {attribute_modifiers:[{type:armor,id:'test:tough',amount:2.0d,operation:add_value,slot:head}]}",
                "10 stick 1 {enchantable:{value:4}}",
                "11 stick 1 {repairable:{items:'#minecraft:repairs_diamond_armor'}}",
                "12 stick 1 {break_sound:'minecraft:item.shield.break'}",
                "13 stick 1 {weapon:{item_damage_per_attack:3}}",
                "14 stick 1 {use_effects:{can_sprint:1b}}",
                "15 stick 1 {damage_resistant:{types:'#minecraft:is_fire'}}",
                "16 bundle 1 {bundle_contents:[{id:diamond_helmet,components:{'!equippable':{}}}]}",
                "17 stick 1 {custom_model_data:{floats:[2.0f],strings:['test']}}",
                "18 stick 1 {can_break:{predicates:{damage:{durability:{min:3}}}}}",
                "19 stick 1 {can_place_on:{predicates:{custom_name:{}}}}",
                "20 stick 1 {can_break:{predicates:{enchantments:[{enchantments:sharpness}]}}}",
                "36 apple 1 {equippable:{slot:head}}", "36 use", "36 hungry", "36 use", "36 stop",
                "36 shield 1 {equippable:{slot:head}}", "36 use",
                "36 shield 1 {equippable:{slot:head}}", "36 use",
                "36 iron_helmet", "36 use",
                "36 stone 1 {bundle_contents:[]}", "37 dirt 4", "37 left", "36 left", "37 left",
                "36 bundle", "36 use", "36 tick 199", "36 tick",
                "36 bundle", "37 stone 48", "38 ender_pearl 8", "39 red_bundle",
                "37 left", "36 left", "38 left", "36 left", "38 left",
                "36 select 1", "36 right", "40 left", "36 left", "38 left", "41 right", "36 left",
                "36 left", "39 left", "39 right", "36 left",
                "36 left", "40 left", "41 left", "36 left", "36 use",
                "36 tick", "36 tick", "36 tick", "36 tick", "36 tick", "36 tick", "36 tick", "36 tick",
                "36 tick", "36 tick", "36 tick", "36 tick", "36 tick", "36 tick", "36 tick", "36 stop",
                "36 iron_helmet", "36 use", "45 diamond_helmet", "45 use",
                "36 elytra", "36 use", "36 iron_chestplate", "36 use",
                "36 carved_pumpkin 2", "36 use", "36 skeleton_skull", "36 use",
                "36 stone 2 {equippable:{slot:head}}", "36 use",
                "36 stick 1 {equippable:{slot:head,allowed_entities:pig}}", "36 use",
                "36 diamond_boots 1 {enchantments:{binding_curse:1}}", "36 use",
                "38 bundle", "38 left", "8 left", "38 left",
                "36 iron_boots", "36 use", "36 iron_helmet 1 {'!equippable':{}}", "36 use",
                "36 creative", "36 iron_leggings", "36 use", "36 diamond_leggings", "36 use")) {
            String[] parts = step.split(" ");
            int slot = Integer.parseInt(parts[0]);
            out.println("step\t" + step);
            switch (parts[1]) {
                case "left", "right" -> menu.clicked(slot, parts[1].equals("left") ? 0 : 1,
                    net.minecraft.world.inventory.ContainerInput.PICKUP, player);
                case "select" -> player.connection.handleBundleItemSelectedPacket(
                    new ServerboundSelectBundleItemPacket(slot, Integer.parseInt(parts[2])));
                case "creative" -> player.setGameMode(GameType.CREATIVE);
                case "hungry" -> player.getFoodData().setFoodLevel(10);
                case "tick" -> {
                    int ticks = parts.length > 2 ? Integer.parseInt(parts[2]) : 1;
                    for (int i = 0; i < ticks; i++) player.doTick();
                }
                case "stop" -> player.releaseUsingItem();
                case "use" -> {
                    var hand = slot == 45 ? InteractionHand.OFF_HAND : InteractionHand.MAIN_HAND;
                    player.gameMode.useItem(player, world, player.getItemInHand(hand), hand);
                }
                default -> {
                    var data = "{id:" + parts[1] + ",count:" + (parts.length > 2 ? parts[2] : "1")
                        + (parts.length > 3 ? ",components:" + parts[3] : "") + "}";
                    menu.getSlot(slot).set(ItemStack.CODEC.parse(ops,
                        net.minecraft.nbt.TagParser.parseCompoundFully(data)).getOrThrow());
                }
            }
            menu.broadcastChanges();
            out.println("use\t" + player.isUsingItem() + "\t" + player.getStats().getValue(
                net.minecraft.stats.Stats.ITEM_USED.get(net.minecraft.world.item.Items.BUNDLE)));
            for (int i : new int[]{-1, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 36, 37, 38, 39, 40, 41, 45}) {
                if (i >= 9 && i <= 20 && i != slot) continue;
                var stack = i == -1 ? menu.getCarried() : menu.getSlot(i).getItem();
                buffer.clear();
                ItemStack.OPTIONAL_STREAM_CODEC.encode(buffer, stack);
                String wire = ByteBufUtil.hexDump(buffer);
                buffer.clear();
                net.minecraft.network.HashedStack.STREAM_CODEC.encode(buffer,
                    net.minecraft.network.HashedStack.create(stack, c -> c.encodeValue(hashes).getOrThrow().asInt()));
                out.println("slot\t" + i + "\t" + wire + "\t" + ByteBufUtil.hexDump(buffer) + "\t"
                    + (stack.isEmpty() ? "-" : ItemStack.CODEC.encodeStart(ops, stack).getOrThrow()));
            }
        }
        recording = false;
        world.getServer().getPlayerList().remove(witness);
        world.getServer().getPlayerList().remove(player);
    }

    private void awaitTickingChunk() throws Exception {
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
            for (int i = 0; i < 256 && (boolean) poll.invoke(world.getServer()); i++) {}
            for (int i = 0; i < 64 && world.getChunkSource().pollTask(); i++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Chunk never started ticking");
        }
    }

    private void boats() throws Exception {
        awaitTickingChunk();
        var player = reader("Sailor");
        player.setPos(5.5, 141, 6.5);
        var hopperPos = new BlockPos(5, 140, 8);
        for (var kind : List.of(EntityTypes.OAK_CHEST_BOAT, EntityTypes.BAMBOO_CHEST_RAFT)) {
            world.setBlockAndUpdate(hopperPos, Blocks.HOPPER.defaultBlockState());
            var hopper = (HopperBlockEntity) world.getBlockEntity(hopperPos);
            var boat = kind.create(world, EntitySpawnReason.COMMAND);
            boat.setPos(5.5, 141, 8.5);
            world.addFreshEntity(boat);
            out.println("boat " + BuiltInRegistries.ENTITY_TYPE.getKey(kind).getPath());
            player.setShiftKeyDown(true);
            player.interactOn(boat, InteractionHand.MAIN_HAND, Vec3.ZERO);
            out.println("opened " + (player.containerMenu != player.inventoryMenu) + " " + boat.getContainerSize());
            player.closeContainer();
            player.setShiftKeyDown(false);
            boat.setItem(26, new ItemStack(Items.DIAMOND, 3));
            for (int tick = 1; tick <= 18; tick++) {
                HopperBlockEntity.pushItemsTick(world, hopperPos, world.getBlockState(hopperPos), hopper);
                out.printf("tick %d %d %d%n", tick, boat.getItem(26).getCount(), hopper.getItem(0).getCount());
            }
            // Power the rail explicitly to separate detection from the comparator reading.
            var rail = Blocks.DETECTOR_RAIL.defaultBlockState()
                .setValue(net.minecraft.world.level.block.state.properties.BlockStateProperties.POWERED, true);
            var pos = hopperPos.above();
            boat.setItem(0, new ItemStack(Items.DIAMOND, 64));
            out.println("signal " + rail.getAnalogOutputSignal(world, pos, Direction.NORTH));
            boat.discard();
            hopper.clearContent();
            world.setBlockAndUpdate(hopperPos, Blocks.AIR.defaultBlockState());
        }
        world.getServer().getPlayerList().remove(player);
    }

    private void archaeology(Path ruin) throws Exception {
        String sample;
        try (var lines = java.nio.file.Files.lines(ruin)) {
            sample = lines.filter(s -> s.startsWith("nbt {") && s.contains("minecraft:brushable_block")).findFirst().orElseThrow().substring(4);
        }
        var original = net.minecraft.nbt.TagParser.parseCompoundFully(sample);
        if (!original.contains("LootTableSeed")) throw new IllegalArgumentException("Expected seeded ruin loot");
        awaitTickingChunk();
        var player = reader("listener");
        var witness = reader("witness");
        var server = world.getServer();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        var hand = InteractionHand.MAIN_HAND;
        var hit = new BlockHitResult(Vec3.atCenterOf(pos), Direction.SOUTH, pos, false);
        world.setBlockAndUpdate(pos.below(), Blocks.STONE.defaultBlockState());
        world.setBlockAndUpdate(pos.south(3).below(), Blocks.STONE.defaultBlockState());
        world.setBlockAndUpdate(pos.east(3).below(), Blocks.STONE.defaultBlockState());
        player.snapTo(0.5, 140, 3.5, 180, 20);
        world.tick(() -> true);
        player.doTick();
        witness.setPos(3, 140, 3);
        witness.connection.chunkSender.sendNextChunks(witness);
        recording = true;
        for (String plot : List.of("sand", "gravel", "turn", "switch", "reload", "ruin")) {
            world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
            String type = plot.equals("gravel") ? "gravel" : "sand";
            boolean ruinPlot = plot.equals("ruin");
            String data = ruinPlot ? original.toString() : "{LootTable:'minecraft:archaeology/ocean_ruin_warm',LootTableSeed:42L}";
            server.getCommands().performPrefixedCommand(source, "setblock 0 140 0 suspicious_" + type
                + data);
            if (plot.equals("gravel")) player.snapTo(3.5, 140, 0.5, 90, 20);
            else player.snapTo(0.5, 140, 3.5, 180, 20);
            player.setOldPosAndRot();
            var brush = new ItemStack(Items.BRUSH);
            player.setItemInHand(hand, brush);
            player.gameMode.useItemOn(player, world, brush, hand, hit);
            for (int retry = 0; retry < 10 && !player.isUsingItem(); retry++) {
                world.tick(() -> true);
                player.doTick();
                player.gameMode.useItemOn(player, world, brush, hand, hit);
            }
            if (!player.isUsingItem()) throw new IllegalStateException("No brush use on " + plot);
            for (int t = 0; t <= 175; t++) {
                if (t == 68) {
                    if (plot.equals("turn")) player.setXRot(-90);
                    if (plot.equals("switch")) player.setItemInHand(hand, ItemStack.EMPTY);
                    if (plot.equals("reload") || ruinPlot) reload(world.getBlockEntity(pos));
                }
                if (t > 0) {
                    world.tick(() -> true);
                    player.doTick();
                }
                var entity = world.getBlockEntity(pos);
                out.println(plot + " " + t + " " + player.isUsingItem() + " " + brush.getDamageValue()
                    + " " + world.getBlockState(pos) + " " + (entity == null ? "-" :
                        entity.saveWithoutMetadata(world.registryAccess()) + " " + entity.getUpdateTag(world.registryAccess())));
                drops();
            }
            player.stopUsingItem();
        }
        server.getCommands().performPrefixedCommand(source, "setblock 0 140 0 decorated_pot{LootTable:'minecraft:pots/trial_chambers/corridor',LootTableSeed:42L}");
        var pending = world.getBlockEntity(pos);
        out.println("pending " + pending.saveWithoutMetadata(world.registryAccess()) + " " + pending.getUpdateTag(world.registryAccess()));
        player.setItemInHand(hand, ItemStack.EMPTY);
        player.gameMode.useItemOn(player, world, ItemStack.EMPTY, hand, hit);
        world.tick(() -> true);
        out.println("opened " + pending.saveWithoutMetadata(world.registryAccess()) + " " + pending.getUpdateTag(world.registryAccess()));
        world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
        drops();
        for (String tool : List.of("air", "iron_pickaxe", "silk", "arrow")) {
            server.getCommands().performPrefixedCommand(source, "setblock 0 140 0 decorated_pot{sherds:{front:{id:'minecraft:archer_pottery_sherd'}}}");
            for (var item : List.of(Items.AIR, Items.STONE, Items.DIAMOND, Items.STONE)) {
                var held = item == Items.AIR ? ItemStack.EMPTY : new ItemStack(item, 2);
                player.setItemInHand(hand, held);
                var result = player.gameMode.useItemOn(player, world, held, hand, hit);
                world.tick(() -> true);
                var pot = world.getBlockEntity(pos);
                out.println("pot " + item + " " + result.consumesAction() + " " + held.getCount() + " "
                    + pot.saveWithoutMetadata(world.registryAccess()) + " " + pot.getUpdateTag(world.registryAccess()));
            }
            out.println("break " + tool);
            if (tool.equals("arrow")) {
                server.getCommands().performPrefixedCommand(source, "summon arrow 0.5 140.5 2.0 {Motion:[0d,0d,-1.5d]}");
                world.tick(() -> true);
            } else {
                player.setItemInHand(hand, tool.equals("air") ? ItemStack.EMPTY : new ItemStack(Items.IRON_PICKAXE));
                if (tool.equals("silk")) server.getCommands().performPrefixedCommand(source, "enchant listener silk_touch");
                player.gameMode.destroyBlock(pos);
            }
            drops();
            out.println("after " + world.getBlockState(pos));
        }
        server.getPlayerList().remove(witness);
        server.getPlayerList().remove(player);
    }

    private void brushTicks(ServerPlayer p, ServerPlayer q, int ticks, String label) {
        for (int t = 1; t <= ticks; t++) {
            world.tick(() -> true);
            p.doTick();
            if (q != null) q.doTick();
            var e = world.getBlockEntity(pos);
            int falling = world.getEntitiesOfClass(net.minecraft.world.entity.item.FallingBlockEntity.class, new net.minecraft.world.phys.AABB(-5, 100, -5, 5, 160, 5)).size();
            out.println(label + " " + t + " " + p.isUsingItem() + " " + (q == null ? "-" : q.isUsingItem()) + " " + world.getBlockState(pos) + " " + world.getBlockState(pos.below()) + " falling=" + falling + " " + (e == null ? "-" : e.getUpdateTag(world.registryAccess())));
            drops();
        }
    }

    private void startBrush(ServerPlayer player, Direction face) {
        var hit = new BlockHitResult(Vec3.atCenterOf(pos), face, pos, false);
        var brush = new ItemStack(Items.BRUSH);
        player.setItemInHand(InteractionHand.MAIN_HAND, brush);
        for (int attempt = 0; attempt < 10; attempt++) {
            player.gameMode.useItemOn(player, world, brush, InteractionHand.MAIN_HAND, hit);
            if (player.isUsingItem()) return;
            world.tick(() -> true);
            player.doTick();
        }
        throw new IllegalStateException("Could not start brushing " + face);
    }

    private void brushPlot(ServerPlayer player, String material, String table, long seed) {
        var server = world.getServer();
        world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(),
            "setblock 0 140 0 suspicious_" + material + "{LootTable:'minecraft:archaeology/" + table + "',LootTableSeed:" + seed + "L}");
        player.snapTo(0.5, 140, 3.5, 180, 20);
        player.setOldPosAndRot();
        startBrush(player, Direction.SOUTH);
    }

    private void archextra() throws Exception {
        awaitTickingChunk();
        var player = reader("listener");
        var witness = reader("witness");
        var server = world.getServer();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        world.setBlockAndUpdate(pos.below(), Blocks.STONE.defaultBlockState());
        world.setBlockAndUpdate(pos.south(3).below(), Blocks.STONE.defaultBlockState());
        world.setBlockAndUpdate(pos.east(3).below(), Blocks.STONE.defaultBlockState());
        player.snapTo(0.5, 140, 3.5, 180, 20);
        witness.snapTo(3.5, 140, 3.5, 0, 0);
        world.tick(() -> true);
        player.doTick();
        witness.doTick();
        recording = true;
        // Seeds across the six tables.
        String[] tables = {"desert_pyramid", "desert_well", "ocean_ruin_cold", "ocean_ruin_warm", "trail_ruins_common", "trail_ruins_rare"};
        long[] seeds = {1L, 2L, 3L, 7L, 42L, -1L, 123456789L, -987654321012345L};
        for (String table : tables) for (long seed : seeds) {
            brushPlot(player, "sand", table, seed);
            out.println("seed " + table + " " + seed);
            for (int t = 0; t < 120 && !world.getBlockState(pos).is(Blocks.SAND); t++) { world.tick(() -> true); player.doTick(); }
            drops();
            player.stopUsingItem();
        }
        // An entity steps into the line of sight.
        brushPlot(player, "sand", "ocean_ruin_warm", 42L);
        brushTicks(player, null, 20, "blockpre");
        server.getCommands().performPrefixedCommand(source, "summon cow 0.5 140 2 {NoAI:1b,NoGravity:1b}");
        brushTicks(player, null, 5, "blocked");
        for (var e : world.getEntitiesOfClass(net.minecraft.world.entity.Mob.class, new net.minecraft.world.phys.AABB(0, 140, 1, 1, 142, 3))) e.discard();
        player.stopUsingItem();
        // Sample both sides of a scheduled tick.
        for (int duration : List.of(29, 30)) {
            brushPlot(player, "sand", "ocean_ruin_warm", 42L);
            brushTicks(player, null, duration, "fallpre");
            world.setBlockAndUpdate(pos.below(), Blocks.AIR.defaultBlockState());
            brushTicks(player, null, 4, "fall");
            player.stopUsingItem();
            for (var e : world.getEntitiesOfClass(net.minecraft.world.entity.item.FallingBlockEntity.class, new net.minecraft.world.phys.AABB(-50, -70, -50, 50, 320, 50))) e.discard();
            for (int y = 100; y <= 141; y++) world.setBlockAndUpdate(new BlockPos(0, y, 0), Blocks.AIR.defaultBlockState());
            world.setBlockAndUpdate(pos.below(), Blocks.STONE.defaultBlockState());
        }
        // Two players on different faces.
        witness.snapTo(3.5, 140, 0.5, 90, 20);
        witness.setOldPosAndRot();
        brushPlot(player, "sand", "ocean_ruin_warm", 42L);
        brushTicks(player, witness, 3, "two");
        startBrush(witness, Direction.EAST);
        brushTicks(player, witness, 80, "two");
        player.stopUsingItem(); witness.stopUsingItem();
        // Keep the player on solid ground while backing out of reach.
        for (int z = 4; z <= 7; z++) world.setBlockAndUpdate(pos.south(z).below(), Blocks.STONE.defaultBlockState());
        brushPlot(player, "gravel", "trail_ruins_common", 5L);
        for (int step = 0; step < 12 && player.isUsingItem(); step++) {
            double z = 3.5 + step * 0.25;
            double pitch = Math.toDegrees(Math.atan2(1.62 - 0.5, z - 0.5 - 0.5));
            player.snapTo(0.5, 140, z, 180, (float) pitch); player.setOldPosAndRot();
            out.println("distance z=" + z + " pitch=" + (float) pitch);
            brushTicks(player, null, 10, "dist");
        }
        player.stopUsingItem();
        recording = false;
        server.getPlayerList().remove(witness);
        server.getPlayerList().remove(player);
    }

    private void potproj() throws Exception {
        awaitTickingChunk();
        var server = world.getServer();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        world.setBlockAndUpdate(pos.below(), Blocks.STONE.defaultBlockState());
        for (String rule : List.of("true", "false")) {
            server.getCommands().performPrefixedCommand(source, "gamerule projectiles_can_break_blocks " + rule);
            for (String kind : List.of(
                    "fireball", "wither_skull", "dragon_fireball", "breeze_wind_charge",
                    "spectral_arrow", "ice_ball", "lingering_potion", "arrow", "snowball",
                    "ender_pearl", "egg", "splash_potion", "experience_bottle", "llama_spit",
                    "small_fireball", "wind_charge", "trident", "firework_rocket")) {
                world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
                server.getCommands().performPrefixedCommand(source, "setblock 0 140 0 decorated_pot");
                String extra = kind.equals("splash_potion") ? ",Item:{id:'minecraft:splash_potion',count:1}" : "";
                if (kind.equals("fireball")) extra = ",ExplosionPower:0b";
                String motion = kind.equals("small_fireball") || kind.equals("wind_charge") ? "acceleration_power:0.1d,Motion:[0d,0d,-1.5d]" : "Motion:[0d,0d,-1.5d]";
                server.getCommands().performPrefixedCommand(source, "summon " + kind + " 0.5 140.5 2.5 {" + motion + extra + "}");
                for (int t = 0; t < 6; t++) world.tick(() -> true);
                out.println("proj rule=" + rule + " " + kind + " " + world.getBlockState(pos));
                for (var e : world.getEntitiesOfClass(net.minecraft.world.entity.Entity.class, new net.minecraft.world.phys.AABB(-10, 130, -10, 10, 150, 10))) if (!(e instanceof ServerPlayer)) e.discard();
            }
        }
        server.getCommands().performPrefixedCommand(source, "gamerule projectiles_can_break_blocks true");
        for (String rule : List.of("true", "false")) {
            server.getCommands().performPrefixedCommand(source, "gamerule mob_griefing " + rule);
            world.setBlockAndUpdate(pos, Blocks.DECORATED_POT.defaultBlockState());
            var owner = EntityTypes.BLAZE.create(world, EntitySpawnReason.COMMAND);
            owner.setNoAi(true);
            owner.setPos(0.5, 140, 5);
            world.addFreshEntity(owner);
            var ball = EntityTypes.SMALL_FIREBALL.create(world, EntitySpawnReason.COMMAND);
            ball.setOwner(owner);
            ball.setPos(0.5, 140.5, 2.5);
            ball.setDeltaMovement(0, 0, -1.5);
            world.addFreshEntity(ball);
            for (int t = 0; t < 6; t++) world.tick(() -> true);
            out.println("mob " + rule + " " + world.getBlockState(pos));
            owner.discard();
            for (var e : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, new net.minecraft.world.phys.AABB(-10, 130, -10, 10, 150, 10))) e.discard();
        }
        var player = reader("listener");
        player.snapTo(0.5, 140, 5, 180, 20);
        for (var mode : List.of(GameType.SURVIVAL, GameType.ADVENTURE)) {
            player.setGameMode(mode);
            world.setBlockAndUpdate(pos, Blocks.DECORATED_POT.defaultBlockState());
            var snowball = EntityTypes.SNOWBALL.create(world, EntitySpawnReason.COMMAND);
            snowball.setOwner(player);
            snowball.setPos(0.5, 140.5, 2.5);
            snowball.setDeltaMovement(0, 0, -1.5);
            world.addFreshEntity(snowball);
            for (int t = 0; t < 6; t++) world.tick(() -> true);
            out.println("owner " + mode.getName() + " " + world.getBlockState(pos));
            for (var e : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, new net.minecraft.world.phys.AABB(-10, 130, -10, 10, 150, 10))) e.discard();
        }
        player.setGameMode(GameType.SURVIVAL);
        server.getCommands().performPrefixedCommand(source, "gamerule mob_griefing true");
        recording = true;
        world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
        player.snapTo(0.5, 140, 3.5, 180, 20); player.setOldPosAndRot();
        world.tick(() -> true); player.doTick();
        var ops = world.registryAccess().createSerializationContext(NbtOps.INSTANCE);
        var potItem = ItemStack.CODEC.parse(ops, net.minecraft.nbt.TagParser.parseCompoundFully("{id:'minecraft:decorated_pot',count:1,components:{'minecraft:pot_decorations':{front:{id:'minecraft:archer_pottery_sherd'}},'minecraft:container':[{slot:0,item:{id:'minecraft:diamond',count:5}}]}}")).getOrThrow();
        item("placeitem", potItem);
        player.setItemInHand(InteractionHand.MAIN_HAND, potItem);
        var r = player.gameMode.useItemOn(player, world, potItem, InteractionHand.MAIN_HAND, new BlockHitResult(new Vec3(0.5, 140, 0.5), Direction.UP, pos.below(), false));
        world.tick(() -> true);
        var be = world.getBlockEntity(pos);
        out.println("placed " + r + " " + world.getBlockState(pos) + " " + (be == null ? "-" : be.saveWithoutMetadata(world.registryAccess())));
        player.snapTo(0.5, 140, 15, 180, 20);
        // Explosion beside a full pot.
        server.getCommands().performPrefixedCommand(source, "summon tnt 0.5 140 1.5 {fuse:0}");
        for (int t = 0; t < 3; t++) world.tick(() -> true);
        out.println("exploded " + world.getBlockState(pos));
        for (var e : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, new net.minecraft.world.phys.AABB(-10, 130, -10, 10, 150, 10))) { item("blastdrop", e.getItem()); e.discard(); }
        // Comparator beside an unopened loot pot.
        world.setBlockAndUpdate(pos.below(), Blocks.STONE.defaultBlockState());
        world.setBlockAndUpdate(pos.east().below(), Blocks.STONE.defaultBlockState());
        world.setBlockAndUpdate(pos.east(2).below(), Blocks.STONE.defaultBlockState());
        server.getCommands().performPrefixedCommand(source, "setblock 0 140 0 decorated_pot{LootTable:'minecraft:pots/trial_chambers/corridor',LootTableSeed:42L}");
        server.getCommands().performPrefixedCommand(source, "setblock 1 140 0 comparator[facing=west]");
        for (int t = 0; t < 4; t++) world.tick(() -> true);
        out.println("lootpot comparator " + world.getBlockState(pos.east()) + " " + world.getBlockEntity(pos).saveWithoutMetadata(world.registryAccess()));
        recording = false;
        server.getPlayerList().remove(player);
    }

    private void potdrops() throws Exception {
        awaitTickingChunk();
        var server = world.getServer();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        world.setBlockAndUpdate(pos.below(), Blocks.STONE.defaultBlockState());
        // Keep the witness clear of flight paths, blasts and item pickup while still in range of sounds and level events.
        var witness = reader("witness");
        witness.snapTo(6.5, 140, 0.5, 90, 0);
        witness.setOldPosAndRot();
        world.tick(() -> true);
        witness.doTick();
        String filledPot = "setblock 0 140 0 decorated_pot{sherds:{front:{id:'minecraft:archer_pottery_sherd'},back:{id:'minecraft:angler_pottery_sherd'}},item:{id:'minecraft:diamond',count:3}}";
        String explicitBricksPot = "setblock 0 140 0 decorated_pot{sherds:{back:{id:'minecraft:brick'},left:{id:'minecraft:brick'},right:{id:'minecraft:brick'},front:{id:'minecraft:brick'}},item:{id:'minecraft:diamond',count:3}}";
        String mixedPot = "setblock 0 140 0 decorated_pot{sherds:{back:{id:'minecraft:angler_pottery_sherd'},left:{id:'minecraft:brick'},right:{id:'minecraft:brick'},front:{id:'minecraft:archer_pottery_sherd'}},item:{id:'minecraft:diamond',count:3}}";
        var kinds = List.of(
            "wind_charge", "breeze_wind_charge", "snowball", "egg", "ender_pearl",
            "arrow", "spectral_arrow", "trident", "fireball", "small_fireball",
            "splash_potion", "lingering_potion", "experience_bottle", "firework_rocket"
        );
        for (String rule : List.of("true", "false")) {
            server.getCommands().performPrefixedCommand(source, "gamerule projectiles_can_break_blocks " + rule);
            for (String kind : kinds) {
                potShot(source, "filled rule=" + rule + " " + kind, filledPot, kind, null);
            }
        }
        server.getCommands().performPrefixedCommand(source, "gamerule projectiles_can_break_blocks true");
        for (String kind : List.of("wind_charge", "breeze_wind_charge", "snowball", "egg", "arrow", "trident", "fireball", "small_fireball", "firework_rocket")) {
            potShot(source, "plain rule=true " + kind, "setblock 0 140 0 decorated_pot", kind, null);
        }
        for (String kind : List.of("wind_charge", "snowball", "egg", "arrow")) {
            potShot(source, "bricks rule=true " + kind, explicitBricksPot, kind, null);
            potShot(source, "mixed rule=true " + kind, mixedPot, kind, null);
        }
        for (String rule : List.of("true", "false")) {
            server.getCommands().performPrefixedCommand(source, "gamerule mob_griefing " + rule);
            for (String pair : List.of("blaze:small_fireball", "breeze:breeze_wind_charge", "zombie:snowball", "skeleton:arrow")) {
                var parts = pair.split(":");
                potMobShot(source, "mob grief=" + rule + " " + parts[0] + " " + parts[1], filledPot, parts[0], parts[1]);
            }
        }
        server.getCommands().performPrefixedCommand(source, "gamerule mob_griefing false");
        var shooter = reader("listener");
        shooter.snapTo(0.5, 140, 8.5, 180, 0);
        shooter.setOldPosAndRot();
        for (var mode : List.of(GameType.SURVIVAL, GameType.ADVENTURE)) {
            shooter.setGameMode(mode);
            for (String kind : List.of("snowball", "wind_charge", "arrow")) {
                potShot(source, "owner " + mode.getName() + " " + kind, filledPot, kind, shooter);
            }
        }
        // Also check a plain pot placed by a player from an unpatched decorated_pot item,
        // and a setblock plain pot broken by pickaxe vs hand.
        shooter.setGameMode(GameType.SURVIVAL);
        server.getCommands().performPrefixedCommand(source, "gamerule mob_griefing true");
        world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
        clearShotEntities();
        server.getCommands().performPrefixedCommand(source, "setblock 0 140 0 decorated_pot");
        world.tick(() -> true);
        var setblockBe = world.getBlockEntity(pos);
        out.println("setblock_plain_nbt " + (setblockBe == null ? "-" : setblockBe.saveWithoutMetadata(world.registryAccess())));
        shooter.snapTo(0.5, 140, 3.5, 180, 20);
        shooter.setOldPosAndRot();
        shooter.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.IRON_PICKAXE));
        shooter.gameMode.destroyBlock(pos);
        out.println("setblock_plain_pickaxe");
        recordSortedDrops();
        clearShotEntities();
        server.getCommands().performPrefixedCommand(source, "setblock 0 140 0 decorated_pot");
        world.tick(() -> true);
        shooter.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
        shooter.gameMode.destroyBlock(pos);
        out.println("setblock_plain_hand");
        recordSortedDrops();
        clearShotEntities();
        world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
        clearShotEntities();
        shooter.snapTo(0.5, 140, 3.5, 180, 20);
        shooter.setOldPosAndRot();
        world.tick(() -> true);
        shooter.doTick();
        var plainItem = new ItemStack(Items.DECORATED_POT);
        shooter.setItemInHand(InteractionHand.MAIN_HAND, plainItem);
        shooter.gameMode.useItemOn(shooter, world, plainItem, InteractionHand.MAIN_HAND,
            new BlockHitResult(new Vec3(0.5, 140, 0.5), Direction.UP, pos.below(), false));
        world.tick(() -> true);
        var placedBe = world.getBlockEntity(pos);
        out.println("placed_plain_nbt " + (placedBe == null ? "-" : placedBe.saveWithoutMetadata(world.registryAccess())));
        shooter.snapTo(0.5, 140, 8.5, 180, 0);
        shooter.setOldPosAndRot();
        out.println("shot placed_plain wind_charge");
        recording = true;
        server.getCommands().performPrefixedCommand(source, "summon wind_charge 0.5 140.5 2.5 {acceleration_power:0.1d,Motion:[0d,0d,-1.5d]}");
        for (int t = 0; t < 6; t++) world.tick(() -> true);
        recording = false;
        out.println("state " + world.getBlockState(pos));
        recordSortedDrops();
        clearShotEntities();
        server.getPlayerList().remove(shooter);
        server.getPlayerList().remove(witness);
    }

    private void potShot(
        net.minecraft.commands.CommandSourceStack source,
        String label,
        String potCmd,
        String kind,
        net.minecraft.world.entity.Entity owner
    ) throws Exception {
        var server = world.getServer();
        world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
        clearShotEntities();
        server.getCommands().performPrefixedCommand(source, potCmd);
        world.tick(() -> true);
        out.println("shot " + label);
        recording = true;
        if (owner != null) {
            net.minecraft.world.entity.projectile.Projectile proj = switch (kind) {
                case "snowball" -> EntityTypes.SNOWBALL.create(world, EntitySpawnReason.COMMAND);
                case "wind_charge" -> EntityTypes.WIND_CHARGE.create(world, EntitySpawnReason.COMMAND);
                case "arrow" -> EntityTypes.ARROW.create(world, EntitySpawnReason.COMMAND);
                default -> throw new IllegalArgumentException(kind);
            };
            proj.setOwner(owner);
            proj.setPos(0.5, 140.5, 2.5);
            proj.setDeltaMovement(0, 0, -1.5);
            world.addFreshEntity(proj);
        } else {
            String extra = switch (kind) {
                case "splash_potion" -> ",Item:{id:'minecraft:splash_potion',count:1}";
                case "lingering_potion" -> ",Item:{id:'minecraft:lingering_potion',count:1}";
                case "fireball" -> ",ExplosionPower:0b";
                default -> "";
            };
            String motion = (kind.equals("small_fireball") || kind.equals("wind_charge") || kind.equals("breeze_wind_charge"))
                ? "acceleration_power:0.1d,Motion:[0d,0d,-1.5d]" : "Motion:[0d,0d,-1.5d]";
            server.getCommands().performPrefixedCommand(source, "summon " + kind + " 0.5 140.5 2.5 {" + motion + extra + "}");
        }
        for (int t = 0; t < 6; t++) world.tick(() -> true);
        recording = false;
        out.println("state " + world.getBlockState(pos));
        recordSortedDrops();
        clearShotEntities();
    }

    private void potMobShot(
        net.minecraft.commands.CommandSourceStack source,
        String label,
        String potCmd,
        String mobKind,
        String projKind
    ) throws Exception {
        var server = world.getServer();
        world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
        clearShotEntities();
        server.getCommands().performPrefixedCommand(source, potCmd);
        world.tick(() -> true);
        var mob = switch (mobKind) {
            case "blaze" -> EntityTypes.BLAZE.create(world, EntitySpawnReason.COMMAND);
            case "breeze" -> EntityTypes.BREEZE.create(world, EntitySpawnReason.COMMAND);
            case "zombie" -> EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
            case "skeleton" -> EntityTypes.SKELETON.create(world, EntitySpawnReason.COMMAND);
            default -> throw new IllegalArgumentException(mobKind);
        };
        mob.setNoAi(true);
        mob.setSilent(true);
        mob.setPos(0.5, 140, 8.5);
        world.setBlockAndUpdate(new BlockPos(0, 143, 8), Blocks.STONE.defaultBlockState());
        world.addFreshEntity(mob);
        out.println("shot " + label);
        recording = true;
        net.minecraft.world.entity.projectile.Projectile proj = switch (projKind) {
            case "small_fireball" -> EntityTypes.SMALL_FIREBALL.create(world, EntitySpawnReason.COMMAND);
            case "breeze_wind_charge" -> EntityTypes.BREEZE_WIND_CHARGE.create(world, EntitySpawnReason.COMMAND);
            case "snowball" -> EntityTypes.SNOWBALL.create(world, EntitySpawnReason.COMMAND);
            case "arrow" -> EntityTypes.ARROW.create(world, EntitySpawnReason.COMMAND);
            default -> throw new IllegalArgumentException(projKind);
        };
        proj.setOwner(mob);
        proj.setPos(0.5, 140.5, 2.5);
        proj.setDeltaMovement(0, 0, -1.5);
        world.addFreshEntity(proj);
        for (int t = 0; t < 6; t++) world.tick(() -> true);
        recording = false;
        out.println("state " + world.getBlockState(pos));
        recordSortedDrops();
        mob.discard();
        clearShotEntities();
    }

    private void recordSortedDrops() {
        var ops = world.registryAccess().createSerializationContext(NbtOps.INSTANCE);
        var totals = new java.util.TreeMap<String, Integer>();
        for (var e : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, new net.minecraft.world.phys.AABB(-10, 130, -10, 10, 150, 10))) {
            var stack = e.getItem();
            var single = stack.copyWithCount(1);
            buffer.clear();
            ItemStack.OPTIONAL_STREAM_CODEC.encode(buffer, single);
            var key = ByteBufUtil.hexDump(buffer) + "\t" + ItemStack.CODEC.encodeStart(ops, single).getOrThrow();
            totals.merge(key, stack.getCount(), Integer::sum);
            e.discard();
        }
        for (var entry : totals.entrySet()) {
            out.println("drop\t" + entry.getValue() + "\t" + entry.getKey());
        }
    }

    private void clearShotEntities() {
        for (var e : world.getEntitiesOfClass(net.minecraft.world.entity.Entity.class, new net.minecraft.world.phys.AABB(-12, 130, -12, 12, 150, 12))) {
            if (!(e instanceof ServerPlayer)) e.discard();
        }
    }

    private void drops() {
        for (var entity : com.google.common.collect.ImmutableList.copyOf(world.getAllEntities())) {
            if (!(entity instanceof net.minecraft.world.entity.item.ItemEntity drop)) continue;
            if (drop.getDeltaMovement().lengthSqr() == 0) out.println("position " + drop.getX() + " " + drop.getY() + " " + drop.getZ());
            item("drop", drop.getItem());
            drop.discard();
        }
    }

    private void crafter() throws Exception {
        awaitTickingChunk();
        var player = reader("crafter");
        world.setBlockAndUpdate(pos, Blocks.CRAFTER.defaultBlockState());
        recording = true;
        world.getBlockState(pos).useWithoutItem(world, player,
            new BlockHitResult(Vec3.atCenterOf(pos), Direction.UP, pos, false));
        var menu = player.containerMenu;
        new ServerboundContainerSlotStateChangedPacket(0, menu.containerId, false).handle(player.connection);
        menu.broadcastChanges();
        menu.getSlot(10).set(new ItemStack(Items.OAK_LOG, 4));
        menu.broadcastChanges();
        menu.quickMoveStack(player, 10);
        menu.broadcastChanges();
        new ServerboundContainerSlotStateChangedPacket(1, menu.containerId, false).handle(player.connection);
        menu.broadcastChanges();
        world.setBlockAndUpdate(pos.east(), Blocks.REDSTONE_BLOCK.defaultBlockState());
        for (int tick = 1; tick <= 10; tick++) {
            world.tick(() -> true);
            menu.broadcastChanges();
            out.println("tick " + tick + " " + world.getBlockEntity(pos).saveWithoutMetadata(world.registryAccess()));
        }
        world.getServer().getPlayerList().remove(player);
    }

    private void jukebox() throws Exception {
        awaitTickingChunk();
        var player = reader("listener");
        var witness = reader("witness");
        var source = world.getServer().createCommandSourceStack().withSuppressedOutput();
        var hit = new BlockHitResult(Vec3.atCenterOf(pos), Direction.UP, pos, false);
        recording = true;
        for (String cover : List.of("air", "barrel", "chest", "copper_chest")) {
            world.setBlockAndUpdate(pos.above(), Blocks.AIR.defaultBlockState());
            world.setBlockAndUpdate(pos, Blocks.JUKEBOX.defaultBlockState());
            out.println("cover " + cover);
            if (!cover.equals("air")) {
                world.getServer().getCommands().performPrefixedCommand(source,
                    "setblock 0 141 0 " + cover + "{Items:[{Slot:2b,id:'minecraft:music_disc_cat',count:1},{Slot:6b,id:'minecraft:music_disc_13',count:1}]}");
                world.getBlockState(pos.above()).useWithoutItem(world, player,
                    new BlockHitResult(Vec3.atCenterOf(pos.above()), Direction.UP, pos.above(), false));
                out.println("slots " + player.containerMenu.slots.size());
                for (int tick = 1; tick <= 3; tick++) {
                    world.tick(() -> true);
                    player.containerMenu.broadcastChanges();
                    out.println("tick " + tick + " " + world.getBlockEntity(pos).saveWithoutMetadata(world.registryAccess())
                        + " " + world.getBlockEntity(pos.above()).saveWithoutMetadata(world.registryAccess()));
                }
                player.closeContainer();
            }
            var box = world.getBlockEntity(pos);
            for (var item : List.of(Items.AIR, Items.MUSIC_DISC_13, Items.MUSIC_DISC_CAT, Items.AIR)) {
                var held = item == Items.AIR ? ItemStack.EMPTY : new ItemStack(item);
                player.setItemInHand(InteractionHand.MAIN_HAND, held);
                var result = player.gameMode.useItemOn(player, world, held, InteractionHand.MAIN_HAND, hit);
                out.println("click " + item + " " + result.consumesAction() + " "
                    + world.getBlockState(pos) + " " + box.saveWithoutMetadata(world.registryAccess()));
                if (player.containerMenu != player.inventoryMenu) player.closeContainer();
            }
        }
        world.getServer().getPlayerList().remove(witness);
        world.getServer().getPlayerList().remove(player);
    }

    private void run() throws Exception {
        var player = reader("Author");
        player.setPos(0.5, 140, 2.5);
        player.getEnderChestInventory().setItem(26, new ItemStack(Items.DIAMOND, 7));
        var output = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
            net.minecraft.util.ProblemReporter.DISCARDING, world.registryAccess());
        player.saveWithoutId(output);
        out.println("ender\t" + output.buildResult().get("EnderItems"));
        var hit = new BlockHitResult(Vec3.atCenterOf(pos), Direction.UP, pos, false);
        world.setBlockAndUpdate(pos, Blocks.ENDER_CHEST.defaultBlockState());
        world.getBlockState(pos).useWithoutItem(world, player, hit);
        player.closeContainer();
        var server = world.getServer();
        var commands = server.getCommands();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        for (String block : List.of("blue_shulker_box", "chest", "trapped_chest", "copper_chest",
                "barrel", "hopper", "dispenser", "dropper", "furnace", "blast_furnace", "smoker",
                "brewing_stand", "crafter", "beacon", "enchanting_table")) {
            out.println("block\t" + block);
            commands.performPrefixedCommand(source, "setblock 0 140 0 " + block +
                "{CustomName:'Vault',lock:{items:'minecraft:stick',count:{min:2}}}");
            out.println("try\t0");
            player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
            world.getBlockState(pos).useWithoutItem(world, player, hit);
            if (player.containerMenu != player.inventoryMenu) player.closeContainer();
            out.println("try\t2");
            player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.STICK, 2));
            world.getBlockState(pos).useWithoutItem(world, player, hit);
            if (player.containerMenu != player.inventoryMenu) player.closeContainer();
            if (block.equals("blue_shulker_box")) {
                var box = (ShulkerBoxBlockEntity) world.getBlockEntity(pos);
                box.setItem(3, new ItemStack(Items.DIAMOND, 7));
                out.println("saved\t" + box.saveWithoutMetadata(world.registryAccess()));
                var state = world.getBlockState(pos);
                var drops = net.minecraft.world.level.block.Block.getDrops(state, world, pos, box, player, ItemStack.EMPTY);
                item("drop", drops.getFirst());
            }
        }
        for (String block : List.of("jukebox", "chiseled_bookshelf", "decorated_pot", "lectern",
                "oak_shelf", "ender_chest", "enchanting_table")) {
            commands.performPrefixedCommand(source, "setblock 0 140 0 " + block +
                "{CustomName:'Vault',lock:{items:'minecraft:stick'}}");
            var saved = world.getBlockEntity(pos).saveWithoutMetadata(world.registryAccess());
            if (saved.contains("lock")) throw new AssertionError("Unexpected lock on " + block);
        }
        for (String block : List.of("shulker_box", "red_shulker_box", "chest", "ender_chest")) {
            for (String above : List.of("stone", "glass", "oak_slab[type=top]", "air")) {
                out.println("clearance\t" + block + "\t" + above);
                world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
                commands.performPrefixedCommand(source, "setblock 0 140 0 " + block);
                commands.performPrefixedCommand(source, "setblock 0 141 0 " + above);
                world.getBlockState(pos).useWithoutItem(world, player, hit);
                out.println("opened\t" + (player.containerMenu != player.inventoryMenu));
                if (player.containerMenu != player.inventoryMenu) player.closeContainer();
            }
        }
        var floor = pos.east().below();
        world.setBlockAndUpdate(floor, Blocks.STONE.defaultBlockState());
        var place = new BlockHitResult(Vec3.atCenterOf(floor), Direction.UP, floor, false);
        player.setYRot(0);
        for (String first : List.of("copper_chest", "weathered_copper_chest", "waxed_exposed_copper_chest")) {
            for (String other : List.of("chest", "trapped_chest", "copper_chest", "weathered_copper_chest",
                    "waxed_exposed_copper_chest", "waxed_oxidized_copper_chest")) {
                world.setBlockAndUpdate(pos.above(), Blocks.AIR.defaultBlockState());
                world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
                world.setBlockAndUpdate(pos.east(), Blocks.AIR.defaultBlockState());
                commands.performPrefixedCommand(source, "setblock 0 140 0 " + first + "[facing=north]");
                var ops = world.registryAccess().createSerializationContext(NbtOps.INSTANCE);
                var stack = ItemStack.CODEC.parse(ops, net.minecraft.nbt.TagParser.parseCompoundFully("{id:'" + other + "'}")).getOrThrow();
                player.setItemInHand(InteractionHand.MAIN_HAND, stack);
                player.gameMode.useItemOn(player, world, player.getMainHandItem(), InteractionHand.MAIN_HAND, place);
                out.println("pair\t" + first + "\t" + other + "\t" + net.minecraft.world.level.block.Block.getId(world.getBlockState(pos))
                    + "\t" + net.minecraft.world.level.block.Block.getId(world.getBlockState(pos.east())));
                world.getBlockState(pos).useWithoutItem(world, player, hit);
                player.closeContainer();
            }
        }
        key("{items:'#minecraft:planks',components:{'minecraft:custom_name':'Key'},predicates:{'minecraft:custom_data':{key:12}}}",
            "{id:'oak_planks',components:{'minecraft:custom_name':'Key','minecraft:custom_data':{key:12,extra:1}}}");
        key("{items:['diamond_sword','diamond_pickaxe'],predicates:{'minecraft:damage':{damage:1,durability:{min:20}},'minecraft:enchantments':[{enchantments:'silk_touch',levels:1}]}}",
            "{id:'diamond_pickaxe',components:{'minecraft:damage':1,'minecraft:enchantments':{silk_touch:1}}}");
        key("{predicates:{'minecraft:container':{items:{contains:[{items:'diamond',count:{min:2}}]}}}}",
            "{id:'shulker_box',components:{'minecraft:container':[{slot:4,item:{id:'diamond',count:3}}]}}");
        key("{predicates:{'minecraft:bundle_contents':{items:{size:2,contains:[{items:'diamond'}]}}}}",
            "{id:'bundle',components:{'minecraft:bundle_contents':[{id:'diamond',count:1}]}}");
        key("{predicates:{'minecraft:potion_contents':{potions:'water'}}}",
            "{id:'potion',components:{'minecraft:potion_contents':{potion:'water'}}}");
        key("{predicates:{'minecraft:trim':{material:'iron',pattern:'coast'}}}",
            "{id:'diamond_helmet',components:{'minecraft:trim':{material:'iron',pattern:'coast'}}}");
        key("{predicates:{'minecraft:written_book_content':{title:'Key',author:'Alex',pages:{size:1}}}}",
            "{id:'written_book',components:{'minecraft:written_book_content':{title:'Key',author:'Alex',pages:['Hi']}}}");
        key("{predicates:{'minecraft:writable_book_content':{pages:{contains:['Test']}}}}",
            "{id:'writable_book',components:{'minecraft:writable_book_content':{pages:['Test']}}}");
        key("{predicates:{'minecraft:fireworks':{flight_duration:2,explosions:{size:0}}}}",
            "{id:'firework_rocket',components:{'minecraft:fireworks':{flight_duration:2}}}");
        key("{predicates:{'minecraft:firework_explosion':{shape:'star',has_trail:true}}}",
            "{id:'firework_star',components:{'minecraft:firework_explosion':{shape:'star',has_trail:true}}}");
        key("{predicates:{'minecraft:jukebox_playable':{song:'cat'}}}", "{id:'music_disc_cat'}");
        key("{predicates:{'minecraft:villager/variant':'desert'}}",
            "{id:'villager_spawn_egg',components:{'minecraft:villager/variant':'desert'}}");
        key("{predicates:{'minecraft:attribute_modifiers':{modifiers:{contains:[{attribute:'attack_damage',amount:{min:5.0}}]}}}}",
            "{id:'diamond_sword'}");
        key("{components:{'minecraft:rarity':'common','minecraft:max_stack_size':64}}", "{id:'stick'}");
        key("{predicates:{'minecraft:stored_enchantments':[{enchantments:'silk_touch',levels:1}]}}",
            "{id:'enchanted_book',components:{'minecraft:stored_enchantments':{fortune:2}}}");
        player.setGameMode(GameType.SPECTATOR);
        player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
        for (String block : List.of("trapped_chest", "blue_shulker_box", "ender_chest", "barrel", "furnace",
                "brewing_stand", "dispenser", "hopper", "crafter", "beacon")) {
            var cases = switch (block) {
                case "trapped_chest", "blue_shulker_box" -> List.of("blocked", "loot", "locked");
                case "barrel", "dispenser", "hopper" -> List.of("loot", "locked");
                default -> List.of("locked");
            };
            for (String test : cases) {
                out.println("spectate\t" + block + "\t" + test);
                world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
                world.setBlockAndUpdate(pos.above(), (test.equals("blocked") ? Blocks.STONE : Blocks.AIR).defaultBlockState());
                String data = test.equals("loot") ? "{LootTable:'minecraft:chests/simple_dungeon'}" :
                    "{CustomName:'Vault',lock:{items:'minecraft:stick',count:{min:2}}}";
                commands.performPrefixedCommand(source, "setblock 0 140 0 " + block + data);
                player.gameMode.useItemOn(player, world, ItemStack.EMPTY, InteractionHand.MAIN_HAND, hit);
                out.println("opened\t" + (player.containerMenu != player.inventoryMenu));
                if (player.containerMenu != player.inventoryMenu) player.closeContainer();
            }
        }
        server.getPlayerList().remove(player);
    }
}
