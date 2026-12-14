import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.List;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.server.level.ServerEntity;
import net.minecraft.network.protocol.game.*;
import net.minecraft.world.flag.*;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.entity.UpdateInterval;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.util.ProblemReporter;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;

public class CartProbe {
    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("carts");
            // The test server otherwise loads the trade experiment's extra
            // mineshaft loot pool, even on the standard movement course.
            var available = ServerPacksSource.createPackRepository(storage);
            available.reload();
            var packs = new PackRepository(sink -> available.getAvailablePacks().stream()
                .filter(pack -> pack.getId().equals("vanilla")).forEach(sink));
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            try (var out = new PrintWriter("carts.txt")) {
                record(server.overworld(), out);
            }
            server.close();
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static String name(Entity e) {
        return BuiltInRegistries.ENTITY_TYPE.getKey(e.getType()).getPath();
    }

    static void record(ServerLevel world, PrintWriter out) throws Exception {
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
        var profile = new GameProfile(UUID.randomUUID(), "Passenger");
        var player = new ServerPlayer(world.getServer(), world, profile, ClientInformation.createDefault()) {
            @Override public Vec3 getKnownMovement() { return getDeltaMovement(); }
        };
        player.connection = new ServerGamePacketListenerImpl(world.getServer(), new Connection(PacketFlow.SERVERBOUND),
                player, CommonListenerCookie.createInitial(profile, false)) {
            @Override public void send(Packet<?> packet) {}
        };
        player.setPos(8.5, 100, 4.5);
        world.addNewPlayer(player);
        player.connection.handleAcceptPlayerLoad(new net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket());
        var server = world.getServer();
        var data = server.getWorldData();
        for (long seed : new long[]{1, 2, 3, 4, 5, 42, 1234, -1188166040713153105L}) {
            var loot = summon(world, "chest_minecart",
                "4.5 100 8.5 {LootTable:'minecraft:chests/abandoned_mineshaft',LootTableSeed:" + seed + "L}");
            var inventory = (net.minecraft.world.Container)loot;
            for (int i = 0; i < inventory.getContainerSize(); i++) {
                var stack = inventory.getItem(i);
                if (!stack.isEmpty()) out.printf("loot %d %d %s %d%n",
                    seed, i, BuiltInRegistries.ITEM.getKey(stack.getItem()), stack.getCount());
            }
            loot.discard();
        }
        world.setBlock(new BlockPos(4, 99, 8), Blocks.REDSTONE_BLOCK.defaultBlockState(), 18);
        for (String permission : List.of("absent", "0b", "1b")) {
            var origin = new BlockPos(4, 101, 8);
            world.setBlock(origin, Blocks.AIR.defaultBlockState(), 18);
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
                "setblock 4 100 8 activator_rail[shape=east_west,powered=true] strict");
            String extra = permission.equals("absent") ? "" : ",allow_op_features:" + permission;
            var test = summon(world, "command_block_minecart", "4.5 100 8.5 {Command:'setblock ~ ~1 ~ stone'" + extra + "}");
            for (int tick = 1; tick <= 5; tick++) {
                if (!world.getBlockState(origin.below()).getValue(
                        net.minecraft.world.level.block.state.properties.BlockStateProperties.POWERED))
                    throw new AssertionError("activator lost power");
                world.tickNonPassenger(test);
                out.printf("command %s %d %b%n", permission, tick, world.getBlockState(origin).is(Blocks.STONE));
            }
            test.discard();
        }
        for (boolean improved : List.of(false, true)) {
            if (improved) {
                data.setDataConfiguration(data.getDataConfiguration().expandFeatures(
                    FeatureFlagSet.of(FeatureFlags.MINECART_IMPROVEMENTS)));
                // GameTestServer built its rules before the experiment was enabled.
                var rules = GameRules.class.getDeclaredField("rules");
                rules.setAccessible(true);
                var expanded = world.getGameRules().copy(world.enabledFeatures());
                rules.set(world.getGameRules(), rules.get(expanded));
            }
            if (world.enabledFeatures().contains(FeatureFlags.MINECART_IMPROVEMENTS) != improved)
                throw new AssertionError("feature flag");
            for (String shape : List.of("flat", "fast", "corner", "up", "down", "boost", "brake",
                    "rider", "impact", "wall", "chest", "furnace", "activator", "hopper", "tnt", "command")) {
                int limit = shape.equals("fast") ? 20 : 8;
                if (improved) world.getGameRules().set(GameRules.MAX_MINECART_SPEED, limit, server);
                out.printf("case %b %s %d%n", improved, shape, limit);
                for (var pos : BlockPos.betweenClosed(0, 99, 0, 15, 103, 15)) {
                    world.setBlock(pos, (pos.getY() == 99 ? Blocks.STONE : Blocks.AIR).defaultBlockState(), 2 | 16);
                }
                String track = switch (shape) {
                    case "boost" -> "powered_rail[shape=east_west,powered=true]";
                    case "brake" -> "powered_rail[shape=east_west,powered=false]";
                    case "activator", "hopper", "tnt", "command" -> "activator_rail[shape=east_west,powered=true]";
                    default -> "rail[shape=east_west]";
                };
                for (int x = 1; x <= 14; x++) {
                    String block = track;
                    int y = 100;
                    if (shape.equals("corner") && x == 6) block = "rail[shape=south_west]";
                    if (shape.equals("up") || shape.equals("down")) {
                        if (x == 6) block = "rail[shape=ascending_east]";
                        if (x > 6) {
                            world.setBlock(new BlockPos(x, 100, 8), Blocks.STONE.defaultBlockState(), 18);
                            y++;
                        }
                    }
                    if (shape.equals("wall") && x == 6) block = "stone";
                    place(world, out, x, y, 8, block);
                    if (shape.equals("corner") && x == 6) {
                        for (int z = 9; z <= 14; z++) place(world, out, 6, 100, z, "rail[shape=north_south]");
                        break;
                    }
                }
                String kind = switch (shape) {
                    case "hopper", "tnt", "chest", "furnace" -> shape + "_minecart";
                    case "command" -> "command_block_minecart";
                    default -> "minecart";
                };
                player.setPos(2.5, 100, 8.5);
                var cart = summon(world, kind, shape.equals("down") ? "7.5 101 8.5" : "4.5 100 8.5");
                var other = shape.equals("impact") ? summon(world, "minecart", "6.5 100 8.5") : null;
                if (shape.equals("rider") || shape.equals("activator")) player.startRiding(cart);
                if (shape.equals("furnace")) {
                    player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.COAL));
                    player.interactOn(cart, InteractionHand.MAIN_HAND, Vec3.ZERO);
                }
                var viewer = new Viewer(out, world);
                var type = cart.getType();
                var tracker = new ServerEntity(world, cart, UpdateInterval.periodic(type.updateInterval()), type.trackDeltas(), viewer);
                cart.setDeltaMovement(switch(shape) {
                    case "fast" -> 1.3;
                    case "down" -> -0.32;
                    case "boost" -> 0.12;
                    case "furnace", "tnt", "command" -> 0;
                    default -> 0.32;
                }, 0, 0);
                for (int tick = 1; tick <= (shape.equals("fast") ? 8 : 16); tick++) {
                    world.tickNonPassenger(cart);
                    if (other != null) world.tickNonPassenger(other);
                    var v = cart.getDeltaMovement();
                    out.printf("tick %d %s %s %s %s %s %s %s %s %s%n", tick, cart.getX(), cart.getY(),
                        cart.getZ(), v.x, v.y, v.z, cart.getYRot(), cart.getXRot(), player.isPassenger() ? player.getY() : "-");
                    if (other != null) out.printf("other %s %s%n", other.getX(), other.getDeltaMovement().x);
                    tracker.sendChanges();
                    if (tick == 1 || tick == 16) {
                        var saved = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                        cart.saveWithoutId(saved);
                        out.printf("save %s%n", saved.buildResult());
                    }
                }
                player.stopRiding();
                cart.discard();
                if (other != null) other.discard();
            }
        }
    }
    static Entity summon(ServerLevel world, String type, String pos) {
        var server = world.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "summon " + type + " " + pos);
        return world.getEntities((Entity)null, new AABB(0, 99, 0, 16, 104, 16)).stream()
            .filter(e -> name(e).equals(type)).max(java.util.Comparator.comparingInt(Entity::getId)).orElseThrow();
    }
    static void place(ServerLevel world, PrintWriter out, int x, int y, int z, String block) {
        var server = world.getServer();
        var where = x + " " + y + " " + z;
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "setblock " + where + " " + block + " strict");
        out.println("block " + where + " " + block);
    }
    record Viewer(PrintWriter out, ServerLevel world) implements ServerEntity.Synchronizer {
        public void sendToTrackingPlayers(Packet<? super ClientGamePacketListener> packet) {
            if (packet instanceof ClientboundMoveMinecartPacket move) {
                var buf = new net.minecraft.network.RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), world.registryAccess());
                ClientboundMoveMinecartPacket.STREAM_CODEC.encode(buf, move);
                out.printf("steps %s%n", io.netty.buffer.ByteBufUtil.hexDump(buf));
                buf.release();
            } else {
                out.printf("packet %s%n", packet.getClass().getSimpleName());
            }
        }
        public void sendToTrackingPlayersAndSelf(Packet<? super ClientGamePacketListener> packet) {
            sendToTrackingPlayers(packet);
        }
        public void sendToTrackingPlayersFiltered(Packet<? super ClientGamePacketListener> packet,
                java.util.function.Predicate<ServerPlayer> filter) {
            sendToTrackingPlayers(packet);
        }
    }
}
