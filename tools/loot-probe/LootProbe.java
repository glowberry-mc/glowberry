import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.world.item.enchantment.Enchantments;
import net.minecraft.world.InteractionHand;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.resources.Identifier;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.loot.LootParams;
import net.minecraft.world.level.storage.loot.parameters.LootContextParamSets;
import static net.minecraft.world.level.storage.loot.parameters.LootContextParams.*;

public final class LootProbe {
    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("loot");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var init = GameTestServer.class.getDeclaredMethod("initServer");
            init.setAccessible(true);
            init.invoke(server);
            try (var out = new PrintWriter("vanilla.tsv")) {
                record(server.overworld(), out);
            }
            server.close();
        } catch (Throwable error) {
            error.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static void record(ServerLevel world, PrintWriter out) throws Exception {
        var server = world.getServer();
        var tables = server.reloadableRegistries().lookup().lookupOrThrow(Registries.LOOT_TABLE);
        var keys = new net.minecraft.util.context.ContextKeySet.Builder();
        LootContextParamSets.ALL_PARAMS.allowed().forEach(keys::optional);
        var context = keys.build();
        var player = new ServerPlayer(server, world, new GameProfile(new UUID(0, 1), "tester"), ClientInformation.createDefault());
        var sheep = EntityTypes.SHEEP.create(world, EntitySpawnReason.COMMAND);
        var zombie = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
        var enchantments = world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT);
        var fortune = new ItemStack(Items.DIAMOND_PICKAXE);
        fortune.enchant(enchantments.getOrThrow(Enchantments.FORTUNE), 3);
        var silk = new ItemStack(Items.DIAMOND_PICKAXE);
        silk.enchant(enchantments.getOrThrow(Enchantments.SILK_TOUCH), 1);
        var sword = new ItemStack(Items.DIAMOND_SWORD);
        sword.enchant(enchantments.getOrThrow(Enchantments.LOOTING), 3);
        var buffer = new net.minecraft.network.RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), world.registryAccess());
        var chestPos = new BlockPos(0, 140, 0);
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(),
            "setblock 0 140 0 chest{CustomName:'Loot'}");
        var named = (net.minecraft.world.level.block.entity.ChestBlockEntity) world.getBlockEntity(chestPos);
        for (var entry : tables.listElements().toList()) {
            var id = entry.key().identifier();
            String path = id.getPath();
            // The game test server enables experimental packs, including trade rebalance.
            // Decode the base resource from the bundled server for each root roll.
            var ops = server.reloadableRegistries().lookup().createSerializationContext(com.mojang.serialization.JsonOps.INSTANCE);
            net.minecraft.world.level.storage.loot.LootTable table;
            try (var reader = new java.io.InputStreamReader(
                    LootProbe.class.getResourceAsStream("/data/minecraft/loot_table/" + path + ".json"),
                    java.nio.charset.StandardCharsets.UTF_8)) {
                table = net.minecraft.world.level.storage.loot.LootTable.DIRECT_CODEC.parse(ops,
                    com.google.gson.JsonParser.parseReader(reader)).getOrThrow();
            }
            var state = BuiltInRegistries.BLOCK.getValue(Identifier.withDefaultNamespace(path.startsWith("blocks/") ? path.substring(7) : "air")).defaultBlockState();
            var entity = path.startsWith("charged_creeper/") ? zombie : sheep;
            for (int trial = 0; trial < 4; trial++) {
                player.setItemInHand(InteractionHand.MAIN_HAND, trial == 2 ? sword : ItemStack.EMPTY);
                var tool = switch (trial) {
                    case 1 -> new ItemStack(Items.SHEARS);
                    case 2 -> fortune;
                    case 3 -> silk;
                    default -> ItemStack.EMPTY;
                };
                if (trial == 3 && path.equals("blocks/beehive"))
                    state = state.setValue(net.minecraft.world.level.block.state.properties.BlockStateProperties.LEVEL_HONEY, 4);
                var params = new LootParams.Builder(world).withParameter(ORIGIN, new net.minecraft.world.phys.Vec3(0.5, 140.5, 0.5))
                    .withParameter(THIS_ENTITY, entity).withParameter(BLOCK_STATE, state)
                    .withParameter(TOOL, tool);
                if (path.equals("blocks/chest")) params.withParameter(BLOCK_ENTITY, named);
                if (trial == 1) params.withParameter(EXPLOSION_RADIUS, 3f);
                if (trial == 1 || trial == 2) {
                    params.withLuck(2)
                        .withParameter(LAST_DAMAGE_PLAYER, player).withParameter(ATTACKING_ENTITY, player)
                        .withParameter(DIRECT_ATTACKING_ENTITY, player)
                        .withParameter(DAMAGE_SOURCE, player.damageSources().playerAttack(player));
                }
                var stacks = trial == 3
                    ? table.getRandomItems(params.create(context), new net.minecraft.world.RandomSequence(42L, id).random())
                    : table.getRandomItems(params.create(context), 42L + trial);
                out.printf("%s\t%d\t%d", id, trial, Block.getId(state));
                for (var stack : stacks) {
                    if (stack.isEmpty()) continue;
                    buffer.clear();
                    ItemStack.OPTIONAL_STREAM_CODEC.encode(buffer, stack);
                    out.printf("\t%s=%d:%s", BuiltInRegistries.ITEM.getKey(stack.getItem()), stack.getCount(),
                        io.netty.buffer.ByteBufUtil.hexDump(buffer));
                }
                out.println();
            }
        }
        try (var commands = new PrintWriter("commands.tsv")) {
            var source = server.createCommandSourceStack().withSuppressedOutput();
            var dispatcher = server.getCommands();
            dispatcher.performPrefixedCommand(source, "setblock 0 140 0 chest");
            dispatcher.performPrefixedCommand(source, "setblock 1 140 0 diamond_ore");
            dispatcher.performPrefixedCommand(source,
                "setblock 2 140 0 decorated_pot[cracked=true]{sherds:{back:{id:'minecraft:angler_pottery_sherd'},front:{id:'minecraft:archer_pottery_sherd'}}}");
            var pos = new BlockPos(0, 140, 0);
            var chest = (net.minecraft.world.Container) world.getBlockEntity(pos);
            for (String command : java.util.List.of(
                    "loot insert 0 140 0 mine 1 140 0 diamond_pickaxe",
                    "loot replace block 0 140 0 container.1 loot charged_creeper/zombie",
                    "loot replace block 0 140 0 container.2 fish charged_creeper/skeleton 1 140 0 fishing_rod",
                    "loot replace block 0 140 0 container.0 mine 2 140 0 diamond_pickaxe")) {
                dispatcher.performPrefixedCommand(source, command);
                commands.print(command);
                for (int slot = 0; slot < 4; slot++) {
                    var stack = chest.getItem(slot);
                    commands.printf("\t%s=%d", BuiltInRegistries.ITEM.getKey(stack.getItem()), stack.getCount());
                }
                commands.println();
            }
        }
    }
}
