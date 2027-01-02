import com.mojang.authlib.GameProfile;
import com.mojang.serialization.Lifecycle;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.*;
import java.util.function.Predicate;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.core.BlockPos;
import net.minecraft.core.component.DataComponents;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.network.*;
import net.minecraft.network.protocol.*;
import net.minecraft.network.protocol.game.*;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.Services;
import net.minecraft.server.WorldLoader;
import net.minecraft.server.WorldStem;
import net.minecraft.server.dedicated.DedicatedPlayerList;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.dedicated.DedicatedServerSettings;
import net.minecraft.server.level.*;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.notifications.NotificationManager;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.players.NameAndId;
import net.minecraft.server.players.UserNameToIdResolver;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.world.Difficulty;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.effect.*;
import net.minecraft.world.entity.*;
import net.minecraft.world.entity.player.Abilities;
import net.minecraft.world.entity.player.Input;
import net.minecraft.world.item.*;
import net.minecraft.world.inventory.ContainerInput;
import net.minecraft.world.item.alchemy.*;
import net.minecraft.world.item.component.OminousBottleAmplifier;
import net.minecraft.world.item.equipment.Equippable;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.LevelSettings;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.block.*;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.levelgen.WorldDimensions;
import net.minecraft.world.level.levelgen.WorldGenSettings;
import net.minecraft.world.level.levelgen.presets.WorldPresets;
import net.minecraft.world.level.storage.LevelDataAndDimensions;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.PrimaryLevelData;
import net.minecraft.world.phys.*;
import net.minecraft.world.phys.shapes.CollisionContext;

/** Two offline connections to a stock dedicated server. No client prediction. */
public class PlayerProbe {
    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var settings = new DedicatedServerSettings(Path.of("server.properties"));
            try (var storage = LevelStorageSource.createDefault(Path.of(".")).validateAndCreateAccess("world")) {
                var packs = ServerPacksSource.createPackRepository(storage);
                try (var server = new OfflineServer(storage, packs, loadWorld(packs, settings), settings);
                     var out = new PrintWriter("players.txt")) {
                    server.open(storage);
                    server.overworld().getChunk(0, 0);
                    if (server.overworld().getHeight(Heightmap.Types.WORLD_SURFACE, 8, 8) >= 99)
                        throw new IllegalStateException("The plot is underground: pick another seed");
                    if (args.length > 0 && args[0].equals("hunger")) hunger(server.overworld(), out);
                    else if (args.length > 0 && args[0].equals("stats")) statistics(server.overworld(), out);
                    else if (args.length > 0 && args[0].equals("actions")) actions(server.overworld(), out);
                    else if (args.length > 0 && args[0].equals("jumps")) jumps(server.overworld(), out);
                    else if (args.length > 0 && args[0].equals("edges")) edges(server.overworld(), out);
                    else record(server.overworld(), out);
                    if (out.checkError()) throw new IllegalStateException("Writing players.txt");
                }
            }
        } catch (Exception e) {
            e.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static class Client extends Connection implements ServerEntity.Synchronizer {
        ClientboundPlayerPositionPacket correction;
        int flags, pose;
        int useTick;
        final List<String> events = new ArrayList<>();
        String statistics;
        boolean kicked;
        @Override public void disconnectNonBlocking(DisconnectionDetails reason) { kicked = true; }
        @Override public void disconnect(DisconnectionDetails reason) { kicked = true; }
        ServerPlayer player;
        Client(ServerLevel level, String name) {
            this(level, new GameProfile(UUID.randomUUID(), name));
        }
        Client(ServerLevel level, GameProfile profile) {
            super(PacketFlow.SERVERBOUND);
            var server = level.getServer();

            player = new ServerPlayer(server, level, profile, ClientInformation.createDefault());
            server.getPlayerList().loadPlayerData(new NameAndId(profile)).ifPresent(saved ->
                player.load(net.minecraft.world.level.storage.TagValueInput.create(
                    net.minecraft.util.ProblemReporter.DISCARDING, level.registryAccess(), saved)));
            server.getPlayerList().placeNewPlayer(this, player, CommonListenerCookie.createInitial(profile, false));
            player.setGameMode(GameType.SURVIVAL);
            player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
            ack();
        }
        void ack() {
            if (correction == null) return;
            var pos = correction.change().position();
            player.connection.handleAcceptTeleportPacket(new ServerboundAcceptTeleportationPacket(
                correction.id(), pos.x, pos.y, pos.z, 0, 0));
            correction = null;
        }
        @Override public <T extends PacketListener> void setupInboundProtocol(ProtocolInfo<T> protocol, T listener) {}
        @Override public boolean isConnected() { return true; }
        @Override public void flushChannel() {}
        @Override public void send(Packet<?> packet, io.netty.channel.ChannelFutureListener listener, boolean flush) {
            if (packet instanceof net.minecraft.network.protocol.common.ClientboundDisconnectPacket) kicked = true;
            if (packet instanceof ClientboundSoundPacket s) {
                String id = s.getSound().value().location().getPath();
                if (!id.equals("entity.player.hurt") && !id.equals("entity.player.splash"))
                    events.add(useTick + ":" + id + (id.equals("item.chorus_fruit.teleport") || id.equals("item.ominous_bottle.dispose")
                        ? "@" + (int)(s.getX()*8) + "/" + (int)(s.getY()*8) + "/" + (int)(s.getZ()*8) : ""));
            }
            if (packet instanceof ClientboundCooldownPacket c) events.add(useTick + ":" + c.cooldownGroup() + ":" + c.duration());
            if (packet instanceof ClientboundAwardStatsPacket stats) {
                var buf = new RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), player.registryAccess());
                ClientboundAwardStatsPacket.STREAM_CODEC.encode(buf, stats);
                statistics = io.netty.buffer.ByteBufUtil.hexDump(buf);
                buf.release();
            }
            if (packet instanceof ClientboundPlayerPositionPacket p) correction = p;
            if (packet instanceof ClientboundSetEntityDataPacket data && data.id() != player.getId()) {
                for (var field : data.packedItems()) {
                    if (field.id() == 0) flags = Byte.toUnsignedInt((Byte)field.value());
                    if (field.id() == 6) pose = ((Pose)field.value()).ordinal();
                }
            }
        }
        public void sendToTrackingPlayers(Packet<? super ClientGamePacketListener> packet) { send(packet); }
        public void sendToTrackingPlayersAndSelf(Packet<? super ClientGamePacketListener> packet) { send(packet); }
        public void sendToTrackingPlayersFiltered(Packet<? super ClientGamePacketListener> packet, Predicate<ServerPlayer> filter) {
            if (filter.test(player)) send(packet);
        }
        void reset(double z, boolean ground) {
            ack();
            player.stopFallFlying();
            shift(false);
            player.setSprinting(false);
            player.setPos(8.5, 100, z);
            player.setYRot(0);
            player.setXRot(0);
            player.setOldPosAndRot();
            player.setDeltaMovement(Vec3.ZERO);
            player.setOnGround(ground);
            player.setHealth(20);
            player.setInvulnerableTime(0);
            player.fallDistance = 0;
            step();
        }
        void step() {
            player.tick();
            player.connection.tick();
        }
        void shift(boolean down) {
            player.connection.handlePlayerInput(new ServerboundPlayerInputPacket(
                new Input(false, false, false, false, false, down, false)));
        }
        void glide() {
            player.connection.handlePlayerCommand(new ServerboundPlayerCommandPacket(player,
                ServerboundPlayerCommandPacket.Action.START_FALL_FLYING));
        }
        void move(double y, double z, boolean ground) {
            player.connection.handleMovePlayer(new ServerboundMovePlayerPacket.Pos(8.5, y, z, ground, false));
            player.connection.handleClientTickEnd(ServerboundClientTickEndPacket.INSTANCE);
        }
    }

    static void edges(ServerLevel world, PrintWriter out) {
        var client = new Client(world, "Driver");
        var p = client.player;
        for (boolean riding : new boolean[]{false, true}) {
            for (int axis = 0; axis < 3; axis++) for (int sign : new int[]{-1, 1}) {
                double[] at = {8, 180, 8};
                at[axis] = sign * (axis == 1 ? 19999999 : 29999999);
                p.setPos(at[0], at[1], at[2]);
                p.setOldPosAndRot();
                Entity body = p;
                if (riding) {
                    body = EntityTypes.OAK_BOAT.create(world, EntitySpawnReason.COMMAND);
                    body.setPos(p.position());
                    world.addFreshEntity(body);
                    if (!p.startRiding(body, true, false)) throw new IllegalStateException("seat");
                }
                client.ack();
                p.connection.tick();
                at[axis] = sign * 40000000.;
                if (riding) {
                    p.connection.handleMoveVehicle(new ServerboundMoveVehiclePacket(
                        net.minecraft.core.PositionAndRotation.of(new Vec3(at[0], at[1], at[2]), 0, 0), false));
                } else {
                    p.connection.handleMovePlayer(new ServerboundMovePlayerPacket.Pos(at[0], at[1], at[2], false, false));
                    p.connection.handleClientTickEnd(ServerboundClientTickEndPacket.INSTANCE);
                }
                out.printf(Locale.ROOT, "%s %d %d %.3f %.3f %.3f %b%n", riding ? "boat" : "foot",
                    axis, sign, body.getX(), body.getY(), body.getZ(), client.kicked);
                if (riding) {
                    p.stopRiding();
                    body.discard();
                }
                client.ack();
            }
        }
    }

    static void statistics(ServerLevel world, PrintWriter out) throws Exception {
        var server = world.getServer();
        var client = new Client(world, "Tester");
        var p = client.player;
        var profile = p.getGameProfile();
        world.setBlock(new BlockPos(8, 99, 8), Blocks.STONE.defaultBlockState(), 2);
        client.reset(8.5, true);
        client.move(100, 8.756, true);
        p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.DIRT, 62));
        for (int i = 1; i < 36; i++) p.getInventory().setItem(i, new ItemStack(Items.STONE, 64));
        var stack = new net.minecraft.world.entity.item.ItemEntity(world, 8.5, 100, 8.5, new ItemStack(Items.DIRT, 7));
        stack.setNoPickUpDelay();
        stack.playerTouch(p);
        out.printf("partial %d %d%n", stack.getItem().getCount(), p.getMainHandItem().getCount());
        p.drop(false);
        p.getInventory().setItem(1, ItemStack.EMPTY);
        stack.playerTouch(p);
        world.setBlock(new BlockPos(8, 100, 9), Blocks.DIRT.defaultBlockState(), 2);
        p.gameMode.destroyBlock(new BlockPos(8, 100, 9));
        p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.APPLE));
        p.gameMode.useItem(p, world, p.getMainHandItem(), InteractionHand.MAIN_HAND);
        for (String command : List.of("xp add Tester 7", "experience add Tester 9 points",
                "xp set Tester 15 levels", "xp set Tester 36 points", "xp set Tester 37 points",
                "xp add Tester 2", "xp add Tester -3", "xp set Tester 30 levels",
                "xp add Tester -1 levels", "xp query Tester points", "xp query Tester levels")) {
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), command);
            experience(out, p, command);
        }
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
            "item replace entity Tester weapon.mainhand with iron_pickaxe[damage=5,enchantments={mending:1}]");
        new ExperienceOrb(world, p.position(), Vec3.ZERO, 6).playerTouch(p);
        experience(out, p, "repair");
        p.connection.handleClientCommand(new ServerboundClientCommandPacket(ServerboundClientCommandPacket.Action.REQUEST_STATS));
        out.println("before " + Objects.requireNonNull(client.statistics));
        server.getPlayerList().remove(p);
        client = new Client(world, profile);
        p = client.player;
        experience(out, p, "reconnect");
        p.kill(world);
        p = server.getPlayerList().respawn(p, false, Entity.RemovalReason.KILLED);
        experience(out, p, "death");
        for (int i = 0; i < 2; i++) {
            p.connection.handleClientCommand(new ServerboundClientCommandPacket(ServerboundClientCommandPacket.Action.REQUEST_STATS));
            out.println("packet " + Objects.requireNonNull(client.statistics));
            client.statistics = null;
        }
        server.getPlayerList().saveAll();
        out.println("json " + java.nio.file.Files.readString(Path.of("world/players/stats/" + profile.id() + ".json")));
    }

    static void dump(PrintWriter out, ServerPlayer p, String label) throws Exception {
        p.getStats().save();
        var text = java.nio.file.Files.readString(Path.of("world/players/stats/" + p.getUUID() + ".json"));
        out.println("case " + label + " " + text.replace("\n", "").replaceAll(" +", ""));
        out.flush();
    }

    static void actions(ServerLevel world, PrintWriter out) throws Exception {
        var client = new Client(world, "Tester");
        var p = client.player;
        for (int x = 0; x < 16; x++) for (int z = 0; z < 16; z++)
            world.setBlock(new BlockPos(x, 99, z), Blocks.STONE.defaultBlockState(), 2);
        client.reset(8.5, true);
        dump(out, p, "start");
        // Mine stone with an iron pickaxe.
        p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.IRON_PICKAXE));
        world.setBlock(new BlockPos(8, 100, 10), Blocks.STONE.defaultBlockState(), 2);
        p.gameMode.destroyBlock(new BlockPos(8, 100, 10));
        dump(out, p, "mine_pickaxe");
        // Mine stone by hand.
        p.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
        world.setBlock(new BlockPos(8, 100, 10), Blocks.STONE.defaultBlockState(), 2);
        p.gameMode.destroyBlock(new BlockPos(8, 100, 10));
        dump(out, p, "mine_hand");
        // Mine dirt with a pickaxe (not the correct tool, but drops anyway).
        p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.IRON_PICKAXE));
        world.setBlock(new BlockPos(8, 100, 10), Blocks.DIRT.defaultBlockState(), 2);
        p.gameMode.destroyBlock(new BlockPos(8, 100, 10));
        dump(out, p, "mine_dirt_pickaxe");
        // Break a nearly broken pickaxe.
        var worn = new ItemStack(Items.IRON_PICKAXE);
        worn.setDamageValue(worn.getMaxDamage() - 1);
        p.setItemInHand(InteractionHand.MAIN_HAND, worn);
        world.setBlock(new BlockPos(8, 100, 10), Blocks.STONE.defaultBlockState(), 2);
        p.gameMode.destroyBlock(new BlockPos(8, 100, 10));
        dump(out, p, "break_tool");
        var target = new BlockPos(8, 100, 10);
        for (var tool : List.of(Items.IRON_SWORD, Items.SHEARS, Items.STICK, Items.IRON_PICKAXE)) {
            p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(tool));
            world.setBlock(target, (tool == Items.IRON_PICKAXE ? Blocks.TORCH : Blocks.STONE).defaultBlockState(), 2);
            p.gameMode.destroyBlock(target);
            dump(out, p, "mine_" + BuiltInRegistries.ITEM.getKey(tool).getPath());
        }
        // Compare a charged sword hit with a stick.
        var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
        pig.setPos(8.5, 100, 9.5);
        world.addFreshEntity(pig);
        p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.IRON_SWORD));
        p.resetAttackStrengthTicker();
        for (int i = 0; i < 40; i++) client.step();
        p.attack(pig);
        dump(out, p, "hit_pig");
        var cow = EntityTypes.COW.create(world, EntitySpawnReason.COMMAND);
        cow.setPos(8.5, 100, 9.5);
        world.addFreshEntity(cow);
        p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.STICK));
        for (int i = 0; i < 20; i++) client.step();
        p.attack(cow);
        dump(out, p, "hit_stick");
        // Place a stone block.
        p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.STONE, 5));
        p.gameMode.useItemOn(p, world, p.getMainHandItem(), InteractionHand.MAIN_HAND,
            new BlockHitResult(new Vec3(5.5, 100, 5.5), net.minecraft.core.Direction.UP, new BlockPos(5, 99, 5), false));
        dump(out, p, "place_stone");
        for (var mode : List.of(GameType.SURVIVAL, GameType.CREATIVE)) {
            p.setGameMode(mode);
            // Pot a flower.
            world.setBlock(new BlockPos(3, 100, 3), Blocks.FLOWER_POT.defaultBlockState(), 2);
            p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.POPPY, 2));
            p.gameMode.useItemOn(p, world, p.getMainHandItem(), InteractionHand.MAIN_HAND,
                new BlockHitResult(new Vec3(3.5, 100.2, 3.5), net.minecraft.core.Direction.UP, new BlockPos(3, 100, 3), false));
            dump(out, p, mode.getName() + "_pot_flower");
            p.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
            p.gameMode.useItemOn(p, world, p.getMainHandItem(), InteractionHand.MAIN_HAND,
                new BlockHitResult(new Vec3(3.5, 100.2, 3.5), net.minecraft.core.Direction.UP, new BlockPos(3, 100, 3), false));
            dump(out, p, mode.getName() + "_unpot");
            // Food on a campfire.
            world.setBlock(new BlockPos(3, 100, 6), Blocks.CAMPFIRE.defaultBlockState(), 2);
            p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.BEEF, 2));
            p.gameMode.useItemOn(p, world, p.getMainHandItem(), InteractionHand.MAIN_HAND,
                new BlockHitResult(new Vec3(3.5, 100.4, 6.5), net.minecraft.core.Direction.UP, new BlockPos(3, 100, 6), false));
            dump(out, p, mode.getName() + "_campfire");
            // Water bucket into a cauldron.
            world.setBlock(new BlockPos(3, 100, 9), Blocks.CAULDRON.defaultBlockState(), 2);
            p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.WATER_BUCKET));
            p.gameMode.useItemOn(p, world, p.getMainHandItem(), InteractionHand.MAIN_HAND,
                new BlockHitResult(new Vec3(3.5, 101, 9.5), net.minecraft.core.Direction.UP, new BlockPos(3, 100, 9), false));
            dump(out, p, mode.getName() + "_cauldron_fill");
            var at = new BlockPos(4, 100, 9);
            var hit = new BlockHitResult(new Vec3(4.5, 101, 9.5), net.minecraft.core.Direction.UP, at, false);
            world.setBlock(at, Blocks.RESPAWN_ANCHOR.defaultBlockState(), 2);
            p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.GLOWSTONE, 2));
            p.gameMode.useItemOn(p, world, p.getMainHandItem(), InteractionHand.MAIN_HAND, hit);
            dump(out, p, mode.getName() + "_anchor");
            world.setBlock(at, Blocks.COMPOSTER.defaultBlockState(), 2);
            p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.PUMPKIN_PIE, 2));
            p.gameMode.useItemOn(p, world, p.getMainHandItem(), InteractionHand.MAIN_HAND, hit);
            dump(out, p, mode.getName() + "_composter");
            world.setBlock(at, Blocks.BEEHIVE.defaultBlockState().setValue(BeehiveBlock.HONEY_LEVEL, 5), 2);
            p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.SHEARS));
            p.gameMode.useItemOn(p, world, p.getMainHandItem(), InteractionHand.MAIN_HAND, hit);
            dump(out, p, mode.getName() + "_hive_shears");
        }
        p.setGameMode(GameType.SURVIVAL);
        var note = new BlockPos(6, 100, 4);
        world.setBlock(note, Blocks.NOTE_BLOCK.defaultBlockState(), 2);
        p.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
        p.gameMode.useItemOn(p, world, p.getMainHandItem(), InteractionHand.MAIN_HAND,
            new BlockHitResult(Vec3.atCenterOf(note), net.minecraft.core.Direction.UP, note, false));
        dump(out, p, "tune");
        // Till dirt with a hoe.
        world.setBlock(new BlockPos(6, 99, 3), Blocks.DIRT.defaultBlockState(), 2);
        p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.IRON_HOE));
        p.gameMode.useItemOn(p, world, p.getMainHandItem(), InteractionHand.MAIN_HAND,
            new BlockHitResult(new Vec3(6.5, 100, 3.5), net.minecraft.core.Direction.UP, new BlockPos(6, 99, 3), false));
        dump(out, p, "till");
        // Throw a snowball.
        p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.SNOWBALL, 4));
        p.gameMode.useItem(p, world, p.getMainHandItem(), InteractionHand.MAIN_HAND);
        dump(out, p, "snowball");
        // Drop a whole stack with the drop key.
        p.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.COBBLESTONE, 20));
        p.drop(true);
        dump(out, p, "drop_stack");
        // Shift-craft planks from two logs in the 2x2 grid.
        p.getInventory().clearContent();
        var menu = p.inventoryMenu;
        menu.setCarried(new ItemStack(Items.OAK_LOG, 2));
        menu.clicked(1, 0, ContainerInput.PICKUP, p);
        menu.clicked(0, 0, ContainerInput.QUICK_MOVE, p);
        dump(out, p, "shift_craft");
        // Take one craft by a normal click.
        menu.setCarried(new ItemStack(Items.OAK_LOG, 1));
        menu.clicked(1, 0, ContainerInput.PICKUP, p);
        menu.clicked(0, 0, ContainerInput.PICKUP, p);
        dump(out, p, "click_craft");
        menu.setCarried(ItemStack.EMPTY);
        // Movement.
        client.reset(8.5, true);
        p.setSprinting(true);
        client.move(100, 9.5, true);
        dump(out, p, "sprint");
        p.setSprinting(false);
        client.shift(true);
        client.step();
        client.step();
        client.move(100, 10.0, true);
        client.shift(false);
        dump(out, p, "crouch");
        p.getAbilities().mayfly = true;
        p.getAbilities().flying = true;
        p.onUpdateAbilities();
        client.move(101.0, 10.2, false);
        dump(out, p, "fly_small");
        client.move(102.0, 10.6, false);
        dump(out, p, "fly_vertical");
        client.move(102.0, 11.6, false);
        dump(out, p, "fly_horizontal");
        p.getAbilities().flying = false;
        p.getAbilities().mayfly = false;
        p.onUpdateAbilities();
        client.reset(8.5, true);
        for (int y = 100; y <= 101; y++) {
            world.setBlock(new BlockPos(8, y, 9), Blocks.STONE.defaultBlockState(), 2);
            world.setBlock(new BlockPos(8, y, 8), Blocks.LADDER.defaultBlockState(), 2);
        }
        client.step();
        p.setOnGround(false);
        client.move(100.6, 8.5, false);
        dump(out, p, "climb");

        var feet = new BlockPos(8, 100, 8);
        for (String mode : List.of("wade", "underwater", "swim", "glide", "fall")) {
            for (int y = 0; y < 2; y++) for (int z = 0; z < 3; z++) {
                boolean wet = mode.equals("swim") || mode.equals("underwater") || (mode.equals("wade") && y == 0);
                world.setBlock(feet.above(y).south(z), (wet ? Blocks.WATER : Blocks.AIR).defaultBlockState(), 2);
            }
            client.reset(8.5, false);
            p.setSprinting(mode.equals("swim"));
            if (mode.equals("glide")) {
                p.setPos(8.5, 105, 8.5);
                client.step();
                p.setOnGround(false);
                p.setItemSlot(EquipmentSlot.CHEST, new ItemStack(Items.ELYTRA));
                client.glide();
            }
            for (int i = 0; i < 3; i++) client.step();
            if (mode.equals("fall")) {
                p.setPos(8.5, 104, 8.5);
                for (int i = 0; i < 22; i++) client.step();
                p.setOnGround(false);
                p.fallDistance = 0;
                p.setDeltaMovement(Vec3.ZERO);
                double speed = 0;
                for (double y = 104; y > 100;) {
                    speed = (speed - 0.08) * 0.98;
                    y = Math.max(100, y + speed);
                    client.move(y, 8.5, y == 100);
                    client.step();
                }
            } else if (mode.equals("glide")) client.move(104.7, 8.9, false);
            else client.move(100.3, 8.9, false);
            dump(out, p, mode);
            if (mode.equals("underwater")) {
                client.move(100.7, 9.2, false);
                dump(out, p, "surface");
                client.step();
                client.move(100.1, 9.5, false);
                dump(out, p, "dive");
            }
        }
        client.reset(8.5, true);
        var horse = EntityTypes.SKELETON_HORSE.create(world, EntitySpawnReason.COMMAND);
        horse.setPos(8.5, 100, 8.5);
        world.addFreshEntity(horse);
        p.startRiding(horse, true, false);
        horse.positionRider(p);
        client.step();
        dump(out, p, "mounted");
        horse.setPos(8.5, 100.3, 8.9);
        p.rideTick();
        client.step();
        dump(out, p, "ride");
        p.stopRiding();
        client.reset(8.5, true);
        // Kill a pig with a player attack source.
        var pig2 = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
        pig2.setPos(9.5, 100, 9.5);
        world.addFreshEntity(pig2);
        pig2.hurtServer(world, world.damageSources().playerAttack(p), 100);
        dump(out, p, "kill_pig_source");
        // Trade with a villager.
        p.getInventory().clearContent();
        var villager = EntityTypes.VILLAGER.create(world, EntitySpawnReason.COMMAND);
        villager.setPos(10.5, 100, 10.5);
        world.addFreshEntity(villager);
        villager.getOffers().clear();
        villager.getOffers().add(new net.minecraft.world.item.trading.MerchantOffer(
            new net.minecraft.world.item.trading.ItemCost(Items.EMERALD, 1), new ItemStack(Items.BREAD, 6), 10, 1, 0.05f));
        villager.setTradingPlayer(p);
        var trade = new net.minecraft.world.inventory.MerchantMenu(1, p.getInventory(), villager);
        p.containerMenu = trade;
        trade.setCarried(new ItemStack(Items.EMERALD, 2));
        trade.clicked(0, 0, ContainerInput.PICKUP, p);
        trade.setSelectionHint(0);
        trade.slotsChanged(null);
        trade.clicked(2, 0, ContainerInput.QUICK_MOVE, p);
        dump(out, p, "trade");
        trade.removed(p);
        villager.setTradingPlayer(null);
        // Stonecutter.
        p.getInventory().clearContent();
        world.setBlock(new BlockPos(12, 100, 12), Blocks.STONECUTTER.defaultBlockState(), 2);
        var cutter = new net.minecraft.world.inventory.StonecutterMenu(2, p.getInventory(),
            net.minecraft.world.inventory.ContainerLevelAccess.create(world, new BlockPos(12, 100, 12)));
        p.containerMenu = cutter;
        cutter.setCarried(new ItemStack(Items.STONE, 1));
        cutter.clicked(0, 0, ContainerInput.PICKUP, p);
        cutter.clickMenuButton(p, 0);
        cutter.clicked(1, 0, ContainerInput.QUICK_MOVE, p);
        dump(out, p, "stonecutter");
        cutter.setCarried(new ItemStack(Items.STONE, 2));
        cutter.clicked(0, 0, ContainerInput.PICKUP, p);
        cutter.clickMenuButton(p, 0);
        cutter.clicked(1, 0, ContainerInput.PICKUP, p);
        dump(out, p, "stonecutter_click");
        cutter.removed(p);
        // Anvil rename.
        p.getInventory().clearContent();
        p.experienceLevel = 30;
        world.setBlock(new BlockPos(12, 100, 13), Blocks.ANVIL.defaultBlockState(), 2);
        var anvil = new net.minecraft.world.inventory.AnvilMenu(3, p.getInventory(),
            net.minecraft.world.inventory.ContainerLevelAccess.create(world, new BlockPos(12, 100, 13)));
        p.containerMenu = anvil;
        anvil.setCarried(new ItemStack(Items.IRON_SWORD, 1));
        anvil.clicked(0, 0, ContainerInput.PICKUP, p);
        anvil.setItemName("Blade");
        anvil.clicked(2, 0, ContainerInput.QUICK_MOVE, p);
        dump(out, p, "anvil");
        anvil.removed(p);
        p.containerMenu = p.inventoryMenu;
        // A zombie kills the player.
        var zombie = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
        zombie.setPos(12.5, 100, 8.5);
        world.addFreshEntity(zombie);
        p.hurtServer(world, world.damageSources().mobAttack(zombie), 3);
        dump(out, p, "zombie_hit");
        p.hurtServer(world, world.damageSources().mobAttack(zombie), 100);
        dump(out, p, "zombie_kill");
        var other = new Client(world, "Other");
        other.reset(8.5, true);
        other.player.hurtServer(world, world.damageSources().mobAttack(zombie), 3);
        other.player.setInvulnerableTime(0);
        other.player.hurtServer(world, world.damageSources().fall(), 100);
        dump(out, other.player, "assisted_fall");
    }

    static void experience(PrintWriter out, ServerPlayer player, String action) {
        out.printf("xp %d %d %s %d %d %s%n", player.experienceLevel, player.totalExperience,
            player.experienceProgress, (int)(player.experienceProgress * player.getXpNeededForNextLevel()),
            player.getMainHandItem().getDamageValue(), action);
    }

    static void scaffolding(ServerLevel world, Client pilot, Client observer, ServerEntity tracker,
                            PrintWriter out, BlockPos feet) {
        var p = pilot.player;
        world.setBlock(feet.below(), Blocks.STONE.defaultBlockState(), 2);
        for (int i = 0; i < 4; i++) world.setBlock(feet.south().above(i), Blocks.SCAFFOLDING.defaultBlockState(), 2);
        pilot.reset(8.5, true);
        pilot.move(100, 8.75, true);
        out.printf("scaffold walk %s %s%n", pilot.correction != null, p.getZ());
        for (int i = 0; i < 4; i++) {
            world.setBlock(feet.south().above(i), Blocks.AIR.defaultBlockState(), 2);
            world.setBlock(feet.above(i), Blocks.SCAFFOLDING.defaultBlockState(), 2);
        }
        pilot.reset(8.5, true);
        for (int i = 0; i < 3; i++) pilot.step();
        tracker.sendChanges();
        out.printf("scaffold inside %d %s%n", observer.pose, p.getBbHeight());
        int corrections = 0;
        for (int i = 0; i < 12; i++) {
            pilot.move(p.getY() + 0.15, 8.5, false);
            if (pilot.correction != null) {
                corrections++;
                pilot.ack();
            }
            pilot.step();
        }
        out.printf("scaffold climb %d %s%n", corrections, p.getY());
        pilot.reset(8.5, true);
        p.setPos(8.5, 104, 8.5);
        p.setOldPosAndRot();
        pilot.shift(true);
        pilot.step();
        pilot.move(103.85, 8.5, false);
        out.printf("scaffold descend %s %s%n", pilot.correction != null, p.getY());
        pilot.shift(false);
        for (int i = -1; i < 4; i++) world.setBlock(feet.above(i), Blocks.AIR.defaultBlockState(), 2);

        // Sample the two blocks whose collision boxes depend on the player.
        var base = Blocks.SCAFFOLDING.defaultBlockState().setValue(ScaffoldingBlock.BOTTOM, true);
        for (String name : List.of("base", "supported", "powder", "boots")) {
            var state = switch (name) {
                case "base" -> base.setValue(ScaffoldingBlock.DISTANCE, 1);
                case "supported" -> base.setValue(ScaffoldingBlock.DISTANCE, 0);
                default -> Blocks.POWDER_SNOW.defaultBlockState();
            };
            p.setItemSlot(EquipmentSlot.FEET, name.equals("boots") ? new ItemStack(Items.LEATHER_BOOTS) : ItemStack.EMPTY);
            for (boolean sneak : List.of(false, true)) {
                p.setShiftKeyDown(sneak);
                for (double y : List.of(99.9, 100., 100.125, 100.5, 101.)) {
                    p.setPos(8.5, y, 8.5);
                    for (double fall : List.of(0., 2.5, 2.51)) {
                        p.fallDistance = fall;
                        var shape = state.getCollisionShape(world, feet, CollisionContext.of(p));
                        out.printf("support %s %s %s %s %s%n", name, sneak, y, fall,
                            shape.isEmpty() ? 0. : shape.bounds().maxY);
                    }
                }
            }
        }
        p.setShiftKeyDown(false);
        p.setItemSlot(EquipmentSlot.FEET, ItemStack.EMPTY);
    }

    static void hunger(ServerLevel world, PrintWriter out) {
        var server = world.getServer();
        var feet = new BlockPos(8, 100, 8);
        for (int x = 0; x < 16; x++) for (int z = 0; z < 16; z++)
            for (int y = 90; y < 100; y++) world.setBlock(new BlockPos(x, y, z), Blocks.STONE.defaultBlockState(), 2);
        var pilot = new Client(world, "Eater");
        var observer = new Client(world, "Viewer");
        var p = pilot.player;
        observer.reset(7, true);
        server.setDifficulty(Difficulty.NORMAL, true);
        world.getGameRules().set(GameRules.NATURAL_HEALTH_REGENERATION, false, server);
        pilot.reset(8, true);
        var food = p.getFoodData();
        food.setFoodLevel(10);
        food.setSaturation(0);
        for (String action : List.of("walk", "sprint", "jump", "land", "sprint_jump", "land",
                "wade", "swim", "damage", "attack", "cake")) {
            boolean water = action.equals("wade") || action.equals("swim");
            for (int y = 0; y < 2; y++) for (int z = 0; z <= 4; z++)
                world.setBlock(feet.above(y).south(z), (water && (y == 0 || action.equals("swim"))
                    ? Blocks.WATER : Blocks.AIR).defaultBlockState(), 2);
            if (action.endsWith("jump")) {
                for (int i = 0; i < 12; i++) pilot.step();
                p.setOnGround(true);
            }
            p.setSprinting(action.startsWith("sprint") || action.equals("swim"));
            pilot.step();
            if (action.endsWith("jump")) p.setOnGround(true);
            if (action.equals("wade")) p.setOnGround(false);
            switch (action) {
                case "damage" -> p.hurtServer(world, p.damageSources().playerAttack(observer.player), 2);
                case "attack" -> p.attack(observer.player);
                case "cake" -> {
                    world.setBlock(feet, Blocks.CAKE.defaultBlockState(), 2);
                    world.getBlockState(feet).useWithoutItem(world, p, new BlockHitResult(
                        Vec3.atCenterOf(feet), net.minecraft.core.Direction.UP, feet, false));
                    world.setBlock(feet, Blocks.AIR.defaultBlockState(), 2);
                }
                default -> {
                    double y = action.endsWith("jump") ? 100.42 : action.equals("wade") ? 100.25 : water ? 100.5 : 100;
                    pilot.move(y, p.getZ() + 0.287, y == 100);
                    if (pilot.correction != null) throw new IllegalStateException(action);
                }
            }
            vitals(out, action, p);
        }
        for (var difficulty : Difficulty.values()) {
            server.setDifficulty(difficulty, true);
            for (boolean regen : List.of(false, true)) {
                world.getGameRules().set(GameRules.NATURAL_HEALTH_REGENERATION, regen, server);
                for (int initial : List.of(0, 18, 20)) {
                    var c = new Client(world, "Clock" + difficulty.getId() + regen + initial);
                    var player = c.player;
                    player.setPos(8, 100, 8);
                    player.setHealth(initial == 0 && difficulty.getId() >= 2 ? 2 : 11);
                    player.getFoodData().setFoodLevel(initial);
                    player.getFoodData().setSaturation(initial == 20 ? 5 : 0);
                    out.printf("clock %d %b %d %s%n", difficulty.getId(), regen, initial, player.getHealth());
                    for (int t = 1; t <= 160 && player.isAlive(); t++) {
                        world.tickNonPassenger(player);
                        player.doTick();
                        vitals(out, "tick", player);
                    }
                    server.getPlayerList().remove(player);
                }
            }
        }
        server.setDifficulty(Difficulty.NORMAL, true);
        double firstOffset = 0;
        for (String name : List.of("full", "interrupt", "milk_bucket", "honey_bottle", "potion",
                "mushroom_stew", "ominous_bottle", "strong", "weaker", "stronger", "combined", "chorus_fruit", "border", "ridden", "blocked", "roof")) {
            pilot.reset(8, true);
            p.removeAllEffects();
            if (name.equals("blocked")) {
                for (int x = 0; x < 16; x++) for (int z = 0; z < 16; z++)
                    world.setBlock(new BlockPos(x, 100, z), Blocks.WATER.defaultBlockState(), 2);
            }
            var held = new ItemStack(switch (name) {
                case "full" -> Items.APPLE;
                case "milk_bucket", "interrupt" -> Items.MILK_BUCKET;
                case "honey_bottle" -> Items.HONEY_BOTTLE;
                case "potion" -> Items.POTION;
                case "mushroom_stew" -> Items.MUSHROOM_STEW;
                case "strong", "weaker", "stronger", "ominous_bottle" -> Items.OMINOUS_BOTTLE;
                default -> Items.CHORUS_FRUIT;
            });
            if (name.equals("weaker") || name.equals("stronger"))
                p.addEffect(new MobEffectInstance(MobEffects.BAD_OMEN, 150032, name.equals("weaker") ? 4 : 0));
            if (name.equals("combined")) {
                var ops = world.registryAccess().createSerializationContext(com.mojang.serialization.JsonOps.INSTANCE);
                held = ItemStack.CODEC.parse(ops, com.google.gson.JsonParser.parseString("""
                    {"id":"minecraft:potion","components":{
                      "minecraft:potion_contents":{"potion":"minecraft:swiftness"},
                      "minecraft:suspicious_stew_effects":[{"id":"minecraft:poison","duration":300}],
                      "minecraft:consumable":{"consume_seconds":1.8,"sound":"minecraft:entity.generic.eat","on_consume_effects":[{"type":"minecraft:clear_all_effects"}]},
                      "minecraft:use_cooldown":{"seconds":2,"cooldown_group":"probe:shared"}}}
                    """)).getOrThrow();
            }
            if (name.equals("border")) {
                int edge = -29999984;
                world.getChunk(edge >> 4, 0);
                for (int x = edge; x < edge + 16; x++) for (int z = 0; z < 16; z++)
                    for (int y = 90; y < 100; y++) world.setBlock(new BlockPos(x,y,z), Blocks.STONE.defaultBlockState(), 2);
                p.setPos(edge + 1.5, 100, 8);
                observer.player.setPos(edge + 1.5, 100, 7);
            }
            if (name.equals("blocked") || name.equals("ridden")) {
                observer.reset(7, true);
                var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
                pig.setPos(8.5, 100, 8);
                pig.setYRot(90);
                if (!p.startRiding(pig, true, false)) throw new IllegalStateException("Missing seat");
                pig.positionRider(p);
            }
            if (name.equals("roof")) {
                world = server.getLevel(net.minecraft.world.level.Level.NETHER);
                world.getChunk(0,0);
                for (int x = 0; x < 16; x++) for (int z = 0; z < 16; z++)
                    for (int y = 110; y <= 127; y++) world.setBlock(new BlockPos(x,y,z), Blocks.BEDROCK.defaultBlockState(), 2);
                p.teleportTo(world, 8.5, 128, 8, Set.of(), 0, 0, true);
                pilot.ack();
            }
            if (name.equals("strong") || name.equals("stronger")) held.set(DataComponents.OMINOUS_BOTTLE_AMPLIFIER, new OminousBottleAmplifier(4));
            if (name.equals("potion")) held.set(DataComponents.POTION_CONTENTS, new PotionContents(Potions.SWIFTNESS));
            if (name.equals("milk_bucket") || name.equals("interrupt") || name.equals("honey_bottle")) {
                p.addEffect(new MobEffectInstance(MobEffects.POISON, 300));
                p.addEffect(new MobEffectInstance(MobEffects.SPEED, 300));
            }
            var sharedCooldown = held.get(DataComponents.USE_COOLDOWN);
            p.setItemInHand(InteractionHand.MAIN_HAND, held);
            food.setFoodLevel(name.equals("mushroom_stew") ? 10 : 20);
            food.setSaturation(0);
            pilot.events.clear();
            observer.events.clear();
            p.gameMode.useItem(p, world, held, InteractionHand.MAIN_HAND);
            int ticks = 0;
            while (p.isUsingItem() && ++ticks <= 45) {
                pilot.useTick = observer.useTick = ticks;
                if (ticks == 32) p.getRandom().setSeed(name.equals("ridden") ? 1 : 42);
                if (name.equals("interrupt") && ticks == 12) p.releaseUsingItem();
                pilot.step();
            }
            // Stew draws the same eating particles and sounds but no teleport offsets.
            if (name.equals("mushroom_stew")) firstOffset = p.getRandom().nextDouble();
            if (List.of("ridden", "blocked", "border", "roof", "chorus_fruit").contains(name)) {
                double after = p.getRandom().nextDouble();
                var random = new Random(42);
                double x = random.nextDouble();
                int skipped = 0;
                while (x != firstOffset && skipped++ < 256) x = random.nextDouble();
                if (x != firstOffset) throw new IllegalStateException("Cannot align eating draws");
                // Seed 1 lands on the first attempt, before the dismount changes the origin.
                if (name.equals("ridden")) {
                    random.setSeed(1);
                    for (int i = 0; i <= skipped; i++) x = random.nextDouble();
                }
                for (int i = 0; x != after; i++) {
                    if (i > 64) throw new IllegalStateException("Cannot align teleport draws");
                    out.printf("attempt %s %s %s%n", x, random.nextDouble(), random.nextDouble());
                    x = random.nextDouble();
                }
            }
            var destination = pilot.correction == null ? p.position() : pilot.correction.change().position();
            var omen = p.getEffect(MobEffects.BAD_OMEN);
            out.printf("use %s %d %s %d %s %b %b %d %d %s %s %s %s %s %b %b %b%n", name, ticks,
                BuiltInRegistries.ITEM.getKey(p.getMainHandItem().getItem()).getPath(),
                food.getFoodLevel(), food.getSaturationLevel(), p.hasEffect(MobEffects.POISON),
                p.hasEffect(MobEffects.SPEED), omen == null ? -1 : omen.getAmplifier(),
                omen == null ? 0 : omen.getDuration(), destination.x, destination.y, destination.z,
                String.join(",", pilot.events), String.join(",", observer.events), omen != null && omen.isVisible(), omen != null && omen.showIcon(), p.isPassenger());
            if (name.equals("combined")) {
                var shared = new ItemStack(Items.ENDER_PEARL);
                shared.set(DataComponents.USE_COOLDOWN, Objects.requireNonNull(sharedCooldown));
                var timers = p.getCooldowns();
                var wind = new ItemStack(Items.WIND_CHARGE);
                timers.addCooldown(wind, 10);
                out.printf("groups %b %b %b%n", timers.isOnCooldown(shared), timers.isOnCooldown(wind),
                    timers.isOnCooldown(new ItemStack(Items.ENDER_PEARL)));
            }
            pilot.ack();
            for (int i = 1; i <= 22; i++) {
                pilot.useTick = i;
                pilot.step();
            }
            if (List.of("chorus_fruit", "border", "ridden", "blocked").contains(name)) out.println("expiry " + pilot.events.getLast());
        }
        server.getPlayerList().remove(p);
        server.getPlayerList().remove(observer.player);
    }

    /** One course for a client that holds jump. The trace carries every packet, so the replay needs no client. */
    record Course(String name, String mode, boolean sprint, int boost, String floor, String fill, int depth,
                  int ceiling, int step, String timing) {
        Course(String name, boolean sprint) { this(name, "survival", sprint, 0, "stone", "air", 1, 0, 0, "steady"); }
        Course mode(String to) { return new Course(name, to, sprint, boost, floor, fill, depth, ceiling, step, timing); }
        Course boost(int to) { return new Course(name, mode, sprint, to, floor, fill, depth, ceiling, step, timing); }
        Course floor(String to) { return new Course(name, mode, sprint, boost, to, fill, depth, ceiling, step, timing); }
        Course fill(String to, int deep) { return new Course(name, mode, sprint, boost, floor, to, deep, ceiling, step, timing); }
        Course ceiling(int to) { return new Course(name, mode, sprint, boost, floor, fill, depth, to, step, timing); }
        Course step(int to) { return new Course(name, mode, sprint, boost, floor, fill, depth, ceiling, to, timing); }
        Course timing(String to) { return new Course(name, mode, sprint, boost, floor, fill, depth, ceiling, step, to); }
        double ground(double z) {
            if (step > 0 && z + 0.3 > step) return 101;
            return floor.equals("soul_sand") ? 99.875 : floor.equals("honey_block") ? 99.9375 : 100;
        }
    }

    static void jumps(ServerLevel world, PrintWriter out) {
        world.getGameRules().set(GameRules.NATURAL_HEALTH_REGENERATION, false, world.getServer());
        world.getServer().setDifficulty(Difficulty.NORMAL, true);
        var courses = new ArrayList<Course>();
        for (boolean sprint : List.of(false, true)) {
            String pace = sprint ? "sprint" : "walk";
            var base = new Course(pace, sprint);
            courses.add(base);
            for (String timing : List.of("paired", "late", "snap", "slab"))
                courses.add(new Course(pace + "_" + timing, sprint).timing(timing));
            courses.add(new Course(pace + "_step", sprint).step(4));
            courses.add(new Course(pace + "_ceiling", sprint).ceiling(102));
            courses.add(new Course(pace + "_ceiling_paired", sprint).ceiling(102).timing("paired"));
            courses.add(new Course(pace + "_boost", sprint).boost(2));
            courses.add(new Course(pace + "_boost_ceiling", sprint).boost(2).ceiling(102));
            for (String floor : List.of("slime_block", "honey_block", "soul_sand"))
                courses.add(new Course(pace + "_" + floor, sprint).floor(floor));
            courses.add(new Course(pace + "_creative", sprint).mode("creative"));
            courses.add(new Course(pace + "_puddle", sprint).fill("water", 1));
            for (String fluid : List.of("water", "lava"))
                courses.add(new Course(pace + "_" + fluid, sprint).fill(fluid, 4).timing("rise"));
            courses.add(new Course(pace + "_ladder", sprint).fill("ladder", 4).timing("rise"));
            courses.add(new Course(pace + "_powder", sprint).fill("powder_snow", 4).timing("rise"));
            courses.add(new Course(pace + "_flying", sprint).mode("creative").timing("fly"));
            courses.add(new Course(pace + "_spectator", sprint).mode("spectator").timing("fly"));
            courses.add(new Course(pace + "_riding", sprint).timing("ride"));
            courses.add(new Course(pace + "_gliding", sprint).timing("glide"));
        }
        for (var c : courses) jumps(world, out, c);
    }

    static void jumps(ServerLevel world, PrintWriter out, Course c) {
        // Clear first, or lava placed beside the last course's water would harden.
        for (boolean clear : List.of(true, false))
        for (int z = 0; z < 16; z++) for (int x = 6; x < 11; x++) for (int y = 99; y < 106; y++) {
            String block = clear ? "air" : y == 99 ? c.floor : y == c.ceiling || y == 100 && c.step > 0 && z >= c.step ? "stone"
                : y < 100 + c.depth ? c.fill : "air";
            world.setBlock(new BlockPos(x, y, z), BuiltInRegistries.BLOCK.getValue(
                net.minecraft.resources.Identifier.withDefaultNamespace(block)).defaultBlockState(), 18);
        }
        var client = new Client(world, c.name);
        var p = client.player;
        p.setGameMode(GameType.byName(c.mode));
        // Lava would add the exhaustion of its damage.
        if (c.fill.equals("lava")) p.addEffect(new net.minecraft.world.effect.MobEffectInstance(MobEffects.FIRE_RESISTANCE, 9999));
        client.reset(1.5, true);
        if (c.boost > 0) p.addEffect(new net.minecraft.world.effect.MobEffectInstance(MobEffects.JUMP_BOOST, 9999, c.boost - 1));
        if (c.timing.equals("glide")) p.setItemSlot(EquipmentSlot.CHEST, new ItemStack(Items.ELYTRA));
        out.printf("case %s %s %b %d %s %s %d %d %d %s%n", c.name, c.mode, c.sprint, c.boost, c.floor, c.fill,
            c.depth, c.ceiling, c.step, c.timing);
        for (int i = 0; i < 4; i++) {
            tick(out, client);
            if (!c.mode.equals("spectator")) move(out, client, c.ground(1.5), 1.5, true);
        }
        p.setSprinting(c.sprint);
        if (c.timing.equals("ride")) {
            var pig = net.minecraft.world.entity.EntityTypes.PIG.create(world, net.minecraft.world.entity.EntitySpawnReason.COMMAND);
            pig.setNoAi(true);
            pig.setPos(8.5, 100, 1.5);
            world.addFreshEntity(pig);
            if (!p.startRiding(pig, true, true)) throw new IllegalStateException("riding");
        }
        double pace = c.sprint ? 0.28 : 0.21, y = c.ground(1.5), z = 1.5;
        var path = new ArrayList<double[]>();
        switch (c.timing) {
            // The old hunger plot: back on the floor one tick after takeoff.
            case "snap" -> {
                for (int i = 0; i < 6; i++) path.add(new double[]{i % 2 == 0 ? 100.42 : 100, z += pace, i % 2});
            }
            // Walking up and down half a block never leaves the ground.
            case "slab" -> {
                for (int i = 0; i < 6; i++) path.add(new double[]{i % 2 == 0 ? 100.5 : 100, z, 1});
            }
            // Swim up from the floor or climb for six ticks, then let go and sink back.
            case "rise" -> {
                double drag = switch (c.fill) { case "water" -> 0.8; case "lava" -> 0.5; default -> 0; };
                double sink = c.fill.equals("water") ? 0.005 : 0.02;
                for (int rise = 0; rise < 2; rise++) {
                    double vy = 0;
                    for (int i = 0; i < 6 || y > 100; i++) {
                        if (drag == 0) vy = i < 6 ? 0.1176 : -0.15;
                        else if (i < 6) vy += 0.04;
                        y = Math.max(100, y + vy);
                        vy = vy * drag - sink;
                        path.add(new double[]{y, z, y == 100 ? 1 : 0});
                    }
                }
            }
            case "ride" -> {
                for (int i = 0; i < 12; i++) path.add(new double[]{100 + i % 6 * 0.1, z, i % 6 == 0 ? 1 : 0});
            }
            // Jump, open the wings or start flying near the top, land, then jump again at once.
            case "glide", "fly" -> {
                for (double h : new double[]{100.42, 100.7532, 101.0013, 100.9, 100.75, 100.6, 100.4, 100.2, 100,
                        100.42, 100.7532, 101.0013, 101.1661, 101.2492, 101.2522, 101.1768, 101.0244, 100.7967, 100.4952, 100.1213,
                        100, 100.42, 100.7532})
                    path.add(new double[]{h, z += pace, h == 100 ? 1 : 0});
            }
            default -> {
                // Gravity 0.08 then drag 0.98, with a new jump on the tick after each landing.
                double vy = 0, power = (0.42F + 0.1F * c.boost) * (c.floor.equals("honey_block") ? 0.5 : 1);
                boolean grounded = true;
                for (int jump = 0; jump < 3 || !grounded; ) {
                    if (grounded) { vy = Math.max(vy, power); jump++; }
                    double next = z + pace;
                    if (y >= c.ground(next)) z = next;
                    y += vy;
                    if (c.ceiling > 0 && y > c.ceiling - 1.8) { y = c.ceiling - 1.8; vy = 0; }
                    grounded = y <= c.ground(z);
                    if (grounded) {
                        y = c.ground(z);
                        vy = c.floor.equals("slime_block") ? -vy : 0;
                    }
                    vy = (vy - 0.08) * 0.98;
                    path.add(new double[]{y, z, grounded ? 1 : 0});
                }
            }
        }
        for (int i = 0; i < path.size(); i++) {
            // Two client ticks in one server tick, or a server tick with no packet from the client.
            if (!c.timing.equals("paired") || i % 2 == 0) tick(out, client);
            if (c.timing.equals("late") && i % 3 == 0) tick(out, client);
            if (c.timing.equals("glide") && i == 3) {
                client.glide();
                out.println("glide " + p.isFallFlying());
            }
            if (c.timing.equals("fly") && i == 3) fly(out, client, true);
            double[] at = path.get(i);
            move(out, client, at[0], at[1], at[2] == 1);
            // The client stops flying when it lands.
            if (c.timing.equals("fly") && i == 8 && !c.mode.equals("spectator")) fly(out, client, false);
        }
        tick(out, client);
        if (p.getVehicle() != null) p.getVehicle().discard();
        world.getServer().getPlayerList().remove(p);
    }

    static void fly(PrintWriter out, Client client, boolean flying) {
        var abilities = new net.minecraft.world.entity.player.Abilities();
        abilities.flying = flying;
        client.player.connection.handlePlayerAbilities(new net.minecraft.network.protocol.game.ServerboundPlayerAbilitiesPacket(abilities));
        out.println("fly " + client.player.getAbilities().flying);
    }

    static void tick(PrintWriter out, Client client) {
        client.step();
        out.println("tick " + client.player.onGround());
    }

    static void move(PrintWriter out, Client client, double y, double z, boolean ground) {
        client.move(y, z, ground);
        boolean corrected = client.correction != null;
        client.ack();
        var p = client.player;
        var output = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
            net.minecraft.util.ProblemReporter.DISCARDING, p.registryAccess());
        p.getFoodData().addAdditionalSaveData(output);
        out.printf("move %s %s %b %b %d %s%n", y, z, ground, corrected,
            p.getStats().getValue(net.minecraft.stats.Stats.CUSTOM.get(net.minecraft.stats.Stats.JUMP)),
            output.buildResult().getFloatOr("foodExhaustionLevel", 0));
    }

    static void vitals(PrintWriter out, String action, ServerPlayer player) {
        var output = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
            net.minecraft.util.ProblemReporter.DISCARDING, player.registryAccess());
        var food = player.getFoodData();
        food.addAdditionalSaveData(output);
        out.printf("%s %s %d %s %s%n", action, player.getHealth(), food.getFoodLevel(),
            food.getSaturationLevel(), output.buildResult().getFloatOr("foodExhaustionLevel", 0));
    }

    static void record(ServerLevel world, PrintWriter out) {
        var pilot = new Client(world, "Pilot");
        var observer = new Client(world, "Viewer");
        var p = pilot.player;
        observer.reset(2.5, true);
        var tracker = new ServerEntity(world, p, UpdateInterval.periodic(1), true, observer);
        var floor = new BlockPos(8, 99, 8);
        var obstacle = new BlockPos(8, 100, 9);
        var feet = floor.above();
        world.setBlockAndUpdate(floor, Blocks.STONE.defaultBlockState());
        for (String name : List.of("clear", "fast", "unchecked", "wall", "through", "offwall", "slab",
                "jump", "edge", "ladder", "vine", "web", "berry", "powder", "soul", "honey", "slime")) {
            boolean checks = !name.equals("unchecked") && !name.equals("offwall");
            world.getGameRules().set(GameRules.PLAYER_MOVEMENT_CHECK, checks, world.getServer());
            var block = switch (name) {
                case "wall", "through", "offwall" -> Blocks.STONE;
                case "slab" -> Blocks.STONE_SLAB;
                default -> Blocks.AIR;
            };
            world.setBlock(obstacle, block.defaultBlockState(), 2);
            var cover = switch (name) {
                case "ladder" -> Blocks.LADDER;
                case "vine" -> Blocks.VINE;
                case "web" -> Blocks.COBWEB;
                case "berry" -> Blocks.SWEET_BERRY_BUSH;
                case "powder" -> Blocks.POWDER_SNOW;
                default -> Blocks.AIR;
            };
            var soil = switch (name) {
                case "soul" -> Blocks.SOUL_SAND;
                case "honey" -> Blocks.HONEY_BLOCK;
                case "slime" -> Blocks.SLIME_BLOCK;
                default -> Blocks.STONE;
            };
            world.setBlock(floor, soil.defaultBlockState(), 2);
            world.setBlock(feet, cover.defaultBlockState(), 2);
            pilot.reset(8.5, true);
            pilot.shift(name.equals("edge"));
            double z = switch (name) {
                case "fast", "unchecked" -> 19;
                case "through" -> 10.5;
                case "jump", "ladder", "vine" -> 8.5;
                default -> 9.5;
            };
            double y = switch (name) {
                case "jump" -> 100.42;
                case "ladder", "vine" -> 100.2;
                case "slab" -> 100.5;
                default -> 100;
            };
            pilot.move(y, z, y == 100 || y == 100.5);
            out.printf("move %s %s %s %s %s %s %s%n", name, y, z, pilot.correction != null, p.getY(), p.getZ(),
                pilot.correction == null ? "-" : pilot.correction.relatives());
        }
        world.setBlock(floor, Blocks.AIR.defaultBlockState(), 2);
        for (int packets : List.of(1, 2, 5, 6)) {
            pilot.reset(8.5, false);
            for (int i = 1; i < packets; i++) pilot.move(100, 8.5 + i * 0.1, false);
            pilot.move(100, 20.5, false);
            out.printf("batch %d %s %s%n", packets, pilot.correction != null, p.getZ());
        }
        // End the last unsupported move before ticking the stationary pose tests.
        pilot.reset(8.5, false);
        pilot.move(99.9, 8.5, false);
        for (String name : List.of("stand", "shift", "crawl", "duck", "swim", "glide", "land")) {
            world.setBlock(feet.above(), Blocks.AIR.defaultBlockState(), 2);
            world.setBlock(feet, Blocks.AIR.defaultBlockState(), 2);
            if (!name.equals("land")) pilot.reset(8.5, false);
            if (name.equals("crawl")) world.setBlock(feet.above(), Blocks.STONE.defaultBlockState(), 2);
            if (name.equals("duck")) world.setBlock(feet.above(), Blocks.STONE_SLAB.defaultBlockState()
                .setValue(SlabBlock.TYPE, net.minecraft.world.level.block.state.properties.SlabType.TOP), 2);
            if (name.equals("shift")) pilot.shift(true);
            if (name.equals("swim")) {
                world.setBlock(feet, Blocks.WATER.defaultBlockState(), 2);
                world.setBlock(feet.above(), Blocks.WATER.defaultBlockState(), 2);
                p.setSprinting(true);
            }
            if (name.equals("glide")) {
                p.setItemSlot(EquipmentSlot.CHEST, new ItemStack(Items.ELYTRA));
                pilot.glide();
            }
            if (name.equals("land")) p.setOnGround(true);
            for (int i = 0; i < 3; i++) pilot.step();
            tracker.sendChanges();
            out.printf("pose %s %d %d %s %s %s%n", name, observer.pose, observer.flags,
                p.getEyeHeight(), p.getBbWidth(), p.getBbHeight());
        }
        world.setBlock(floor, Blocks.STONE.defaultBlockState(), 2);
        pilot.reset(8.5, true);
        var rockets = new ItemStack(Items.FIREWORK_ROCKET, 2);
        p.setItemInHand(InteractionHand.MAIN_HAND, rockets);
        p.gameMode.useItemOn(p, world, rockets, InteractionHand.MAIN_HAND,
            new BlockHitResult(p.position(), net.minecraft.core.Direction.UP, floor, false));
        var ground = world.getEntities(p, p.getBoundingBox().inflate(2)).getFirst();
        var saved = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
            net.minecraft.util.ProblemReporter.DISCARDING, world.registryAccess());
        ground.saveWithoutId(saved);
        var tag = saved.buildResult();
        out.printf("ground %d %s %s %s %s %s%n", rockets.getCount(), ground.getY(),
            ground.getDeltaMovement().y, tag.contains("Owner"), tag.getInt("LifeTime").orElseThrow(),
            tag.contains("FireworksItem"));
        ground.setDeltaMovement(0.001, 0.05, 0);
        for (int t = 1; !ground.isRemoved() && t <= 40; t++) {
            world.tickNonPassenger(ground);
            out.printf("rocket %d %s %s %s %s%n", t, ground.getY(), ground.getDeltaMovement().x,
                ground.getDeltaMovement().y, ground.isRemoved());
        }
        world.setBlock(floor, Blocks.AIR.defaultBlockState(), 2);
        for (boolean boost : List.of(false, true)) {
            pilot.reset(8.5, false);
            var wings = new ItemStack(Items.ELYTRA);
            p.setItemSlot(EquipmentSlot.CHEST, wings);
            p.setDeltaMovement(0, -0.2, 0.3);
            pilot.glide();
            Entity rocket = null;
            if (boost) {
                var stack = new ItemStack(Items.FIREWORK_ROCKET, 2);
                p.setItemInHand(InteractionHand.MAIN_HAND, stack);
                p.gameMode.useItem(p, world, stack, InteractionHand.MAIN_HAND);
                rocket = world.getEntities(p, p.getBoundingBox().inflate(2)).getFirst();
            }
            for (int i = 1; i <= 41; i++) {
                if (rocket != null && !rocket.isRemoved()) {
                    world.tickNonPassenger(rocket);
                    if (i == 1) {
                        var data = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                            net.minecraft.util.ProblemReporter.DISCARDING, world.registryAccess());
                        rocket.saveWithoutId(data);
                        out.printf("attached %s %s %s %s %d%n", rocket.getX(), rocket.getY(),
                            rocket.getZ(), rocket.getDeltaMovement().z, data.buildResult().getInt("LifeTime").orElseThrow());
                    }
                }
                if (!boost && i == 21) p.setXRot(-30);
                if (!boost && i == 31) p.setXRot(45);
                pilot.step();
                var v = p.getDeltaMovement();
                out.printf("fly %s %d %s %s %s %s %s %d %s%n", boost, i, p.isFallFlying(), p.getY(),
                    p.getZ(), v.y, v.z, wings.getDamageValue(), rocket != null && !rocket.isRemoved());
            }
        }
        world.setBlock(obstacle, Blocks.STONE.defaultBlockState(), 2);
        for (double speed : List.of(0.2, 0.4, 0.8, 1.2, 1.6)) {
            pilot.reset(8.69, false);
            for (int t = 0; t < 22; t++) pilot.step();
            pilot.glide();
            p.setDeltaMovement(0, 0, speed);
            pilot.step();
            out.printf("wall %s %s %s %s%n", speed, p.getZ(), p.getDeltaMovement().z, 20 - p.getHealth());
        }
        world.setBlock(obstacle, Blocks.AIR.defaultBlockState(), 2);
        for (boolean check : List.of(true, false)) {
            world.getGameRules().set(GameRules.ELYTRA_MOVEMENT_CHECK, check, world.getServer());
            for (double distance : List.of(11., 17., 18., 31.)) {
                pilot.reset(8.5, false);
                pilot.glide();
                pilot.move(100, 8.5 + distance, false);
                out.printf("limit %s %s %s%n", check, distance, pilot.correction != null);
            }
        }
        for (String name : List.of("stone", "sneak", "slime", "bed", "bed_sneak", "honey", "web", "ladder", "berry", "powder")) {
            var soil = switch (name) {
                case "slime", "sneak" -> Blocks.SLIME_BLOCK;
                case "bed", "bed_sneak" -> BuiltInRegistries.BLOCK.getValue(
                    net.minecraft.resources.Identifier.parse("minecraft:white_bed"));
                case "honey" -> Blocks.HONEY_BLOCK;
                default -> Blocks.STONE;
            };
            var cover = switch (name) {
                case "web" -> Blocks.COBWEB;
                case "ladder" -> Blocks.LADDER;
                case "berry" -> Blocks.SWEET_BERRY_BUSH;
                case "powder" -> Blocks.POWDER_SNOW;
                default -> Blocks.AIR;
            };
            world.setBlock(floor, soil.defaultBlockState(), 2);
            world.setBlock(feet, cover.defaultBlockState(), 2);
            pilot.reset(8.5, false);
            pilot.shift(name.endsWith("sneak"));
            p.setPos(8.5, 110, 8.5);
            p.setDeltaMovement(Vec3.ZERO);
            for (int t = 0; t < 22; t++) pilot.step();
            p.fallDistance = 0;
            p.setDeltaMovement(Vec3.ZERO);
            double speed = 0;
            double top = name.startsWith("bed") ? 99.5625 : 100;
            for (double y = 110; y > top;) {
                speed = (speed - 0.08) * 0.98;
                y = Math.max(top, y + speed);
                pilot.move(y, 8.5, y == top);
                pilot.step();
            }
            out.printf("fall %s %s %s %s%n", name, p.getY(), 20 - p.getHealth(), p.getDeltaMovement().y);
        }
        world.setBlock(floor, Blocks.AIR.defaultBlockState(), 2);
        world.setBlock(feet, Blocks.AIR.defaultBlockState(), 2);
        pilot.reset(8.5, false);
        var side = new BlockPos(9, 100, 8);
        world.setBlock(side, Blocks.HONEY_BLOCK.defaultBlockState(), 2);
        p.setPos(8.75, 100.5, 8.5);
        p.setDeltaMovement(0, -0.5, 0);
        p.fallDistance = 8;
        pilot.step();
        out.printf("slide %s %s%n", p.fallDistance, p.getDeltaMovement().y);
        world.setBlock(side, Blocks.AIR.defaultBlockState(), 2);
        scaffolding(world, pilot, observer, tracker, out, feet);
        pilot.reset(8.5, false);
        p.setDeltaMovement(0, 0, 11);
        pilot.move(100, 19.5, false);
        out.printf("impulse %s %s%n", pilot.correction != null, p.getZ());
        // Disarm hovering before the stationary equipment trials.
        pilot.reset(8.5, false);
        pilot.move(99.9, 8.5, false);
        p.setItemSlot(EquipmentSlot.CHEST, ItemStack.EMPTY);
        for (var slot : List.of(EquipmentSlot.MAINHAND, EquipmentSlot.OFFHAND, EquipmentSlot.FEET,
                EquipmentSlot.LEGS, EquipmentSlot.CHEST, EquipmentSlot.HEAD)) {
            for (boolean match : List.of(false, true)) {
                var wings = new ItemStack(Items.ELYTRA);
                var other = slot == EquipmentSlot.CHEST ? EquipmentSlot.HEAD : EquipmentSlot.CHEST;
                wings.set(DataComponents.EQUIPPABLE, Equippable.builder(match ? slot : other).build());
                p.setItemSlot(slot, wings);
                pilot.reset(8.5, false);
                pilot.glide();
                for (int i = 0; i < 20; i++) pilot.step();
                out.printf("slot %s %s %s %d%n", slot.getName(), match, p.isFallFlying(), wings.getDamageValue());
                p.setItemSlot(slot, ItemStack.EMPTY);
            }
        }
        for (String test : List.of("ground", "air", "broken", "empty", "water", "lava", "vine", "flying",
                "ladder", "scaffold", "into-air", "into-water", "into-vine", "into-lava",
                "into-ladder", "into-scaffold")) {
            var cover = switch (test) {
                case "water", "into-water" -> Blocks.WATER;
                case "lava", "into-lava" -> Blocks.LAVA;
                case "vine", "into-vine" -> Blocks.VINE;
                case "ladder", "into-ladder" -> Blocks.LADDER;
                case "scaffold", "into-scaffold" -> Blocks.SCAFFOLDING;
                default -> Blocks.AIR;
            };
            boolean ongoing = test.startsWith("into-");
            world.setBlock(feet, (ongoing ? Blocks.AIR : cover).defaultBlockState(), 2);
            var wings = new ItemStack(Items.ELYTRA);
            if (test.equals("broken")) wings.setDamageValue(wings.getMaxDamage() - 1);
            p.setItemSlot(EquipmentSlot.CHEST, test.equals("empty") ? ItemStack.EMPTY : wings);
            p.getAbilities().flying = test.equals("flying");
            pilot.reset(8.5, test.equals("ground"));
            pilot.glide();
            boolean immediate = p.isFallFlying();
            if (ongoing) world.setBlock(feet, cover.defaultBlockState(), 2);
            for (int i = 0; i < (ongoing ? 3 : 1); i++) {
                if (ongoing) {
                    p.setPos(8.5, 100, 8.5);
                    p.setDeltaMovement(0, -0.2, 0.3);
                }
                pilot.step();
            }
            out.printf("start %s %s %s%n", test, immediate, p.isFallFlying());
        }
        p.getAbilities().flying = false;
        world.setBlock(feet, Blocks.AIR.defaultBlockState(), 2);
        p.clearFire();
        for (GameType mode : GameType.values()) {
            p.setGameMode(mode);
            var requested = new Abilities();
            for (boolean enabled : List.of(true, false)) {
                requested.flying = enabled;
                p.connection.handlePlayerAbilities(new ServerboundPlayerAbilitiesPacket(requested));
                out.printf("ability %s %s %s %s%n", mode.getName(), enabled, p.getAbilities().mayfly,
                    p.getAbilities().flying);
            }
        }
        observer.reset(8.5, false);
        observer.move(100.01, 8.5, false);
        int t = 0;
        while (!observer.kicked && t < 100) {
            observer.move(100.01, 8.5, false);
            observer.step();
            t++;
        }
        out.printf("float %s %s %d%n", world.getServer().allowFlight(), observer.kicked, t);
        world.getServer().getPlayerList().remove(p);
        world.getServer().getPlayerList().remove(observer.player);
    }

    private static WorldStem loadWorld(PackRepository packs, DedicatedServerSettings settings) {
        var config = new WorldLoader.InitConfig(
            new WorldLoader.PackConfig(packs, WorldDataConfiguration.DEFAULT, false, true),
            Commands.CommandSelection.DEDICATED, settings.getProperties().functionPermissions);
        return WorldLoader.load(config, context -> {
            var dimensions = WorldPresets.createNormalWorldDimensions(context.datapackWorldRegistries())
                .bake(context.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM));
            // A plot at y 100 can start inside a mountain, or its lava, on an unlucky seed.
            var options = settings.getProperties().worldOptions.withSeed(java.util.OptionalLong.of(0));
            var worldSettings = new LevelSettings("Player movement", GameType.SURVIVAL,
                new LevelSettings.DifficultySettings(Difficulty.NORMAL, false, false),
                true, context.dataConfiguration());
            var data = new PrimaryLevelData(worldSettings, dimensions.specialWorldProperty(), Lifecycle.stable());
            // Skip spawn selection, which otherwise requests chunks before the area.
            data.setInitialized(true);
            var generation = new WorldGenSettings(options, new WorldDimensions(dimensions.dimensions()));
            return new WorldLoader.DataLoadOutput<>(
                new LevelDataAndDimensions.WorldDataAndGenSettings(data, generation),
                dimensions.dimensionsRegistryAccess());
        }, WorldStem::new, Runnable::run, Runnable::run).join();
    }

    private static final class OfflineNames implements UserNameToIdResolver {
        public void add(NameAndId entry) {}
        public Optional<NameAndId> get(UUID id) { return Optional.empty(); }
        public Optional<NameAndId> get(String name) { return Optional.empty(); }
        public void resolveOfflineUsers(boolean enabled) {}
        public void save() {}
    }

    private static final class OfflineServer extends DedicatedServer {
        private final WorldStem stem;

        OfflineServer(LevelStorageSource.LevelStorageAccess storage, PackRepository packs,
                          WorldStem stem, DedicatedServerSettings settings) {
            super(Thread.currentThread(), storage, packs, stem, Optional.empty(), settings,
                DataFixers.getDataFixer(), new Services(null, null, null, new OfflineNames(), null),
                null, new NotificationManager());
            this.stem = stem;
        }

        void open(LevelStorageSource.LevelStorageAccess storage) {
            setPlayerList(new DedicatedPlayerList(this, stem.registries(), storage.createPlayerStorage()));
            createLevels();
        }
    }
}
