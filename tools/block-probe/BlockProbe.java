import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.HashMap;
import java.util.List;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.util.Util;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.enchantment.Enchantments;
import net.minecraft.world.entity.ExperienceOrb;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.block.state.properties.DoubleBlockHalf;
import net.minecraft.world.level.block.state.properties.WallSide;
import net.minecraft.world.level.storage.LevelStorageSource;

/** Observes real block updates and player breaks in a disposable headless world. */
public final class BlockProbe {
    public static void main(String[] args) throws Exception {
        Path out = Path.of(args[0]);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        try (var writer = new PrintWriter(Files.newBufferedWriter(out.resolve("block_families.txt")))) {
            families(writer);
        }
        try (var storage = LevelStorageSource.createDefault(Path.of(args[1])).createAccess("blocks")) {
            try (var server = GameTestServer.create(Thread.currentThread(), storage,
                    ServerPacksSource.createVanillaTrustedRepository(), Optional.empty(), false, 1)) {
                var initServer = GameTestServer.class.getDeclaredMethod("initServer");
                initServer.setAccessible(true);
                initServer.invoke(server);
                try (var writer = new PrintWriter(Files.newBufferedWriter(out.resolve("wall_posts.txt")))) {
                    walls(server.overworld(), writer);
                }
                try (var writer = new PrintWriter(Files.newBufferedWriter(out.resolve("tall_breaks.txt")))) {
                    tall(server, writer);
                }
                try (var writer = new PrintWriter(Files.newBufferedWriter(out.resolve("encounters.txt")))) {
                    encounters(server, writer);
                }
                try (var writer = new PrintWriter(Files.newBufferedWriter(out.resolve("mining.txt")))) {
                    mining(server, writer);
                }
            }
        } finally {
            Util.shutdownExecutors();
        }
    }

    // Ordinals are local to this dump. A row starts with the block id, then
    // lists its behaviour groups from most to least specific.
    static void families(PrintWriter out) {
        var families = new HashMap<Class<?>, Integer>();
        BuiltInRegistries.BLOCK.forEach(block -> {
            out.print(BuiltInRegistries.BLOCK.getKey(block).getPath());
            for (Class<?> kind = block.getClass(); kind != Block.class; kind = kind.getSuperclass()) {
                int ordinal = families.computeIfAbsent(kind, key -> families.size());
                out.print(" " + ordinal);
            }
            out.println();
        });
    }

    static void encounters(GameTestServer server, PrintWriter out) {
        var level = server.overworld();
        var pos = level.getRespawnData().pos().atY(110);
        var log = Blocks.PALE_OAK_LOG.defaultBlockState();
        var heart = Blocks.CREAKING_HEART.defaultBlockState();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        for (String time : List.of("noon", "midnight")) {
            server.getCommands().performPrefixedCommand(source, "time set " + time);
            for (var axis : Direction.Axis.values()) {
                level.setBlockAndUpdate(pos.above(), Blocks.AIR.defaultBlockState());
                level.setBlockAndUpdate(pos.below(), log);
                level.setBlockAndUpdate(pos, heart);
                level.setBlockAndUpdate(pos.above(), log.setValue(BlockStateProperties.AXIS, axis));
                level.getBlockState(pos).tick(level, pos, level.getRandom());
                var type = net.minecraft.world.level.block.entity.BlockEntityTypes.CREAKING_HEART;
                var ticker = level.getBlockState(pos).getTicker(level, type);
                if (ticker != null) {
                    var entity = level.getBlockEntity(pos, type).orElseThrow();
                    for (int tick = 0; tick < 40; tick++) ticker.tick(level, pos, level.getBlockState(pos), entity);
                }
                out.printf("heart %s %s %d%n", time, axis, Block.getId(level.getBlockState(pos)));
                level.removeBlock(pos, false);
            }
        }
        var player = new ServerPlayer(server, level, new GameProfile(new UUID(0, 2), "Miner"), ClientInformation.createDefault());
        player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND), player,
            CommonListenerCookie.createInitial(player.getGameProfile(), false));
        server.setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
        player.setItemInHand(net.minecraft.world.InteractionHand.MAIN_HAND, new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.DIAMOND_PICKAXE));
        for (var mode : List.of(GameType.CREATIVE, GameType.SURVIVAL)) {
            player.setGameMode(mode);
            level.setBlockAndUpdate(pos, Blocks.INFESTED_STONE.defaultBlockState());
            player.gameMode.destroyBlock(pos);
            var fish = level.getEntities(player, new net.minecraft.world.phys.AABB(pos).inflate(3),
                e -> e.getType() == net.minecraft.world.entity.EntityTypes.SILVERFISH);
            out.printf("mine %s %d%n", mode.getName(), fish.size());
            fish.forEach(e -> e.discard());
        }
    }

    static void mining(GameTestServer server, PrintWriter out) {
        var level = server.overworld();
        var pos = level.getRespawnData().pos().atY(105);
        var player = new ServerPlayer(server, level, new GameProfile(new UUID(0, 3), "Digger"), ClientInformation.createDefault());
        player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND), player,
            CommonListenerCookie.createInitial(player.getGameProfile(), false));
        player.setGameMode(GameType.SURVIVAL);
        var silk = new ItemStack(Items.DIAMOND_PICKAXE);
        silk.enchant(level.registryAccess().lookupOrThrow(net.minecraft.core.registries.Registries.ENCHANTMENT)
            .getOrThrow(Enchantments.SILK_TOUCH), 1);
        var area = new net.minecraft.world.phys.AABB(pos).inflate(3);
        var source = server.createCommandSourceStack().withSuppressedOutput();
        var axe = new ItemStack(Items.DIAMOND_AXE);
        axe.enchant(level.registryAccess().lookupOrThrow(net.minecraft.core.registries.Registries.ENCHANTMENT)
            .getOrThrow(Enchantments.SILK_TOUCH), 1);
        player.setItemInHand(net.minecraft.world.InteractionHand.MAIN_HAND, axe);
        for (var hive : List.of(Blocks.BEEHIVE, Blocks.BEE_NEST)) {
            var name = BuiltInRegistries.BLOCK.getKey(hive);
            for (int honey : List.of(0, 5)) for (boolean occupied : List.of(false, true)) {
                var bees = occupied ? "{bees:[{entity_data:{id:'minecraft:bee'},ticks_in_hive:1,min_ticks_in_hive:600}]}" : "";
                server.getCommands().performPrefixedCommand(source, "setblock " + pos.getX() + " " + pos.getY() + " " + pos.getZ()
                    + " " + name + "[honey_level=" + honey + "]" + bees);
                if (!player.gameMode.destroyBlock(pos)) throw new IllegalStateException(name.toString());
                var drop = level.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, area).getFirst();
                out.printf("hive %s %d %b %b%n", name, honey, occupied,
                    ItemStack.isSameItemSameComponents(drop.getItem(), new ItemStack(hive)));
                drop.discard();
            }
        }
        for (var block : BuiltInRegistries.BLOCK) {
            var state = block.defaultBlockState();
            var shears = new ItemStack(Items.SHEARS);
            shears.mineBlock(level, state, pos, player);
            out.printf("wear %s %d%n", BuiltInRegistries.BLOCK.getKey(block), shears.getDamageValue());
            var name = BuiltInRegistries.BLOCK.getKey(block).getPath();
            if (!(name.endsWith("_ore") || name.startsWith("sculk") || block == Blocks.CALIBRATED_SCULK_SENSOR || block == Blocks.SPAWNER)) continue;
            for (var tool : List.of(new ItemStack(Items.DIAMOND_PICKAXE), silk)) {
                boolean drops = false;
                for (int i = 0; i < 64 && !drops; i++) {
                    state.spawnAfterBreak(level, pos, tool, true, player);
                    var orbs = level.getEntitiesOfClass(ExperienceOrb.class, area);
                    drops = !orbs.isEmpty();
                    orbs.forEach(orb -> orb.discard());
                }
                out.printf("xp %s %b %b%n", BuiltInRegistries.BLOCK.getKey(block), tool == silk, drops);
            }
        }
    }

    static void walls(ServerLevel level, PrintWriter out) {
        var pos = level.getRespawnData().pos().atY(96);
        var overhead = pos.above();
        var sides = List.of(
            BlockStateProperties.NORTH_WALL, BlockStateProperties.EAST_WALL,
            BlockStateProperties.SOUTH_WALL, BlockStateProperties.WEST_WALL
        );
        for (Block block : List.of(Blocks.AIR, Blocks.STONE, Blocks.FLOWER_POT, Blocks.OAK_PRESSURE_PLATE,
                Blocks.COBBLESTONE_WALL, Blocks.OAK_STAIRS, Blocks.STONE_SLAB, Blocks.OAK_FENCE)) {
            for (var above : block.getStateDefinition().getPossibleStates()) {
                level.setBlock(overhead, above, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                for (int mask = 0; mask < 16; mask++) {
                    var initial = Blocks.COBBLESTONE_WALL.defaultBlockState();
                    for (int i = 0; i < sides.size(); i++) {
                        initial = initial.setValue(sides.get(i), (mask & (1 << i)) == 0 ? WallSide.NONE : WallSide.LOW);
                    }
                    var updated = initial.updateShape(level, level, pos, Direction.UP, overhead, above, level.getRandom());
                    out.printf("%d %d %b%n", Block.getId(initial), Block.getId(above),
                        updated.getValue(BlockStateProperties.UP));
                }
            }
        }
    }

    static void tall(GameTestServer server, PrintWriter out) {
        var level = server.overworld();
        var profile = new GameProfile(new UUID(0, 1), "BlockProbe");
        var player = new ServerPlayer(server, level, profile, ClientInformation.createDefault());
        var connection = new Connection(PacketFlow.SERVERBOUND);
        player.connection = new ServerGamePacketListenerImpl(server, connection, player,
            CommonListenerCookie.createInitial(profile, false));
        var half = BlockStateProperties.DOUBLE_BLOCK_HALF;
        var base = level.getRespawnData().pos().atY(96).offset(4, 0, 4);
        for (var mode : List.of(GameType.CREATIVE, GameType.SURVIVAL)) {
            player.setGameMode(mode);
            for (Block block : List.of(Blocks.OAK_DOOR, Blocks.LILAC)) {
                var lower = block.defaultBlockState().setValue(half, DoubleBlockHalf.LOWER);
                var upper = lower.setValue(half, DoubleBlockHalf.UPPER);
                for (boolean hitsTop : List.of(false, true)) {
                    var top = base.above();
                    level.setBlock(base.below(), Blocks.DIRT.defaultBlockState(), Block.UPDATE_ALL);
                    level.setBlock(base, lower, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                    level.setBlock(top, upper, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                    var hit = hitsTop ? top : base;
                    block.playerWillDestroy(level, hit, hitsTop ? upper : lower, player);
                    var afterHook = level.getBlockState(base);
                    level.setBlock(base, lower, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                    level.setBlock(top, upper, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
                    if (!player.gameMode.destroyBlock(hit)) {
                        throw new IllegalStateException("Vanilla rejected a break");
                    }
                    out.printf("%s %d %d %b %d %d %d%n", mode.getName(), Block.getId(lower),
                        Block.getId(upper), hitsTop, Block.getId(afterHook),
                        Block.getId(level.getBlockState(base)), Block.getId(level.getBlockState(top)));
                }
            }
        }
    }
}
