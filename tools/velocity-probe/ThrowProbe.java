import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.List;
import net.minecraft.core.registries.Registries;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.item.enchantment.Enchantments;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.game.ClientboundEntityEventPacket;
import net.minecraft.network.protocol.game.ClientboundExplodePacket;
import net.minecraft.network.protocol.game.ClientboundLevelEventPacket;
import net.minecraft.network.protocol.game.ClientboundLevelParticlesPacket;
import net.minecraft.network.protocol.game.ClientboundSoundPacket;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.util.ProblemReporter;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.entity.DispenserBlockEntity;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;

public class ThrowProbe {
    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("flight");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            try (var out = new PrintWriter("flight.txt")) {
                record(server.overworld(), out, args.length > 0 ? args[0] : "");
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

    static void record(ServerLevel world, PrintWriter out, String scenario) throws Exception {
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
        var profile = new GameProfile(UUID.randomUUID(), "Throw");
        var player = new ServerPlayer(world.getServer(), world, profile, ClientInformation.createDefault()) {
            @Override public Vec3 getKnownMovement() { return getDeltaMovement(); }
        };
        player.connection = new ServerGamePacketListenerImpl(world.getServer(), new Connection(PacketFlow.SERVERBOUND) {
            @Override public boolean isConnected() { return scenario.equals("vehicles"); }
            @Override public void flushChannel() {}
            @Override public void send(Packet<?> packet, io.netty.channel.ChannelFutureListener listener, boolean flush) {}
        },
                player, CommonListenerCookie.createInitial(profile, false)) {
            @Override public void send(Packet<?> packet) {
                if (!scenario.equals("vehicles")) return;
                switch (packet) {
                    case net.minecraft.network.protocol.game.ClientboundAddEntityMotionPacket p -> {
                        if (player.getVehicle() != null && p.id() == player.getVehicle().getId()) out.println("driver " + p.impulse());
                    }
                    case ClientboundSoundPacket p -> out.println("sound " + p.getSound().value().location());
                    case ClientboundExplodePacket p -> out.println("burst " + p.radius() + " " +
                        BuiltInRegistries.PARTICLE_TYPE.getKey(p.explosionParticle().orElseThrow().getType()) + " " +
                        p.explosionSound().orElseThrow().value().location());
                    case ClientboundEntityEventPacket p -> out.println("event " + p.getEventId());
                    case ClientboundLevelParticlesPacket p -> out.println("particles " + p.count() + " " + BuiltInRegistries.PARTICLE_TYPE.getKey(p.particle().getType()));
                    case ClientboundLevelEventPacket p -> out.println("level " + p.getType());
                    default -> {}
                }
            }
        };
        player.setPos(8.5, 100, 4.5);
        world.addNewPlayer(player);
        player.connection.handleAcceptPlayerLoad(new net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket());
        var area = new AABB(0, 90, 0, 16, 110, 16);
        if (scenario.equals("vehicles")) {
            VehicleShots.record(world, player, area, out);
            return;
        }
        if (scenario.equals("projectiles")) {
            projectiles(world, player, area, out);
            return;
        }
        var server = world.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "summon wind_charge 8 102 8");
        var charge = world.getEntities(player, area).getFirst();
        var saved = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
        charge.saveWithoutId(saved);
        out.printf("summon %s %s%n", name(charge), saved.buildResult().getDouble("acceleration_power").orElseThrow());
        charge.discard();
        for (var item : List.of(Items.SNOWBALL, Items.EGG, Items.BLUE_EGG, Items.BROWN_EGG, Items.EXPERIENCE_BOTTLE,
                Items.ENDER_PEARL, Items.WIND_CHARGE)) {
            var key = BuiltInRegistries.ITEM.getKey(item).getPath();
            for (var mode : List.of(GameType.SURVIVAL, GameType.CREATIVE)) {
                player.setGameMode(mode);
                for (var hand : InteractionHand.values()) {
                    boolean moving = hand == InteractionHand.OFF_HAND;
                    player.setYRot(moving ? 40 : 0);
                    player.setXRot(moving ? -35 : 0);
                    player.setOnGround(mode == GameType.CREATIVE);
                    player.setDeltaMovement(moving ? new Vec3(0.3, 0.2, -0.1) : Vec3.ZERO);
                    var stack = new ItemStack(item, 3);
                    player.setItemInHand(hand, stack);
                    player.gameMode.useItem(player, world, stack, hand);
                    var e = world.getEntities(player, area).getFirst();
                    int cooldown = 0;
                    while (player.getCooldowns().isOnCooldown(stack) && cooldown < 100) {
                        player.getCooldowns().tick();
                        cooldown++;
                    }
                    var data = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                    e.saveWithoutId(data);
                    out.printf("use %s %s %s %s %d %d %s %s %s %s %s%n", key, mode, hand, name(e), stack.getCount(),
                        cooldown, data.buildResult().contains("Owner"), e.getY(), e.getDeltaMovement().x,
                        e.getDeltaMovement().y, e.getDeltaMovement().z);
                    if (mode == GameType.SURVIVAL && hand == InteractionHand.MAIN_HAND) {
                        e.setDeltaMovement(0, 0, 1.5);
                        for (int tick = 1; tick <= 4; tick++) {
                            world.tickNonPassenger(e);
                            out.printf("fly %s %d %s %s %s %s%n", key, tick, e.getY(), e.getZ(),
                                e.getDeltaMovement().y, e.getDeltaMovement().z);
                        }
                    }
                    e.discard();
                }
            }
            var pos = new BlockPos(2, 100, 2);
            var state = Blocks.DISPENSER.defaultBlockState().setValue(BlockStateProperties.FACING, Direction.SOUTH);
            world.setBlockAndUpdate(pos, state);
            var box = (DispenserBlockEntity)world.getBlockEntity(pos);
            double y = 0, z = 0, square = 0;
            int samples = 1024;
            for (int n = 0; n < samples; n++) {
                box.setItem(0, new ItemStack(item, 3));
                state.tick(world, pos, world.getRandom());
                var e = world.getEntities(player, area).getFirst();
                if (n == 0) {
                    var data = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                    e.saveWithoutId(data);
                    out.printf("dispense %s %s %d %s %s %s%n", key, name(e), box.getItem(0).getCount(), e.getY(),
                        e.getZ(), data.buildResult().contains("Owner"));
                }
                var v = e.getDeltaMovement();
                y += v.y;
                z += v.z;
                square += v.x * v.x;
                e.discard();
            }
            out.printf("spread %s %s %s %s%n", key, y / samples, z / samples, Math.sqrt(square / samples));
        }
    }

    static void projectiles(ServerLevel world, ServerPlayer player, AABB area, PrintWriter out) {
        var registry = world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT);
        player.setGameMode(GameType.SURVIVAL);
        player.setNoGravity(true);
        var wall = new BlockPos(8, 101, 13);
        world.setBlockAndUpdate(wall, Blocks.STONE.defaultBlockState());
        for (String test : List.of("piercing", "spectral", "rocket", "trident", "submerged", "loyalty1", "loyalty3",
                "dry", "riptide1", "riptide3")) {
            boolean bow = List.of("piercing", "spectral", "rocket").contains(test);
            boolean spin = test.startsWith("riptide") || test.equals("dry");
            player.getInventory().clearContent();
            player.setPos(8.5, 100, 4.5);
            player.setYRot(0);
            player.setXRot(spin ? -30 : 0);
            player.setDeltaMovement(Vec3.ZERO);
            world.setBlockAndUpdate(player.blockPosition(),
                (test.startsWith("riptide") ? Blocks.WATER : Blocks.AIR).defaultBlockState());
            player.doTick();
            var weapon = new ItemStack(bow ? Items.CROSSBOW : Items.TRIDENT);
            if (test.equals("piercing")) weapon.enchant(registry.getOrThrow(Enchantments.PIERCING), 2);
            if (test.startsWith("loyalty")) weapon.enchant(registry.getOrThrow(Enchantments.LOYALTY), test.endsWith("3") ? 3 : 1);
            if (spin) weapon.enchant(registry.getOrThrow(Enchantments.RIPTIDE), test.endsWith("3") ? 3 : 1);
            player.setItemInHand(InteractionHand.MAIN_HAND, weapon);
            if (bow) player.setItemInHand(InteractionHand.OFF_HAND, new ItemStack(switch (test) {
                case "spectral" -> Items.SPECTRAL_ARROW;
                case "rocket" -> Items.FIREWORK_ROCKET;
                default -> Items.ARROW;
            }));
            player.gameMode.useItem(player, world, weapon, InteractionHand.MAIN_HAND);
            for (int t = 0; t < (bow ? 25 : 10); t++) player.doTick();
            player.setOnGround(spin);
            if (!spin) player.setDeltaMovement(0.5, 0, 0);
            player.releaseUsingItem();
            if (bow) player.gameMode.useItem(player, world, weapon, InteractionHand.MAIN_HAND);
            if (spin) {
                for (int t = 0; t <= 21; t++) {
                    var v = player.getDeltaMovement();
                    out.printf("spin %s %d %s %s %s %s %d %s %s%n", test, t, player.getY(), v.y, v.z,
                        player.isAutoSpinAttack(), weapon.getDamageValue(), player.getPose(), player.getBoundingBox().getYsize());
                    player.doTick();
                }
                continue;
            }
            var e = world.getEntities(player, area).getFirst();
            var data = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
            e.saveWithoutId(data);
            out.printf("launch %s %s %s %s%n", test, name(e), e.getDeltaMovement().x, data.buildResult());
            var targets = new java.util.ArrayList<net.minecraft.world.entity.Mob>();
            if (test.equals("piercing")) {
                for (int z : new int[]{6, 7, 9, 11}) {
                    var target = EntityTypes.COW.create(world, EntitySpawnReason.COMMAND);
                    target.setPos(8.5, 100.5, z);
                    world.addFreshEntity(target);
                    targets.add(target);
                }
            }
            for (int z = 4; z < 13; z++) {
                world.setBlockAndUpdate(new BlockPos(8, 101, z),
                    (test.equals("submerged") ? Blocks.WATER : Blocks.AIR).defaultBlockState());
            }
            e.setDeltaMovement(0, 0, 2.5);
            for (int t = 1; t <= 30 && !e.isRemoved(); t++) {
                world.tickNonPassenger(e);
                var v = e.getDeltaMovement();
                var saved = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                e.saveWithoutId(saved);
                var nbt = saved.buildResult();
                long hits = targets.stream().filter(m -> m.getHealth() < m.getMaxHealth()).count();
                out.printf("flight %s %d %s %s %s %s %s %s %d%n", test, t, e.getY(), e.getZ(), v.y, v.z,
                    nbt.getBoolean("inGround").orElse(false), e.isRemoved(), hits);
                if (t == 5) out.printf("saved %s %s%n", test, nbt);
                if (t >= 5 && !test.startsWith("loyalty")) break;
                if (player.getBoundingBox().inflate(1, 0.5, 1).intersects(e.getBoundingBox())) e.playerTouch(player);
            }
            e.discard();
            targets.forEach(Entity::discard);
        }
        var server = world.getServer();
        String data = "{ShotAtAngle:1b,LifeTime:20,FireworksItem:{id:'minecraft:firework_rocket',count:1,"
            + "components:{'minecraft:fireworks':{flight_duration:1b,explosions:[{shape:'star',colors:[16711680]}]}}}}";
        for (String contact : List.of("wall", "cow")) {
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "summon firework_rocket 8.5 101 4.5 " + data);
            var rocket = world.getEntities(player, area).getFirst();
            rocket.setDeltaMovement(0, 0, 2.5);
            if (contact.equals("cow")) {
                var cow = EntityTypes.COW.create(world, EntitySpawnReason.COMMAND);
                cow.setPos(8.5, 100.5, 10.5);
                world.addFreshEntity(cow);
            }
            for (int tick = 1; tick <= 5 && !rocket.isRemoved(); tick++) {
                world.tickNonPassenger(rocket);
                out.printf("contact %s %d %s %s%n", contact, tick, rocket.getZ(), rocket.isRemoved());
            }
            world.getEntities(player, area).forEach(Entity::discard);
        }
    }
}
