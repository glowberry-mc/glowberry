import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.List;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.component.DataComponents;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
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
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.util.RandomSource;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.ExperienceOrb;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.entity.projectile.FishingHook;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.enchantment.EnchantmentHelper;
import net.minecraft.world.item.enchantment.Enchantments;
import net.minecraft.world.level.biome.Biomes;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.loot.BuiltInLootTables;
import net.minecraft.world.level.storage.loot.LootParams;
import net.minecraft.world.level.storage.loot.parameters.LootContextParamSets;
import net.minecraft.world.level.storage.loot.parameters.LootContextParams;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;

public class FishingProbe {
    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("fishing");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            try (var out = new PrintWriter("fishing.txt")) {
                record(server.overworld(), out);
            }
            server.close();
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static void record(ServerLevel world, PrintWriter out) throws Exception {
        world.getGameRules().set(net.minecraft.world.level.gamerules.GameRules.SPAWN_MOBS, false, world.getServer());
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
        var profile = new GameProfile(UUID.randomUUID(), "Angler");
        var player = new ServerPlayer(world.getServer(), world, profile, ClientInformation.createDefault());
        player.connection = new ServerGamePacketListenerImpl(world.getServer(), new Connection(PacketFlow.SERVERBOUND),
                player, CommonListenerCookie.createInitial(profile, false)) {
            @Override public void send(Packet<?> packet) {}
        };
        player.setPos(8.5, 100, 4.5);
        world.addNewPlayer(player);
        player.connection.handleAcceptPlayerLoad(new net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket());
        var area = new AABB(0, 90, 0, 16, 110, 16);
        world.setRainLevel(0);
        var rod = new ItemStack(Items.FISHING_ROD);
        player.setItemInHand(InteractionHand.MAIN_HAND, rod);
        player.setXRot(22);
        player.setYRot(0);
        var biomes = world.registryAccess().lookupOrThrow(Registries.BIOME);
        var plains = biomes.getOrThrow(Biomes.PLAINS);
        var jungle = biomes.getOrThrow(Biomes.JUNGLE);
        world.getChunk(0, 0).fillBiomes((x, y, z) -> plains);
        // Sample the launch cone before pinning motion for the flight comparisons.
        for (int pitch : new int[]{0, 22, 60, 89}) {
            player.setXRot(pitch);
            Vec3 sum = Vec3.ZERO;
            for (int n = 0; n < 512; n++) {
                var trial = cast(world, player, rod);
                sum = sum.add(trial.getDeltaMovement());
                trial.discard();
            }
            out.printf("aim %d %s %s%n", pitch, sum.y / 512, sum.z / 512);
        }
        player.setXRot(22);
        for (String shape : List.of("open", "rain", "shallow", "grounded", "wall", "lily", "flow", "weeds", "lure")) {
            for (var pos : BlockPos.betweenClosed(0, 98, 0, 15, 103, 15)) {
                world.setBlock(pos, (pos.getY() <= 99 ? Blocks.WATER : Blocks.AIR).defaultBlockState(), 2);
            }
            switch (shape) {
                case "rain" -> world.setRainLevel(1);
                case "shallow", "grounded" -> world.setBlock(new BlockPos(8, 98, 9), Blocks.STONE.defaultBlockState(), 2);
                case "wall" -> world.setBlock(new BlockPos(10, 101, 10), Blocks.STONE.defaultBlockState(), 2);
                case "lily" -> world.setBlock(new BlockPos(9, 100, 10), Blocks.LILY_PAD.defaultBlockState(), 2);
                case "flow" -> {
                    // Ripples cross the current, but the hook itself stays in still water.
                    var flow = Blocks.WATER.defaultBlockState().setValue(net.minecraft.world.level.block.LiquidBlock.LEVEL, 2);
                    for (var pos : BlockPos.betweenClosed(10, 99, 0, 15, 99, 15)) world.setBlock(pos, flow, 2);
                }
                case "weeds" -> world.setBlock(new BlockPos(6, 99, 11), Blocks.SEAGRASS.defaultBlockState(), 2);
                case "lure" -> rod.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT)
                    .getOrThrow(Enchantments.LURE), 3);
            }
            var hook = cast(world, player, rod);
            var surface = new BlockPos(8, 100, 9);
            if (world.isRainingAt(surface) != shape.equals("rain")) throw new AssertionError("weather");
            out.printf("cast %s %s %s %s%n", shape, hook.getX(), hook.getY(), hook.getZ());
            hook.setDeltaMovement(0, -0.4, 1);
            // Tick only the hook. Keep both its own random and the seed
            // shared with the client independent of server start-up time.
            hook.setUUID(new UUID(0, world.getGameTime() ^ 42));
            hook.getRandom().setSeed(42);
            boolean previous = false;
            int bites = 0;
            for (int tick = 1; tick <= 2400; tick++) {
                world.tickNonPassenger(hook);
                var changes = hook.getEntityData().getNonDefaultValues();
                boolean bite = changes != null && changes.stream().anyMatch(e -> e.id() == 9 && e.value().equals(true));
                var v = hook.getDeltaMovement();
                out.printf("tick %s %d %s %s %s %s %s %s %s %s %s%n", shape, tick, hook.getX(), hook.getY(),
                    hook.getZ(), v.x, v.y, v.z, hook.isOpenWaterFishing(), bite, hook.onGround());
                if (bite && !previous) bites++;
                previous = bite;
                if (shape.equals("grounded") && !hook.onGround()) continue;
                if (bite && bites == (shape.equals("lure") ? 2 : 1)) break;
            }
            if (bites != (shape.equals("lure") ? 2 : 1)) throw new AssertionError("no catch");
            if (shape.equals("grounded") && !(previous && hook.onGround())) throw new AssertionError("missed bottom");
            if (shape.equals("open") || shape.equals("shallow")) {
                loot(world, hook, rod, out);
                world.getChunk(0, 0).fillBiomes((x, y, z) -> jungle);
                loot(world, hook, rod, out);
                world.getChunk(0, 0).fillBiomes((x, y, z) -> plains);
            }
            int cost = hook.retrieve(rod);
            var drop = world.getEntitiesOfClass(ItemEntity.class, area).getFirst();
            var xp = world.getEntitiesOfClass(ExperienceOrb.class, area).getFirst();
            var v = drop.getDeltaMovement();
            out.printf("reel %d %s %s %s %d %s %s %s%n", cost, v.x, v.y, v.z, xp.getValue(),
                xp.getX(), xp.getY(), xp.getZ());
            drop.discard();
            xp.discard();
            world.setRainLevel(0);
        }
        for (String target : List.of("item", "pig")) {
            var server = world.getServer();
            if (target.equals("item")) {
                // Just inside the hook's expanding reach on the third tick.
                world.addFreshEntity(new ItemEntity(world, 8.66, 101, 7.5, new ItemStack(Items.STICK), 0, 0, 0));
            } else {
                server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "summon pig 8.5 101 7.5 {NoAI:1b}");
            }
            var e = world.getEntities(player, area).getFirst();
            var hook = cast(world, player, rod);
            hook.setDeltaMovement(0, -0.1, 1);
            for (int t = 1; t <= 7; t++) {
                world.tickNonPassenger(hook);
                out.printf("pull %s %d %s %s %s %s%n", target, t, hook.getX(), hook.getY(), hook.getZ(),
                    hook.getHookedIn() == e);
            }
            int cost = hook.retrieve(rod);
            var v = e.getDeltaMovement();
            out.printf("target %s %d %s %s %s%n", target, cost, v.x, v.y, v.z);
            e.discard();
        }
        for (double distance : new double[]{31.99, 32, 32.01, 40, 64}) {
            var hook = cast(world, player, rod);
            hook.setPos(player.getX() + distance, player.getY(), player.getZ());
            world.tickNonPassenger(hook);
            out.printf("distance %s %s%n", distance, hook.isRemoved());
            hook.discard();
        }
        for (int ticks : new int[]{1, 7, 20}) {
            var hook = cast(world, player, rod);
            world.setBlock(new BlockPos(8, 99, 4), Blocks.STONE.defaultBlockState(), 2);
            hook.setDeltaMovement(0, -0.4, 0);
            for (int t = 0; t < ticks; t++) world.tickNonPassenger(hook);
            out.printf("dry %d %d%n", ticks, hook.retrieve(rod));
        }
        // Pin the flight so even a glancing blow repeats.
        for (var pos : BlockPos.betweenClosed(6, 100, 8, 12, 105, 8))
            world.setBlock(pos, Blocks.STONE.defaultBlockState(), 2);
        for (var pos : BlockPos.betweenClosed(6, 99, 4, 12, 99, 7))
            world.setBlock(pos, Blocks.STONE.defaultBlockState(), 2);
        for (double gap : new double[]{0.0, 0.125, 0.25, 0.6, 1.1}) {
            var trial = cast(world, player, rod);
            trial.setPos(8.5, 102, 8 - gap);
            trial.setDeltaMovement(0.2, -0.15, 1);
            for (int tick = 1; tick <= 16; tick++) {
                world.tickNonPassenger(trial);
                var v = trial.getDeltaMovement();
                out.printf("impact %s %d %s %s %s %s %s %s %s%n", gap, tick,
                    trial.getX(), trial.getY(), trial.getZ(), v.x, v.y, v.z, trial.onGround());
            }
            trial.discard();
        }
        // Without a downward push a resting hook loses contact every other tick.
        world.setBlock(new BlockPos(11, 99, 6), Blocks.STONE.defaultBlockState(), 2);
        var hook = cast(world, player, rod);
        hook.setPos(11.5, 100, 6.5);
        int age = 0;
        while (!hook.isRemoved() && age < 1300) {
            hook.setDeltaMovement(0, -0.1, 0);
            world.tickNonPassenger(hook);
            age++;
        }
        if (!hook.isRemoved()) throw new AssertionError("grounded hook did not expire");
        out.printf("expire %d%n", age);
    }

    static FishingHook cast(ServerLevel world, ServerPlayer player, ItemStack rod) {
        player.gameMode.useItem(player, world, rod, InteractionHand.MAIN_HAND);
        return player.fishing;
    }

    static void loot(ServerLevel world, FishingHook hook, ItemStack rod, PrintWriter out) {
        var table = world.getServer().reloadableRegistries().getLootTable(BuiltInLootTables.FISHING);
        var biome = world.getBiome(hook.blockPosition()).getRegisteredName();
        for (float luck : new float[]{0, 4, -2}) {
            var params = new LootParams.Builder(world)
                .withParameter(LootContextParams.ORIGIN, hook.position())
                .withParameter(LootContextParams.TOOL, rod)
                .withParameter(LootContextParams.THIS_ENTITY, hook)
                .withLuck(luck).create(LootContextParamSets.FISHING);
            for (int seed = 1; seed <= 2048; seed++) {
                var stack = table.getRandomItems(params, RandomSource.create(seed)).getFirst();
                var enchantments = EnchantmentHelper.getEnchantmentsForCrafting(stack).entrySet().stream()
                    .map(e -> e.getKey().getRegisteredName() + "=" + e.getIntValue()).sorted().toList();
                var contents = stack.get(DataComponents.POTION_CONTENTS);
                String potion = contents == null ? "-" : contents.potion().orElseThrow().getRegisteredName();
                out.printf("loot %s %s %d %s %d %d %s %s %s%n", hook.isOpenWaterFishing(), luck, seed,
                    BuiltInRegistries.ITEM.getKey(stack.getItem()), stack.getCount(), stack.getDamageValue(),
                    biome, potion, String.join(",", enchantments));
            }
        }
    }
}
