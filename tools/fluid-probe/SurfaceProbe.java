import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.List;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.commands.arguments.blocks.BlockStateParser;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.tags.FluidTags;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.phys.Vec3;

/** Holds entities at chosen heights around a fluid's surface and records what they feel. */
public final class SurfaceProbe {
    static final int Y = 100;
    static final double[] OFFSETS = {0.05, 0.2, 0.5, 0.8, 0.88, 0.8888, 0.8889, 0.89, 0.95, 0.999, 1.05};
    static final List<String> FLUIDS = List.of("water", "water[level=3]", "water[level=7]", "water[level=8]",
        "oak_slab[type=bottom,waterlogged=true]", "lava", "lava[level=4]", "lava[level=8]");
    static final List<String> COVERS = List.of("air", "water", "water[level=7]", "water[level=8]",
        "oak_slab[type=top,waterlogged=true]", "lava", "ice", "stone", "lily_pad", "kelp");
    static ServerLevel world;
    static PrintWriter out;

    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("surface");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            world = server.overworld();
            world.getGameRules().set(GameRules.NATURAL_HEALTH_REGENERATION, false, server);
            prepare(world);
            try (var file = new PrintWriter("surface.txt")) {
                out = file;
                record();
                if (file.checkError()) throw new IllegalStateException("Writing surface.txt");
            }
            server.close();
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static void prepare(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.setChunkForced(0, 0, true);
        world.getChunk(0, 0);
        var runTasks = GameTestServer.class.getDeclaredMethod("waitUntilNextTick");
        runTasks.setAccessible(true);
        // A forced chunk can accept fluid ticks before the server will run them.
        // Finish loading its entities before stepping the level on its own.
        var poll = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        var ticks = net.minecraft.server.MinecraftServer.class.getDeclaredField("tickCount");
        ticks.setAccessible(true);
        long deadline = System.nanoTime() + 60_000_000_000L;
        while (!world.isPositionTickingWithEntitiesLoaded(0)) {
            runTasks.invoke(server);
            ticks.setInt(server, ticks.getInt(server) + 1);
            for (int task = 0; task < 256 && (boolean) poll.invoke(server); task++) {}
            for (int task = 0; task < 256 && world.getChunkSource().pollTask(); task++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Forced chunk did not become ready");
            Thread.sleep(1);
        }
    }

    static BlockState state(String name) throws Exception {
        return BlockStateParser.parseForBlock(BuiltInRegistries.BLOCK, name, false).blockState();
    }

    /** Three blocks of the plain fluid, the block under test, its cover, then air. */
    static void fill(String fluid, String cover) throws Exception {
        var plain = (fluid.startsWith("lava") ? Blocks.LAVA : Blocks.WATER).defaultBlockState();
        for (var pos : BlockPos.betweenClosed(4, Y - 4, 4, 12, Y + 4, 12)) {
            int y = pos.getY() - Y;
            var block = y == -4 ? Blocks.STONE.defaultBlockState() : y < 0 ? plain
                : y == 0 ? state(fluid) : y == 1 ? state(cover) : Blocks.AIR.defaultBlockState();
            world.setBlock(pos, block, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
        }
    }

    static ServerPlayer player() {
        var profile = new GameProfile(UUID.randomUUID(), "Surface");
        var player = new ServerPlayer(world.getServer(), world, profile, ClientInformation.createDefault());
        player.connection = new ServerGamePacketListenerImpl(world.getServer(), new Connection(PacketFlow.SERVERBOUND),
                player, CommonListenerCookie.createInitial(profile, false)) {
            @Override public void send(Packet<?> packet) {}
        };
        player.setPos(8.5, 120, 8.5);
        world.addNewPlayer(player);
        player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        player.setGameMode(GameType.SURVIVAL);
        player.setNoGravity(true);
        // New arrivals are protected for a few seconds.
        for (int t = 0; t < 100; t++) player.tick();
        return player;
    }

    static Mob mob(net.minecraft.world.entity.EntityType<? extends Mob> type) {
        var mob = type.create(world, EntitySpawnReason.COMMAND);
        mob.setNoGravity(true);
        mob.setNoAi(true);
        return mob;
    }

    static void hold(Entity e, double y) {
        e.setPos(8.5, y, 8.5);
        e.setOldPosAndRot();
        e.setDeltaMovement(Vec3.ZERO);
        if (e instanceof ServerPlayer p) p.doTick();
        else world.tickNonPassenger(e);
    }

    static void record() throws Exception {
        var player = player();
        var pig = mob(EntityTypes.PIG);
        var zombie = mob(EntityTypes.ZOMBIE);
        for (var names : List.of(FLUIDS, COVERS)) for (var name : names)
            out.printf("state %s %d%n", name, Block.getId(state(name)));
        for (var fluid : FLUIDS) for (var cover : COVERS) {
            fill(fluid, cover);
            var at = new BlockPos(8, Y, 8);
            String where = fluid + " " + cover;
            out.printf("height %s %s%n", where, world.getFluidState(at).getHeight(world, at));
            for (double off : OFFSETS) {
                // Eyes at the offset. A low cover changes the pose, so let that settle first.
                player.setSprinting(false);
                hold(player, 120);
                hold(player, 120);
                for (LivingEntity e : List.of(player, pig)) {
                    e.setHealth(e.getMaxHealth());
                    e.clearFire();
                    for (int t = 0; t < 4; t++) {
                        e.setAirSupply(200);
                        hold(e, Y + off - e.getEyeHeight());
                    }
                    out.printf("eye %s %s %s %d %b %b", e == player ? "player" : "pig", where, off, e.getAirSupply(),
                        e.isEyeInFluid(FluidTags.WATER), e.isEyeInFluid(FluidTags.LAVA));
                    if (e == player) out.printf(" %s", player.getDestroySpeed(Blocks.STONE.defaultBlockState()));
                    out.println();
                }
                // Feet at the offset.
                for (LivingEntity e : List.of(player, pig, zombie)) {
                    e.setHealth(e.getMaxHealth());
                    e.clearFire();
                    hold(e, Y + off);
                    out.printf("feet %s %s %s %b %b%n", BuiltInRegistries.ENTITY_TYPE.getKey(e.getType()).getPath(),
                        where, off, e.isInWater(), e.isInLava());
                }
                // A sprinting swimmer starts with the eyes under and carries on with the feet under.
                if (fluid.startsWith("lava")) continue;
                player.setHealth(20);
                for (boolean eyes : new boolean[]{true, false}) {
                    player.setSprinting(false);
                    hold(player, 120);
                    hold(player, 120);
                    if (!eyes) {
                        player.setSprinting(true);
                        hold(player, Y - 3);
                        hold(player, Y - 3);
                    }
                    out.printf("swim %s %s %s", eyes ? "eye" : "feet", where, off);
                    for (int t = 0; t < 3; t++) {
                        player.setSprinting(true);
                        hold(player, Y + off - (eyes ? player.getEyeHeight() : 0));
                        out.printf(" %b:%s", player.isSwimming(), player.getPose());
                    }
                    out.println();
                }
                player.setSprinting(false);
            }
        }
        drown(player);
        ceilings();
        player.setPos(8.5, 140, 8.5);
        for (var fluid : List.of("water", "water[level=3]", "oak_slab[type=bottom,waterlogged=true]", "lava"))
                for (var cover : List.of("air", fluid.equals("lava") ? "lava" : "water")) {
            fill(fluid, cover);
            for (double off : new double[]{-1.05, 0.05, 0.6, 0.86, 0.95})
                drift(fluid + " " + cover, off, "item", "experience_orb", "arrow", "trident", "snowball", "minecart", "oak_boat");
        }
        fill("water", "ice");
        for (double off : new double[]{-1.05, 0.05, 0.6, 0.86, 0.95}) drift("water ice", off, "oak_boat");
    }

    /** Which blocks close the gap above the surface for a pair of eyes. Only the block overhead changes. */
    static void ceilings() throws Exception {
        var cod = mob(EntityTypes.COD);
        var above = new BlockPos(8, Y + 1, 8);
        for (var fluid : List.of("water", "water[level=1]", "water[level=8]", "lava")) {
            fill(fluid, "air");
            var tag = fluid.startsWith("lava") ? FluidTags.LAVA : FluidTags.WATER;
            for (var cover : fluid.equals("water") ? Block.BLOCK_STATE_REGISTRY : List.of(state("ice"), state("air"))) {
                world.setBlock(above, cover, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                hold(cod, Y + 0.95 - cod.getEyeHeight());
                if (cod.isEyeInFluid(tag)) out.printf("ceiling %s %d%n", fluid, Block.getId(cover));
            }
        }
        // Stone all round the gap but not over it.
        fill("water", "stone");
        world.setBlock(above, Blocks.AIR.defaultBlockState(), Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
        hold(cod, Y + 0.95 - cod.getEyeHeight());
        out.printf("open %b%n", cod.isEyeInFluid(FluidTags.WATER));
    }

    static void drown(ServerPlayer player) throws Exception {
        for (var cover : COVERS) for (double off : new double[]{0.85, 0.95}) {
            fill("water", cover);
            for (LivingEntity e : List.of(player, mob(EntityTypes.PIG))) {
                hold(e, 120);
                hold(e, 120);
                e.clearFire();
                e.setHealth(e.getMaxHealth());
                e.setInvulnerableTime(0);
                e.setAirSupply(5);
                out.printf("drown %s %s %s", e == player ? "player" : "pig", cover, off);
                for (int t = 0; t < 50; t++) {
                    hold(e, Y + off - e.getEyeHeight());
                    if (t % 5 == 4) out.printf(" %d:%s", e.getAirSupply(), e.getHealth());
                }
                out.println();
            }
        }
    }

    /** Free movement from rest. A tick held in place first lets the entity notice the fluid. */
    static void drift(String where, double off, String... kinds) throws Exception {
        for (var kind : kinds) {
            var type = BuiltInRegistries.ENTITY_TYPE.getValue(net.minecraft.resources.Identifier.parse(kind));
            var e = kind.equals("item")
                ? new ItemEntity(world, 0, 0, 0, new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.STONE))
                : type.create(world, EntitySpawnReason.COMMAND);
            boolean shot = List.of("arrow", "trident", "snowball").contains(kind);
            hold(e, Y + off);
            e.setPos(8.5, Y + off, 8.5);
            e.setOldPosAndRot();
            e.setDeltaMovement(shot ? new Vec3(0, 0, 0.2) : Vec3.ZERO);
            e.getRandom().setSeed(7);
            for (int t = 1; t <= 20 && !e.isRemoved(); t++) {
                world.tickNonPassenger(e);
                var v = e.getDeltaMovement();
                out.printf("drift %s %s %s %d %s %s %s %s %b%n", kind, where, off, t, e.getY() - Y, e.getZ() - 8.5,
                    v.y, v.z, e.isOnFire());
            }
            e.discard();
        }
    }
}
