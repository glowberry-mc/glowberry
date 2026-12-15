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

    private void boats() throws Exception {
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
