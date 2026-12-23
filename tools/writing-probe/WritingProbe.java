import com.mojang.authlib.GameProfile;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.List;
import java.util.Optional;
import java.util.UUID;
import java.util.stream.Collectors;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.resources.Identifier;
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
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.server.players.NameAndId;
import net.minecraft.server.players.ServerOpListEntry;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.inventory.LecternMenu;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.LecternBlock;
import net.minecraft.world.level.block.entity.*;
import net.minecraft.world.level.storage.LevelStorageSource;

/** Record the game server's editing packets and what it saves after each action. */
public final class WritingProbe {
    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("writing");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            try (var out = new PrintWriter("vanilla.tsv")) {
                new WritingProbe(out, server.overworld()).run();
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

    private WritingProbe(PrintWriter out, ServerLevel world) {
        this.out = out;
        this.world = world;
        buffer = new RegistryFriendlyByteBuf(Unpooled.buffer(), world.registryAccess());
    }

    private ServerPlayer reader(String name) {
        var server = world.getServer();
        var profile = new GameProfile(new UUID(0, name.equals("Author") ? 1 : 2), name);
        var player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
        var connection = new Connection(PacketFlow.SERVERBOUND) {
            @Override public <T extends net.minecraft.network.PacketListener> void setupInboundProtocol(
                net.minecraft.network.ProtocolInfo<T> protocol, T listener) {}
            @Override public void flushChannel() {}
            @Override public boolean isConnected() { return true; }
            @Override public void send(Packet<?> packet, io.netty.channel.ChannelFutureListener listener, boolean flush) {
                buffer.clear();
                if (packet instanceof ClientboundOpenSignEditorPacket sign) {
                    ClientboundOpenSignEditorPacket.STREAM_CODEC.encode(buffer, sign);
                    out.println("editor\t" + ByteBufUtil.hexDump(buffer));
                } else if (packet instanceof ClientboundOpenBookPacket book) {
                    ClientboundOpenBookPacket.STREAM_CODEC.encode(buffer, book);
                    out.println("open\t" + ByteBufUtil.hexDump(buffer));
                } else if (packet instanceof ClientboundContainerSetDataPacket data) {
                    out.println("page\t" + name + "\t" + data.getValue());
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

    private void drain() throws Exception {
        var server = world.getServer();
        // Let the queued text filtering callbacks run before sampling the saved data.
        var clock = net.minecraft.server.MinecraftServer.class.getDeclaredField("tickCount");
        clock.setAccessible(true);
        clock.setInt(server, clock.getInt(server) + 5);
        var poll = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        for (int tasks = 0; tasks < 256 && (boolean) poll.invoke(server); tasks++) {}
    }

    private void bookPacket(List<String> pages, Optional<String> title) {
        ServerboundEditBookPacket.STREAM_CODEC.encode(buffer, new ServerboundEditBookPacket(0, pages, title));
        ServerboundEditBookPacket.STREAM_CODEC.decode(buffer);
    }

    private void limit(String field, int n, Runnable roundTrip) {
        buffer.clear();
        boolean accepted = true;
        try {
            roundTrip.run();
        } catch (RuntimeException rejected) {
            accepted = false;
        }
        out.println("limit\t" + field + "\t" + n + "\t" + accepted);
    }

    // Stage saved tags in a real chunk and let the world unpack them on access.
    private void loadText(String stage) throws Exception {
        var chunk = world.getChunkAt(pos);
        var sign = "{id:'minecraft:sign',x:0,y:140,z:0,allow_op_features:1b,front_text:{messages:[{selector:'@p'},'','','']}}";
        var desk = "{id:'minecraft:lectern',x:0,y:140,z:0,Book:{id:'minecraft:written_book',components:{" +
            "'minecraft:written_book_content':{title:{raw:'Names'},author:'A',pages:[{raw:{selector:'@p'}}]}}}}";
        for (String tag : List.of(sign, desk)) {
            world.setBlockAndUpdate(pos, tag.equals(sign) ? Blocks.OAK_SIGN.defaultBlockState()
                : Blocks.LECTERN.defaultBlockState().setValue(LecternBlock.HAS_BOOK, true));
            chunk.removeBlockEntity(pos);
            chunk.setBlockEntityNbt(net.minecraft.nbt.TagParser.parseCompoundFully(tag));
            chunk.tryMarkSaved();
            var block = world.getBlockEntity(pos);
            boolean dirty = chunk.isUnsaved();
            world.tick(() -> true);
            var loaded = block.saveWithoutMetadata(world.registryAccess());
            out.println("load\t" + stage + "\t" + tag + "\t" + loaded + "\t" + dirty);
            world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
        }
    }

    private void text(String group, String lines) {
        face(group, "messages:[" + lines + "]");
    }

    private void face(String group, String fields) {
        String components = "{allow_op_features:1b,front_text:{" + fields + "}}";
        world.getServer().getCommands().performPrefixedCommand(world.getServer().createCommandSourceStack(),
            "setblock 0 140 0 oak_sign" + components);
        out.println(group + "\t" + components + "\t" + world.getBlockEntity(pos).saveWithoutMetadata(world.registryAccess()));
    }

    private void customData(boolean interpret, String... keys) {
        text("custom", Arrays.stream(keys)
            .map(key -> "{nbt:'SelectedItem.components.\"minecraft:custom_data\"." + key +
                "',entity:'@p',interpret:" + interpret + "}")
            .collect(Collectors.joining(",")));
    }

    private void run() throws Exception {
        world.setBlockAndUpdate(pos.below(), Blocks.STONE.defaultBlockState());
        loadText("empty");
        var player = reader("Author");
        var other = reader("Reader");
        loadText("online");
        player.setPos(0.5, 140, 2.5);
        other.setPos(0.5, 140, 3.5);
        world.setBlockAndUpdate(pos, Blocks.OAK_SIGN.defaultBlockState());
        var sign = (SignBlockEntity) world.getBlockEntity(pos);
        for (var slot : SignTextSlot.values()) {
            sign.setAllowedPlayerEditor(player.getUUID());
            player.openTextEdit(sign, slot);
            var change = new ServerboundSignUpdatePacket(pos, List.of(slot.name(), "two", "", "four"), slot);
            buffer.clear();
            ServerboundSignUpdatePacket.STREAM_CODEC.encode(buffer, change);
            out.println("update\t" + ByteBufUtil.hexDump(buffer));
            player.connection.handleSignUpdate(change);
            drain();
            out.println("sign\t" + sign.saveWithoutMetadata(world.registryAccess()));
            out.println("view\t" + sign.getUpdateTag(world.registryAccess()));
        }
        var unchanged = new ServerboundSignUpdatePacket(pos, List.of("FRONT", "two", "", "four"), SignTextSlot.FRONT);
        sign.setAllowedPlayerEditor(player.getUUID());
        player.connection.handleSignUpdate(unchanged);
        drain();
        out.println("noop\t" + sign.saveWithoutMetadata(world.registryAccess()));
        var hit = new BlockHitResult(Vec3.atCenterOf(pos), Direction.SOUTH, pos, false);
        player.setPos(0.5, 140, -1.5);
        for (var item : List.of("red_dye", "glow_ink_sac", "ink_sac", "honeycomb")) {
            var held = new ItemStack(BuiltInRegistries.ITEM.getValue(Identifier.parse(item)));
            player.setItemInHand(InteractionHand.MAIN_HAND, held);
            player.gameMode.useItemOn(player, world, held, InteractionHand.MAIN_HAND, hit);
            out.println("treat\t" + item + "\t" + held.getCount() + "\t" + sign.saveWithoutMetadata(world.registryAccess()));
        }
        player.setPos(0.5, 140, 2.5);
        sign.setAllowedPlayerEditor(player.getUUID());
        player.connection.handleSignUpdate(new ServerboundSignUpdatePacket(pos, List.of("changed", "", "", ""), SignTextSlot.FRONT));
        drain();
        out.println("noop\t" + sign.saveWithoutMetadata(world.registryAccess()));

        world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
        var support = pos.below();
        for (int offset : new int[] {0, 1, -1}) {
            world.setBlockAndUpdate(support.offset(offset, 0, 0), Blocks.COBBLESTONE_WALL.defaultBlockState());
        }
        var before = world.getBlockState(support);
        player.setYRot(0);
        var board = new ItemStack(Items.OAK_SIGN);
        player.setItemInHand(InteractionHand.MAIN_HAND, board);
        player.gameMode.useItemOn(player, world, board, InteractionHand.MAIN_HAND,
            new BlockHitResult(Vec3.atBottomCenterOf(pos), Direction.UP, support, false));
        out.println("wall\t" + before + "\t" + world.getBlockState(support) + "\t" + world.getBlockState(pos));
        world.setBlockAndUpdate(support, Blocks.STONE.defaultBlockState());
        player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.WRITABLE_BOOK));
        for (boolean signed : new boolean[] {false, true}) {
            var edit = new ServerboundEditBookPacket(0, List.of("one", "two", "three"),
                signed ? Optional.of("Test") : Optional.empty());
            buffer.clear();
            ServerboundEditBookPacket.STREAM_CODEC.encode(buffer, edit);
            out.println("edit\t" + ByteBufUtil.hexDump(buffer));
            player.connection.handleEditBook(edit);
            drain();
            item(signed ? "signed" : "draft", player.getMainHandItem());
        }
        var stack = player.getMainHandItem();
        stack.use(world, player, InteractionHand.MAIN_HAND);
        item("opened", stack);
        var custom = ItemStack.CODEC.parse(world.registryAccess().createSerializationContext(NbtOps.INSTANCE),
            net.minecraft.nbt.TagParser.parseCompoundFully("{id:'minecraft:written_book',components:{" +
            "'minecraft:written_book_content':{title:{raw:'Names'},author:'A',pages:[" +
            "{raw:{selector:'@s'}},{raw:{selector:'@p'}},{raw:{text:'hi',extra:[{selector:'@s'}]}}," +
            "{raw:{nbt:'SelectedItem.id',entity:'@s'}},{raw:{score:{name:'@s',objective:'missing'}}}," +
            "{raw:{selector:'@a',extra:['!']}},{raw:{nbt:'Pos[0]',entity:'@p',extra:['!']}}]}}}")).getOrThrow();
        var second = custom.copy();
        player.setItemInHand(InteractionHand.MAIN_HAND, custom);
        item("before", custom);
        custom.use(world, player, InteractionHand.MAIN_HAND);
        item("after", custom);
        // The game test server's default operator has level zero.
        for (var permissions : List.of(LevelBasedPermissionSet.MODERATOR,
                LevelBasedPermissionSet.GAMEMASTER, LevelBasedPermissionSet.OWNER)) {
            world.getServer().getPlayerList().getOps().add(
                new ServerOpListEntry(new NameAndId(other.getGameProfile()), permissions, false));
            var opBook = second.copy();
            other.setItemInHand(InteractionHand.MAIN_HAND, opBook);
            opBook.use(world, other, InteractionHand.MAIN_HAND);
            item("op" + permissions.level().id(), opBook);
        }
        player.setItemInHand(InteractionHand.MAIN_HAND, stack);
        world.setBlockAndUpdate(pos, Blocks.LECTERN.defaultBlockState());
        LecternBlock.tryPlaceBook(player, world, pos, world.getBlockState(pos), second);
        item("on_desk", ((LecternBlockEntity) world.getBlockEntity(pos)).getBook());
        world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
        var source = stack.copy();
        for (int i = 0; i < 4; i++) {
            var blank = new ItemStack(Items.WRITABLE_BOOK);
            var grid = net.minecraft.world.item.crafting.CraftingInput.of(2, 2,
                List.of(source, blank, blank.copy(), ItemStack.EMPTY));
            var recipe = world.getServer().getRecipeManager().getRecipeFor(
                net.minecraft.world.item.crafting.RecipeType.CRAFTING, grid, world);
            if (recipe.isEmpty()) break;
            source = recipe.get().value().assemble(grid);
            if (source.isEmpty()) break;
            item("copy", source);
            source.setCount(1);
        }
        for (int n : new int[] {32, 33}) {
            limit("title", n, () -> bookPacket(List.of(""), Optional.of("a".repeat(n))));
        }
        for (int n : new int[] {1024, 1025}) {
            limit("page_length", n, () -> bookPacket(List.of("a".repeat(n)), Optional.empty()));
        }
        for (int n : new int[] {100, 101}) {
            limit("pages", n, () -> bookPacket(java.util.Collections.nCopies(n, "a"), Optional.empty()));
        }
        for (int n : new int[] {384, 385}) {
            limit("line", n, () -> {
                var packet = new ServerboundSignUpdatePacket(pos, List.of("a".repeat(n), "", "", ""), SignTextSlot.FRONT);
                ServerboundSignUpdatePacket.STREAM_CODEC.encode(buffer, packet);
                ServerboundSignUpdatePacket.STREAM_CODEC.decode(buffer);
            });
        }
        world.getServer().getCommands().performPrefixedCommand(world.getServer().createCommandSourceStack(),
            "setblock 0 140 0 birch_sign{allow_op_features:1b,front_text:{messages:[{selector:'@p'},'','','']}}");
        out.println("resolved\t" + world.getBlockEntity(pos).saveWithoutMetadata(world.registryAccess()));
        out.println("visible\t" + world.getBlockEntity(pos).getUpdateTag(world.registryAccess()));
        world.setBlockAndUpdate(pos.offset(4, 0, 0), Blocks.CHEST.defaultBlockState());
        text("nbt", "{nbt:'id',block:'~4 ~ ~'},{nbt:'x',block:'4 140 0'}," +
            "{nbt:'SelectedItem.id',entity:'@p'},{nbt:'other',storage:'minecraft:none'}");
        text("nbt", "{selector:'Author'},{selector:'00000000-0000-0000-0000-000000000002'}," +
            "{selector:'@a',extra:['!']},{nbt:'id',block:'~4 ~ ~',extra:['!']}");
        text("nbt", "{nbt:'Pos[0]',entity:'@p'},{nbt:'Pos[1]',entity:'@p'}," +
            "{nbt:'Pos',entity:'@p'},{nbt:'SelectedItem.id',entity:'@p',interpret:true}");
        text("nbt", "{nbt:'SelectedItem.components.\"minecraft:written_book_content\".pages[0].raw',entity:'@p',interpret:true}," +
            "{nbt:'SelectedItem.components.\"minecraft:written_book_content\".pages[0].raw',entity:'@p'}," +
            "{nbt:'SelectedItem.components.\"minecraft:written_book_content\".resolved',entity:'@p'}," +
            "{nbt:'SelectedItem.components.\"minecraft:written_book_content\".title',entity:'@p'}");
        text("nbt", "{nbt:'Pos[2]',entity:'@a',extra:['.']},{selector:'@a',separator:' and ',extra:['!']}," +
            "{nbt:'Pos[2]',entity:'Reader'},{nbt:'Pos[2]',entity:'00000000-0000-0000-0000-000000000001'}");
        text("nbt", "{selector:'@p garbage'},'tail','',''");
        text("nbt", "{nbt:'Pos',entity:'@p[limit=1]junk'},'tail','',''");
        face("nbt", "color:'red',has_glowing_text:1b,messages:[{nbt:'id',block:'~4 ~ ~ garbage'},'tail','','']");
        face("nbt", "color:'red',messages:['ok','ok','ok','ok'],filtered_messages:[{selector:'@p garbage'},'','','']");
        face("nbt", "color:'red',messages:['ok','ok','ok','ok'],filtered_messages:['too short']");
        // Content of the wrong type, alone and beside content that is fine.
        for (var content : List.of("translate:42", "keybind:42", "translate:42,text:'b'", "text:42,translate:'a'",
                "translate:42,selector:'@p'", "keybind:42,selector:'@p'", "translate:42,keybind:'key.jump'",
                "keybind:42,translate:'a'", "translate:'a',keybind:42", "text:42,selector:'@p'", "text:'a',translate:42",
                "translate:'a',with:[{translate:42}]")) {
            text("nbt", "{" + content + "},'tail','',''");
        }
        var sample = ItemStack.CODEC.parse(world.registryAccess().createSerializationContext(NbtOps.INSTANCE),
            net.minecraft.nbt.TagParser.parseCompoundFully("{id:'minecraft:stone',components:{'minecraft:custom_data':{" +
                "literal:'{selector:\"@p\"}',name:{selector:'@p'},numbers:[1b,2s,3L,4.5f]," +
                "bytes:[B;1b,2b],ints:[I;1,2],longs:[L;1L,2L],pair:{z:2,a:1}," +
                "mixed:['hi',42],bad:[{a:1}],nested_list:[['a','b'],'c'],later:['a',['b','c'],'d']," +
                "bad_text:[{text:42}],bad_extra:[{text:'hi',extra:[42]}],empty:[]," +
                "bad_color:{text:'hi',color:123},bad_bold:{text:'hi',bold:'nope'}," +
                "bad_hover:{text:'hi',hover_event:{action:'show_text'}}," +
                "bad_click:{text:'hi',click_event:{action:'bogus'}}," +
                "bad_command:{text:'hi',click_event:{action:'run_command',command:42}}," +
                "bad_font:{text:'hi',font:123},bad_shadow:{text:'hi',shadow_color:'red'}," +
                "bad_nested:{text:'hi',hover_event:{action:'show_text',value:{text:'x',italic:'no'}}}," +
                "bad_page:{text:'hi',click_event:{action:'change_page',page:'3'}}," +
                "bad_item:{text:'hi',hover_event:{action:'show_item',id:'minecraft:stone',count:'3'}}," +
                "bad_insertion:{text:'hi',insertion:42}," +
                "shadow:{text:'hi',color:'#0000000f',italic:2b,shadow_color:[0.1f,0.2f,0.3f,0.4f]}," +
                "styled:{text:'hi',color:'red',bold:true},hover:{text:'hi',hover_event:{action:'show_text',value:'ok'}}," +
                "click:{text:'hi',click_event:{action:'copy_to_clipboard',value:'ok'}}," +
                "item:{text:'hi',hover_event:{action:'show_item',id:'minecraft:stone'}}," +
                "nested:['hi',{selector:'@p'},'!'],json:'{\"selector\":\"@p\"}'}}}")).getOrThrow();
        item("sample", sample);
        player.setItemInHand(InteractionHand.MAIN_HAND, sample);
        customData(true, "literal", "name", "json", "nested");
        customData(true, "numbers", "mixed", "bad", "empty");
        customData(true, "nested_list", "later", "bad_text", "bad_extra");
        customData(true, "bad_color", "bad_bold", "styled", "bad_font");
        customData(true, "hover", "bad_hover", "bad_click", "click");
        customData(true, "bad_shadow", "bad_nested", "bad_command", "item");
        customData(true, "bad_page", "bad_item", "bad_insertion", "shadow");
        text("custom", "{nbt:'Pos',entity:'@p',interpret:true},'tail','',''");
        customData(false, "numbers", "bytes", "ints", "longs");
        customData(false, "pair", "name", "literal", "nested");
        for (int value : new int[] {0, 4, 8, 12}) {
            world.getServer().getCommands().performPrefixedCommand(world.getServer().createCommandSourceStack(),
                "setblock 0 140 0 oak_sign[rotation=" + value + "]");
            sign = (SignBlockEntity) world.getBlockEntity(pos);
            for (int[] pair : new int[][] {{0, 2}, {-2, 0}, {0, -2}, {2, 0}, {0, 1}, {0, 3}, {0, 4}, {0, 5}}) {
                player.setPos(0.5 + pair[0], 140, 0.5 + pair[1]);
                out.println("orientation\t" + value + "\t" + pair[0] + "\t" + pair[1] + "\t" + sign.getSlotPlayerIsFacing(player));
            }
        }
        for (boolean enabled : new boolean[] {false, true}) {
            for (boolean wax : new boolean[]{false, true}) {
                world.setBlockAndUpdate(pos.offset(4,0,0), Blocks.AIR.defaultBlockState());
                world.getServer().getCommands().performPrefixedCommand(world.getServer().createCommandSourceStack(),
                    "setblock 0 140 0 birch_sign[rotation=0]{allow_op_features:" + enabled + ",is_waxed:" + wax + ",front_text:{messages:[{text:'x',click_event:{action:'run_command',command:'/setblock 4 140 0 stone'}},'','','']}}");
                var state = world.getBlockState(pos);
                player.setPos(0.5, 140, 2.5);
                sign = (SignBlockEntity) world.getBlockEntity(pos);
                if (!wax) {
                    var dye = new ItemStack(BuiltInRegistries.ITEM.getValue(Identifier.parse("red_dye")));
                    player.setItemInHand(InteractionHand.MAIN_HAND, dye);
                    player.gameMode.useItemOn(player, world, dye, InteractionHand.MAIN_HAND, hit);
                    out.println("dye\t" + enabled + "\t" + dye.getCount() + "\t" + world.getBlockState(pos.offset(4,0,0))
                        + "\t" + sign.saveWithoutMetadata(world.registryAccess()));
                    world.setBlockAndUpdate(pos.offset(4,0,0), Blocks.AIR.defaultBlockState());
                }
                state.useWithoutItem(world, player, hit);
                out.println("command\t" + enabled + "\t" + wax + "\t" + world.getBlockState(pos.offset(4,0,0)));
            }
        }
        for (double blocks : new double[] {7.9, 8.0, 8.01, 8.25, 8.49, 8.5, 8.51, 8.95, 8.98, 9.0}) {
            player.setPos(0.5, 140, 0.5 + blocks);
            out.println("distance\t" + blocks + "\t" + sign.playerIsTooFarAwayToEdit(player.getUUID()));
        }
        player.setPos(0.5, 140, 2.5);
        world.setBlockAndUpdate(pos, Blocks.LECTERN.defaultBlockState());
        LecternBlock.tryPlaceBook(player, world, pos, world.getBlockState(pos), stack);
        var desk = (LecternBlockEntity) world.getBlockEntity(pos);
        player.openMenu(desk);
        other.openMenu(desk);
        for (int button : new int[] {2, 102, 1, 100, 3}) {
            player.containerMenu.clickMenuButton(player, button);
            player.containerMenu.broadcastChanges();
            other.containerMenu.broadcastChanges();
            out.println("read\t" + button + "\t" + ((LecternMenu) other.containerMenu).getPage() + "\t" +
                desk.getRedstoneSignal() + "\t" + desk.saveWithoutMetadata(world.registryAccess()));
        }
        world.getServer().getPlayerList().remove(other);
        world.getServer().getPlayerList().remove(player);
    }
}
