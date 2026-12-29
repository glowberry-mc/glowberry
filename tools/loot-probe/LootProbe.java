import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.UUID;
import java.util.function.Consumer;
import net.minecraft.SharedConstants;
import net.minecraft.commands.CommandSource;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.nbt.NbtOps;
import net.minecraft.network.chat.Component;
import net.minecraft.network.chat.ComponentSerialization;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.item.DyeColor;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.enchantment.Enchantments;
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
            if (args.length == 1 && args[0].equals("trade-rebalance")) {
                rebalance(server.overworld());
                server.close();
                System.exit(0);
            }
            try (var out = new PrintWriter("vanilla.tsv")) {
                record(server.overworld(), out);
            }
            try (var out = new PrintWriter("extra.tsv")) {
                Entities.record(server.overworld(), out);
            }
            commands(server);
            server.close();
        } catch (Throwable error) {
            error.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static net.minecraft.world.level.storage.loot.LootTable base(GameTestServer server, String path) throws Exception {
        // The game test server enables experimental packs, including trade rebalance.
        // Decode the base resource from the bundled server for each root roll.
        var ops = server.reloadableRegistries().lookup().createSerializationContext(com.mojang.serialization.JsonOps.INSTANCE);
        try (var reader = new java.io.InputStreamReader(
                LootProbe.class.getResourceAsStream("/data/minecraft/loot_table/" + path + ".json"),
                java.nio.charset.StandardCharsets.UTF_8)) {
            return net.minecraft.world.level.storage.loot.LootTable.DIRECT_CODEC.parse(ops,
                com.google.gson.JsonParser.parseReader(reader)).getOrThrow();
        }
    }

    static void rebalance(ServerLevel world) throws Exception {
        var tables = world.getServer().reloadableRegistries().lookup().lookupOrThrow(Registries.LOOT_TABLE);
        var params = new LootParams.Builder(world).withParameter(ORIGIN, net.minecraft.world.phys.Vec3.ZERO)
            .create(LootContextParamSets.CHEST);
        var buffer = new net.minecraft.network.RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), world.registryAccess());
        try (var out = new PrintWriter("rebalance.tsv")) {
            for (var entry : tables.listElements().toList()) {
                var id = entry.key().identifier();
                String file = "/data/minecraft/datapacks/trade_rebalance/data/minecraft/loot_table/" + id.getPath() + ".json";
                if (LootProbe.class.getResource(file) == null) continue;
                for (int seed = 1; seed <= 64; seed++) {
                    out.printf("%s\t%d", id, seed);
                    for (var stack : entry.value().getRandomItems(params, seed)) {
                        buffer.clear();
                        ItemStack.OPTIONAL_STREAM_CODEC.encode(buffer, stack);
                        out.printf("\t:%s", io.netty.buffer.ByteBufUtil.hexDump(buffer));
                    }
                    out.println();
                }
            }
        }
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
            var table = base((GameTestServer) server, path);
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
    static final class Entities {
        static void setPrivate(Object target, String method, Class<?> type, Object value) throws Exception {
            Class<?> c = target.getClass();
            while (c != null) {
                try {
                    var m = c.getDeclaredMethod(method, type);
                    m.setAccessible(true);
                    m.invoke(target, value);
                    return;
                } catch (NoSuchMethodException e) {
                    c = c.getSuperclass();
                }
            }
            throw new NoSuchMethodException(method);
        }

        static void setField(Object target, String field, Object value) throws Exception {
            Class<?> c = target.getClass();
            while (c != null) {
                try {
                    var f = c.getDeclaredField(field);
                    f.setAccessible(true);
                    f.set(target, value);
                    return;
                } catch (NoSuchFieldException e) {
                    c = c.getSuperclass();
                }
            }
            throw new NoSuchFieldException(field);
        }

        static ServerLevel world;
        static net.minecraft.util.context.ContextKeySet context;
        static PrintWriter out;
        static net.minecraft.network.RegistryFriendlyByteBuf buffer;

        interface Params { void apply(LootParams.Builder b) throws Exception; }

        static void roll(String name, String table, Params setup) throws Exception {
            var tables = world.getServer().reloadableRegistries().lookup().lookupOrThrow(Registries.LOOT_TABLE);
            var loot = tables.getOrThrow(ResourceKey.create(Registries.LOOT_TABLE, Identifier.parse(table))).value();
            for (long seed = 1; seed <= 64; seed++) {
                var b = new LootParams.Builder(world).withParameter(ORIGIN, new net.minecraft.world.phys.Vec3(0.5, 140.5, 0.5));
                setup.apply(b);
                var stacks = loot.getRandomItems(b.create(context), seed);
                out.printf("%s\t%s\t%d", name, table, seed);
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

        static void record(ServerLevel level, PrintWriter writer) throws Exception {
            world = level;
            out = writer;
            var server = world.getServer();
            var keys = new net.minecraft.util.context.ContextKeySet.Builder();
            LootContextParamSets.ALL_PARAMS.allowed().forEach(keys::optional);
            context = keys.build();
            buffer = new net.minecraft.network.RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), world.registryAccess());
            var player = new ServerPlayer(server, world, new GameProfile(new UUID(0, 1), "tester"), ClientInformation.createDefault());
            var enchantments = world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT);
            var looting = new ItemStack(Items.DIAMOND_SWORD);
            looting.enchant(enchantments.getOrThrow(Enchantments.LOOTING), 3);
            var fire = new ItemStack(Items.DIAMOND_SWORD);
            fire.enchant(enchantments.getOrThrow(Enchantments.FIRE_ASPECT), 1);
            Consumer<LootParams.Builder> byPlayer = b -> b.withParameter(LAST_DAMAGE_PLAYER, player)
                .withParameter(ATTACKING_ENTITY, player).withParameter(DIRECT_ATTACKING_ENTITY, player)
                .withParameter(DAMAGE_SOURCE, player.damageSources().playerAttack(player));

            for (int size : new int[] {1, 2}) {
                var slime = EntityTypes.SLIME.create(world, EntitySpawnReason.COMMAND);
                slime.setSize(size, true);
                player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
                roll("slime" + size, "minecraft:entities/slime", b -> { b.withParameter(THIS_ENTITY, slime); byPlayer.accept(b); });
                var cube = EntityTypes.MAGMA_CUBE.create(world, EntitySpawnReason.COMMAND);
                cube.setSize(size, true);
                roll("magma" + size, "minecraft:entities/magma_cube", b -> { b.withParameter(THIS_ENTITY, cube); byPlayer.accept(b); });
            }
            player.setItemInHand(InteractionHand.MAIN_HAND, looting);
            var cube2 = EntityTypes.MAGMA_CUBE.create(world, EntitySpawnReason.COMMAND);
            cube2.setSize(2, true);
            roll("magma2_loot3", "minecraft:entities/magma_cube", b -> { b.withParameter(THIS_ENTITY, cube2); byPlayer.accept(b); });
            var wither = EntityTypes.WITHER_SKELETON.create(world, EntitySpawnReason.COMMAND);
            roll("wither_loot3", "minecraft:entities/wither_skeleton", b -> { b.withParameter(THIS_ENTITY, wither); byPlayer.accept(b); });
            var burning = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
            burning.setRemainingFireTicks(100);
            roll("zombie_fire_loot3", "minecraft:entities/zombie", b -> { b.withParameter(THIS_ENTITY, burning); byPlayer.accept(b); });
            var rider = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
            var horse = EntityTypes.ZOMBIE_HORSE.create(world, EntitySpawnReason.COMMAND);
            rider.startRiding(horse, true, false);
            roll("zombie_horse_loot3", "minecraft:entities/zombie", b -> { b.withParameter(THIS_ENTITY, rider); byPlayer.accept(b); });
            player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
            var baby = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
            baby.setBaby(true);
            var hen = EntityTypes.CHICKEN.create(world, EntitySpawnReason.COMMAND);
            baby.startRiding(hen, true, false);
            roll("baby_on_chicken", "minecraft:entities/zombie", b -> { b.withParameter(THIS_ENTITY, baby); byPlayer.accept(b); });
            var hot = EntityTypes.CHICKEN.create(world, EntitySpawnReason.COMMAND);
            hot.setRemainingFireTicks(100);
            roll("chicken_fire", "minecraft:entities/chicken", b -> b.withParameter(THIS_ENTITY, hot));
            player.setItemInHand(InteractionHand.MAIN_HAND, fire);
            var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
            roll("pig_fire_aspect", "minecraft:entities/pig", b -> { b.withParameter(THIS_ENTITY, pig); byPlayer.accept(b); });
            player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
            var skeleton = EntityTypes.SKELETON.create(world, EntitySpawnReason.COMMAND);
            var creeper = EntityTypes.CREEPER.create(world, EntitySpawnReason.COMMAND);
            roll("creeper_by_skeleton", "minecraft:entities/creeper", b -> b.withParameter(THIS_ENTITY, creeper)
                .withParameter(ATTACKING_ENTITY, skeleton).withParameter(DAMAGE_SOURCE, skeleton.damageSources().mobAttack(skeleton)));
            var ghast = EntityTypes.GHAST.create(world, EntitySpawnReason.COMMAND);
            var ball = EntityTypes.FIREBALL.create(world, EntitySpawnReason.COMMAND);
            roll("ghast_fireball", "minecraft:entities/ghast", b -> b.withParameter(THIS_ENTITY, ghast)
                .withParameter(LAST_DAMAGE_PLAYER, player).withParameter(ATTACKING_ENTITY, player)
                .withParameter(DIRECT_ATTACKING_ENTITY, ball).withParameter(DAMAGE_SOURCE, player.damageSources().fireball(ball, player)));
            for (var colour : new DyeColor[] {DyeColor.RED, DyeColor.BLACK}) {
                var sheep = EntityTypes.SHEEP.create(world, EntitySpawnReason.COMMAND);
                sheep.setColor(colour);
                roll("sheep_" + colour.getName(), "minecraft:entities/sheep", b -> b.withParameter(THIS_ENTITY, sheep));
                roll("shear_" + colour.getName(), "minecraft:shearing/sheep", b -> b.withParameter(THIS_ENTITY, sheep));
                var sheared = EntityTypes.SHEEP.create(world, EntitySpawnReason.COMMAND);
                sheared.setColor(colour);
                sheared.setSheared(true);
                roll("sheared_" + colour.getName(), "minecraft:entities/sheep", b -> b.withParameter(THIS_ENTITY, sheared));
            }
            var brown = EntityTypes.MOOSHROOM.create(world, EntitySpawnReason.COMMAND);
            setPrivate(brown, "setVariant", net.minecraft.world.entity.animal.cow.MushroomCow.Variant.class,
                net.minecraft.world.entity.animal.cow.MushroomCow.Variant.BROWN);
            roll("mooshroom_brown", "minecraft:shearing/mooshroom", b -> b.withParameter(THIS_ENTITY, brown));
            var red = EntityTypes.MOOSHROOM.create(world, EntitySpawnReason.COMMAND);
            roll("mooshroom_red", "minecraft:shearing/mooshroom", b -> b.withParameter(THIS_ENTITY, red));
            var chickens = world.registryAccess().lookupOrThrow(Registries.CHICKEN_VARIANT);
            for (var variant : new String[] {"cold", "warm", "temperate"}) {
                var chicken = EntityTypes.CHICKEN.create(world, EntitySpawnReason.COMMAND);
                chicken.setVariant(chickens.getOrThrow(ResourceKey.create(Registries.CHICKEN_VARIANT, Identifier.withDefaultNamespace(variant))));
                roll("lay_" + variant, "minecraft:gameplay/chicken_lay", b -> b.withParameter(THIS_ENTITY, chicken));
            }
            for (var type : new net.minecraft.world.entity.EntityType<?>[] {EntityTypes.SKELETON, EntityTypes.WITHER_SKELETON,
                    EntityTypes.PIGLIN, EntityTypes.CREEPER, EntityTypes.ZOMBIE, EntityTypes.SPIDER}) {
                Entity victim = type.create(world, EntitySpawnReason.COMMAND);
                roll("charged_" + BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath(), "minecraft:charged_creeper/root",
                    b -> b.withParameter(THIS_ENTITY, victim));
            }
            var rod = new ItemStack(Items.FISHING_ROD);
            for (boolean open : new boolean[] {true, false}) {
                var hook = EntityTypes.FISHING_BOBBER.create(world, EntitySpawnReason.COMMAND);
                setField(hook, "openWater", open);
                roll("fish_open_" + open, "minecraft:gameplay/fishing", b -> b.withParameter(THIS_ENTITY, hook)
                    .withParameter(TOOL, rod).withLuck(open ? 3 : 0));
            }
        }
    }

    static void commands(GameTestServer server) throws Exception {
        var world = server.overworld();
        List<Component> messages = new ArrayList<>();
        var sink = new CommandSource() {
            public void sendSystemMessage(Component c) { messages.add(c); }
            public boolean acceptsSuccess() { return true; }
            public boolean acceptsFailure() { return true; }
            public boolean shouldInformAdmins() { return false; }
        };
        var quiet = server.createCommandSourceStack().withSuppressedOutput();
        var loud = server.createCommandSourceStack().withSource(sink).withPosition(new net.minecraft.world.phys.Vec3(0.5, 141, 0.5));
        var dispatcher = server.getCommands();
        var ops = world.registryAccess().createSerializationContext(NbtOps.INSTANCE);
        var buffer = new net.minecraft.network.RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), world.registryAccess());
        var player = new ServerPlayer(server, world, new GameProfile(new UUID(0, 3), "operator"), ClientInformation.createDefault());
        loud = loud.withEntity(player);
        String[][] cases = {
            {"setblock 1 140 0 player_head{custom_name:'Head'}", "loot insert 0 140 0 mine 1 140 0"},
            {"setblock 1 140 0 stone", "loot give @s loot charged_creeper/zombie"},
            {"summon bee 1 140 0", "loot insert 0 140 0 kill @e[type=bee,limit=1]"},
            {"setblock 1 140 0 stone", "loot replace block 0 140 0 player.cursor loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace entity @s player.cursor loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace block 0 140 0 player.crafting.0 loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace entity @s player.crafting.0 loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace block 0 140 0 player.crafting.3 loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace entity @s player.crafting.3 loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace block 0 140 0 horse.0 loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace entity @s horse.0 loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace block 0 140 0 horse.14 loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace entity @s horse.14 loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace block 0 140 0 horse.saddle loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace entity @s horse.saddle loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace block 0 140 0 horse.chest loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace entity @s horse.chest loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace block 0 140 0 horse.armor loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace entity @s horse.armor loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace block 0 140 0 villager.0 loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace entity @s villager.0 loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace block 0 140 0 villager.7 loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace entity @s villager.7 loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace block 0 140 0 contents loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace entity @s contents loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace block 0 140 0 armor.body loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace entity @s armor.body loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace block 0 140 0 saddle loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot replace entity @s saddle loot charged_creeper/zombie"},
            {"setblock 1 140 0 white_banner{CustomName:'Flag',patterns:[{color:'red',pattern:'minecraft:creeper'}]}", "loot insert 0 140 0 mine 1 140 0"},
            {"setblock 1 140 0 white_banner{components:{'minecraft:item_name':{translate:'block.minecraft.ominous_banner'},'minecraft:rarity':'uncommon','minecraft:tooltip_display':{hidden_components:['minecraft:banner_patterns']}},patterns:[{color:'cyan',pattern:'minecraft:rhombus'}]}", "loot insert 0 140 0 mine 1 140 0"},
            {"setblock 1 140 0 player_head{profile:{name:'Steve'},note_block_sound:'minecraft:block.note_block.harp',CustomName:'Head'}", "loot insert 0 140 0 mine 1 140 0"},
            {"setblock 1 140 0 bee_nest[honey_level=3]{bees:[{entity_data:{id:'minecraft:bee'},ticks_in_hive:5,min_ticks_in_hive:600}]}", "loot insert 0 140 0 mine 1 140 0 diamond_pickaxe[enchantments={'minecraft:silk_touch':1}]"},
            {"setblock 1 140 0 beehive[honey_level=5]{bees:[]}", "loot insert 0 140 0 mine 1 140 0 diamond_pickaxe[enchantments={'minecraft:silk_touch':1}]"},
            {"setblock 1 140 0 decorated_pot{sherds:{back:{id:'minecraft:angler_pottery_sherd'},left:{id:'minecraft:brick'},right:{id:'minecraft:brick'},front:{id:'minecraft:archer_pottery_sherd'}}}", "loot insert 0 140 0 mine 1 140 0"},
            {"setblock 1 140 0 furnace{CustomName:'Oven'}", "loot insert 0 140 0 mine 1 140 0 diamond_pickaxe"},
            {"setblock 1 140 0 chest{CustomName:'Box',Items:[{Slot:0b,id:'minecraft:diamond',count:3}]}", "loot insert 0 140 0 mine 1 140 0"},
            {"setblock 1 140 0 shulker_box{CustomName:'Shulk',lock:{items:'minecraft:stick'},Items:[{Slot:2b,id:'minecraft:emerald',count:5}]}", "loot insert 0 140 0 mine 1 140 0 diamond_pickaxe"},
            {"setblock 1 140 0 shulker_box{LootTable:'minecraft:chests/simple_dungeon',LootTableSeed:7L}", "loot insert 0 140 0 mine 1 140 0 diamond_pickaxe"},
            {"setblock 1 140 0 diamond_ore", "loot replace block 0 140 0 container.26 3 mine 1 140 0 diamond_pickaxe"},
            {"setblock 1 140 0 diamond_ore", "loot replace block 0 140 0 container.27 mine 1 140 0 diamond_pickaxe"},
            {"setblock 1 140 0 diamond_ore", "loot replace block 0 140 0 container.4 0 mine 1 140 0 diamond_pickaxe"},
            {"setblock 1 140 0 diamond_ore", "loot replace block 0 140 0 container.4 3 mine 1 140 0 diamond_pickaxe"},
            {"setblock 1 140 0 stone", "loot insert 0 140 0 loot minecraft:empty"},
            {"setblock 1 140 0 stone", "loot insert 0 140 0 loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot insert 0 140 0 mine 1 140 0"},
            {"setblock 1 140 0 bedrock", "loot insert 0 140 0 mine 1 140 0"},
            {"setblock 1 140 0 air", "loot insert 0 140 0 mine 1 140 0"},
            {"setblock 1 140 0 stone", "loot insert 1 140 0 loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot spawn 0 141 0 loot charged_creeper/zombie"},
            {"setblock 1 140 0 stone", "loot insert 0 140 0 loot minecraft:nonexistent"},
        };
        try (var out = new PrintWriter("fill.tsv")) {
            for (var id : List.of("minecraft:chests/simple_dungeon", "minecraft:chests/abandoned_mineshaft")) {
                for (int seed = 1; seed <= 16; seed++) {
                    var chest = new net.minecraft.world.SimpleContainer(27);
                    var params = new LootParams.Builder(world)
                        .withParameter(ORIGIN, new net.minecraft.world.phys.Vec3(0.5, 140.5, 0.5))
                        .create(LootContextParamSets.CHEST);
                    base(server, Identifier.parse(id).getPath()).fill(chest, params, seed);
                    out.print(id + "\t" + seed);
                    dump(chest, buffer, out);
                    out.println();
                }
            }
        }
        try (var out = new PrintWriter("destinations.tsv")) {
            for (var c : cases) {
                dispatcher.performPrefixedCommand(quiet, "setblock 0 140 0 air");
                dispatcher.performPrefixedCommand(quiet, "setblock 0 140 0 chest");
                dispatcher.performPrefixedCommand(quiet, "setblock 1 140 0 air");
                dispatcher.performPrefixedCommand(quiet, c[0]);
                messages.clear();
                dispatcher.performPrefixedCommand(loud, c[1]);
                out.print(c[0] + "\t" + c[1]);
                dump((net.minecraft.world.Container) world.getBlockEntity(new BlockPos(0, 140, 0)), buffer, out);
                for (var m : messages)
                    out.print("\tMSG " + ComponentSerialization.CODEC.encodeStart(ops, m).getOrThrow());
                out.println();
            }
        }
    }

    static void dump(net.minecraft.world.Container chest, net.minecraft.network.RegistryFriendlyByteBuf buffer, PrintWriter out) {
        for (int slot = 0; slot < 27; slot++) {
            var stack = chest.getItem(slot);
            if (stack.isEmpty()) continue;
            buffer.clear();
            ItemStack.OPTIONAL_STREAM_CODEC.encode(buffer, stack);
            out.printf("\t%d:%s=%d:%s", slot, BuiltInRegistries.ITEM.getKey(stack.getItem()), stack.getCount(),
                io.netty.buffer.ByteBufUtil.hexDump(buffer));
        }
    }
}
