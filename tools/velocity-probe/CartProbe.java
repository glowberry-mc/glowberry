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
import net.minecraft.world.Container;
import net.minecraft.world.entity.EntityProcessor;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntitySpawnRequest;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.UpdateInterval;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.entity.player.Input;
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

    static ServerPlayer player(ServerLevel world, String name) {
        var profile = new GameProfile(UUID.randomUUID(), name);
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
        return player;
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
        var player = player(world, "Passenger");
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
            inventory.clearContent();
            loot.discard();
        }
        commands(world, out);
        passengers(world, player, out);
        siblings(world, player, out);
        for (String kind : List.of("minecart", "chest_minecart", "hopper_minecart", "furnace_minecart",
                "tnt_minecart", "command_block_minecart", "spawner_minecart")) {
            var cart = summon(world, kind, "4.5 100 8.5");
            out.printf("range %s %d %d%n", kind, cart.getType().clientTrackingRange(), cart.getType().updateInterval());
            cart.discard();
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
            player.setPos(15, 100, 1);
            ridingMotion(world, out, improved);
            falls(world, out, improved);
            pickups(world, out, improved);
            for (String shape : List.of("flat", "fast", "corner", "up", "down", "boost", "brake",
                    "rider", "impact", "wall", "chest", "furnace", "activator", "hopper", "tnt", "command",
                    "loop", "loopfast", "slope2", "pig", "ghast", "push", "kick", "glass", "still")) {
                int limit = switch (shape) {
                    case "fast" -> 20;
                    case "loopfast" -> 40;
                    default -> 8;
                };
                if (improved) world.getGameRules().set(GameRules.MAX_MINECART_SPEED, limit, server);
                out.printf("case %b %s %d%n", improved, shape, limit);
                course(world, out, shape);
                String kind = switch (shape) {
                    case "hopper", "tnt", "chest", "furnace" -> shape + "_minecart";
                    case "command" -> "command_block_minecart";
                    default -> "minecart";
                };
                player.setPos(2.5, 100, 8.5);
                var cart = summon(world, kind, shape.equals("down") ? "7.5 101 8.5" : "4.5 100 8.5");
                var other = shape.equals("impact") ? summon(world, "minecart", "6.5 100 8.5") : null;
                var mob = switch (shape) {
                    case "pig", "ghast" -> summon(world, shape, "7.5 100 8.5 {NoAI:1b}");
                    default -> null;
                };
                boolean pushing = shape.equals("push");
                if (pushing || shape.equals("rider") || shape.equals("activator")) player.startRiding(cart);
                player.setYRot(-90);
                player.setLastClientInput(new Input(pushing, false, false, false, false, false, false));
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
                    case "furnace", "tnt", "command", "push", "kick", "glass", "still" -> 0;
                    default -> 0.32;
                }, 0, 0);
                int ticks = switch (shape) {
                    case "fast" -> 8;
                    case "loop", "loopfast" -> 80;
                    case "push", "still" -> 125;
                    default -> 16;
                };
                for (int tick = 1; tick <= ticks; tick++) {
                    world.tickNonPassenger(cart);
                    if (other != null) world.tickNonPassenger(other);
                    var v = cart.getDeltaMovement();
                    out.printf("tick %d %s %s %s %s %s %s %s %s %s%n", tick, cart.getX(), cart.getY(),
                        cart.getZ(), v.x, v.y, v.z, cart.getYRot(), cart.getXRot(), player.isPassenger() ? player.getY() : "-");
                    if (other != null) out.printf("other %s %s%n", other.getX(), other.getDeltaMovement().x);
                    if (mob != null) {
                        if (!mob.isPassenger()) world.tickNonPassenger(mob);
                        out.printf("mob %b%n", mob.isPassenger());
                    }
                    tracker.sendChanges();
                    if (tick == 1 || tick == ticks) {
                        var saved = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                        cart.saveWithoutId(saved);
                        out.printf("save %s%n", saved.buildResult());
                    }
                }
                out.println("end");
                player.stopRiding();
                if (mob != null) mob.discard();
                cart.discard();
                if (other != null) other.discard();
            }
        }
    }

    static void commands(ServerLevel world, PrintWriter out) throws Exception {
        var server = world.getServer();
        var above = new BlockPos(4, 101, 8);
        world.setBlock(above.below(2), Blocks.REDSTONE_BLOCK.defaultBlockState(), 18);
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
            "setblock 4 100 8 activator_rail[shape=east_west,powered=true] strict");
        for (String source : List.of("summon", "load", "load_op")) {
            for (String permission : List.of("absent", "0b", "1b")) {
                world.setBlock(above, Blocks.AIR.defaultBlockState(), 18);
                String command = "Command:'setblock ~ ~1 ~ stone'";
                if (!permission.equals("absent")) command += ",allow_op_features:" + permission;
                Entity cart;
                if (source.equals("summon")) {
                    cart = summon(world, "command_block_minecart", "4.5 100 8.5 {" + command + "}");
                } else {
                    var tag = net.minecraft.nbt.TagParser.parseCompoundFully(
                        "{id:'minecraft:command_block_minecart',Pos:[4.5d,100.0625d,8.5d]," + command + "}");
                    var request = new EntitySpawnRequest(EntitySpawnReason.LOAD, source.equals("load_op"));
                    cart = EntityType.loadEntityRecursive(tag, world, request, EntityProcessor.NOP);
                    if (!world.addFreshEntity(cart)) throw new AssertionError("cart load failed");
                }
                for (int tick = 1; tick <= 5; tick++) {
                    world.tickNonPassenger(cart);
                    out.printf("command %s %s %d %b%n", source, permission, tick, world.getBlockState(above).is(Blocks.STONE));
                }
                cart.discard();
            }
        }
    }

    static void passengers(ServerLevel world, ServerPlayer player, PrintWriter out) {
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, world.getServer());
        var mark = new BlockPos(6, 100, 8);
        for (String plot : List.of("stack", "player", "mob", "kill_self", "kill_mount", "tp_self",
                "tp_mount", "furnace", "hopper", "tnt", "spawner")) {
            var base = summon(world, "command_block_minecart",
                "4.5 100 8.5 {Tags:[base],Command:'setblock 6 100 8 stone'}");
            String order = switch (plot) {
                case "kill_self" -> "kill @s";
                case "kill_mount" -> "kill @e[tag=base]";
                case "tp_self" -> "tp @s 10 100 8";
                case "tp_mount" -> "tp @e[tag=base] 10 100 8";
                default -> "execute if block 6 100 8 stone run setblock 6 100 8 gold_block";
            };
            String type = switch (plot) {
                case "furnace", "hopper", "tnt", "spawner" -> plot + "_minecart";
                default -> "command_block_minecart";
            };
            var cart = summon(world, type, "4.5 100 8.5 {Fuel:30s,Delay:30s,Command:'" + order + "'}");
            if (!cart.startRiding(base, true, false)) throw new AssertionError(plot);
            Entity top = switch (plot) {
                case "player" -> player;
                case "mob" -> summon(world, "pig", "4.5 100 8.5 {NoAI:1b}");
                case "stack" -> summon(world, type, "4.5 100 8.5 {Command:'execute if block 6 100 8 gold_block run setblock 6 100 8 diamond_block'}");
                default -> null;
            };
            if (top != null && !top.startRiding(cart, true, false)) throw new AssertionError(plot);
            for (int tick = 1; tick <= 8; tick++) {
                world.setBlock(mark, Blocks.AIR.defaultBlockState(), 18);
                world.tick(() -> true);
                var saved = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                cart.saveWithoutId(saved);
                var tag = saved.buildResult();
                int work = switch (plot) {
                    case "furnace" -> tag.getShortOr("Fuel", (short)-1);
                    case "hopper" -> tag.getBooleanOr("Enabled", true) ? 1 : 0;
                    case "tnt" -> tag.getIntOr("fuse", -1);
                    case "spawner" -> tag.getShortOr("Delay", (short)-1);
                    default -> 0;
                };
                out.printf("passenger %s %d %s %s %s %b %b %d %d%n", plot, tick,
                    BuiltInRegistries.BLOCK.getKey(world.getBlockState(mark).getBlock()).getPath(),
                    base.isRemoved() ? "-" : base.getX(), cart.isRemoved() ? "-" : cart.getX(),
                    cart.isPassenger(), top != null && top.isPassenger(), work, cart.tickCount);
            }
            player.stopRiding();
            player.setPos(8.5, 100, 4.5);
            if (top != null && top != player) top.discard();
            cart.discard();
            base.discard();
            clearItems(world);
        }
        world.setBlock(mark, Blocks.AIR.defaultBlockState(), 18);
    }

    static void siblings(ServerLevel world, ServerPlayer first, PrintWriter out) {
        var server = world.getServer();
        var second = player(world, "Bob");
        for (boolean player : List.of(false, true)) {
            int y = player ? 104 : 100;
            var rail = new BlockPos(4, y, 8);
            world.setBlock(rail.below(), Blocks.REDSTONE_BLOCK.defaultBlockState(), 18);
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
                "setblock 4 " + y + " 8 activator_rail[shape=east_west,powered=true] strict");
            var base = player ? summon(world, "happy_ghast", "6.2 100 8.5 {NoAI:1b,NoGravity:1b,Rotation:[0f,0f]}")
                              : summon(world, "oak_boat", "4.5 100 8.5");
            if (player) first.startRiding(base, true, false);
            String command = player ? "tp @e[name=Bob] 12 100 12" : "ride @e[tag=sib,limit=1] dismount";
            var cart = summon(world, "command_block_minecart", "4.5 " + y + " 8.5 {Command:'" + command + "'}");
            Entity sibling = player ? second : summon(world, "chest_minecart", "4.5 100 8.5 {Tags:[sib]}");
            if (!cart.startRiding(base, true, false) || !sibling.startRiding(base, true, false))
                throw new AssertionError("missing seat");
            for (int tick = 1; tick <= 4; tick++) world.tick(() -> true);
            out.printf("sibling %b %b %s%n", player, sibling.isPassenger(),
                player ? sibling.getX() : sibling.tickCount);
            first.stopRiding();
            sibling.stopRiding();
            sibling.discard();
            cart.discard();
            base.discard();
            world.setBlock(rail, Blocks.AIR.defaultBlockState(), 18);
            world.setBlock(rail.below(), Blocks.AIR.defaultBlockState(), 18);
        }
    }

    static void ridingMotion(ServerLevel world, PrintWriter out, boolean improved) {
        for (String course : List.of("rail", "offset", "ground")) {
            boolean track = !course.equals("ground");
            for (int x = 3; x <= 10; x++) {
                world.setBlock(new BlockPos(x, 99, 8), Blocks.STONE.defaultBlockState(), 18);
                world.setBlock(new BlockPos(x, 100, 8), Blocks.AIR.defaultBlockState(), 18);
                if (track) world.getServer().getCommands().performPrefixedCommand(
                    world.getServer().createCommandSourceStack(), "setblock " + x + " 100 8 rail[shape=east_west] strict");
            }
            var base = summon(world, "minecart", "4.5 100 8.5");
            var rider = summon(world, "chest_minecart", "4.5 100 8.5");
            if (!rider.startRiding(base, true, false)) throw new AssertionError("cart");
            // A passenger still in front of its mount when the mount moves.
            if (course.equals("offset")) rider.setPos(5.6, 100, 8.5);
            var packets = new java.io.StringWriter();
            var type = rider.getType();
            var tracker = new ServerEntity(world, rider, UpdateInterval.periodic(type.updateInterval()),
                type.trackDeltas(), new Viewer(new PrintWriter(packets), world));
            base.setDeltaMovement(0.4, 0, 0);
            for (int tick = 1; tick <= 5; tick++) {
                world.tickNonPassenger(base);
                tracker.sendChanges();
                out.printf("riding %b %s %d %s %s %s %s %s %d%n", improved, course, tick,
                    base.getX(), base.getDeltaMovement().x, rider.getX(), rider.getY(),
                    rider.fallDistance, packets.toString().lines().count());
                packets.getBuffer().setLength(0);
            }
            rider.discard();
            base.discard();
        }
        var pig = summon(world, "pig", "4.5 100 8.5 {NoAI:1b}");
        var tnt = summon(world, "tnt_minecart", "4.5 100 8.5");
        if (!tnt.startRiding(pig, true, false)) throw new AssertionError("pig");
        for (int tick = 1; tick <= 80; tick++) world.tickNonPassenger(pig);
        double fall = tnt.fallDistance;
        tnt.stopRiding();
        for (int tick = 1; tick <= 12 && !tnt.isRemoved() && !tnt.onGround(); tick++) world.tickNonPassenger(tnt);
        out.printf("unseat %b %s %b %b%n", improved, fall, tnt.isRemoved(), tnt.onGround());
        tnt.discard();
        pig.discard();
    }

    static void falls(ServerLevel world, PrintWriter out, boolean improved) {
        var floor = new BlockPos(4, 99, 8);
        world.setBlock(floor.above(), Blocks.AIR.defaultBlockState(), 18);
        world.setBlock(floor.above(2), Blocks.AIR.defaultBlockState(), 18);
        for (double height : new double[]{1.5, 1.6, 2, 3, 3.001, 3.003, 4, 6, 10, 0.01}) {
            for (double saved : height == 0.01 ? new double[]{2.98, 2.99, 3} : new double[]{0}) {
                world.setBlock(floor, Blocks.STONE.defaultBlockState(), 18);
                var cart = summon(world, "tnt_minecart", "4.5 " + (100 + height) + " 8.5 {fall_distance:" + saved + "d}");
                for (int tick = 1; tick <= 60; tick++) {
                    double before = cart.fallDistance;
                    world.tickNonPassenger(cart);
                    if (cart.isRemoved() || cart.onGround()) {
                        out.printf("fall %b %s %s %d %s %b %b%n", improved, height, saved, tick, before,
                            cart.isRemoved(), world.getBlockState(floor).isAir());
                        break;
                    }
                }
                cart.discard();
                clearItems(world);
            }
        }
    }

    static void clearItems(ServerLevel world) {
        world.getEntities((Entity)null, new AABB(0, 90, 0, 16, 115, 16), e -> e instanceof ItemEntity)
            .forEach(Entity::discard);
    }

    static void pickups(ServerLevel world, PrintWriter out, boolean improved) {
        var rail = new BlockPos(4, 100, 8);
        world.setBlock(rail.below(), Blocks.STONE.defaultBlockState(), 18);
        world.setBlock(rail, Blocks.RAIL.defaultBlockState(), 18);
        for (String test : List.of("open", "side", "priority", "stone")) {
            boolean stone = test.equals("stone");
            world.setBlock(rail.above(), (stone ? Blocks.STONE : Blocks.AIR).defaultBlockState(), 18);
            for (double dy : stone ? new double[]{0} : new double[]{0.3, 0.4375, 0.438, 0.7, 0.9, 1.4, 1.9, 2}) {
                var cart = summon(world, "hopper_minecart", "4.5 100.0625 8.5");
                world.tickNonPassenger(cart);
                if (test.equals("priority"))
                    world.addFreshEntity(new ItemEntity(world, 5.2, cart.getY() + 0.1, 8.5, new ItemStack(Items.STONE)));
                var item = new ItemEntity(world, test.equals("side") ? 5.2 : 4.5, stone ? 102.05 : cart.getY() + dy,
                    8.5, new ItemStack(Items.DIAMOND));
                item.setDeltaMovement(Vec3.ZERO);
                world.addFreshEntity(item);
                if (stone) {
                    for (int tick = 0; tick < 8; tick++) world.tickNonPassenger(item);
                    if (!item.onGround() || item.getY() != 102) throw new AssertionError("item did not settle");
                }
                world.tickNonPassenger(cart);
                var inventory = (Container)cart;
                out.printf("pickup %b %s %s %s %b%n", improved, test, item.getX(), item.getY(), item.isRemoved());
                // Discarding a full cart leaves a competing item in the next trial.
                inventory.clearContent();
                cart.discard();
                clearItems(world);
            }
        }
    }

    static void course(ServerLevel world, PrintWriter out, String shape) {
        for (var pos : BlockPos.betweenClosed(0, 99, 0, 15, 103, 15))
            world.setBlock(pos, (pos.getY() == 99 ? Blocks.STONE : Blocks.AIR).defaultBlockState(), 18);
        String powered = "powered_rail[shape=east_west,powered=true]";
        if (shape.startsWith("loop")) {
            for (int x = 3; x <= 11; x++) {
                place(world, out, x, 100, 8, powered);
                place(world, out, x, 100, 14, powered);
            }
            for (int z = 9; z <= 13; z++) {
                place(world, out, 2, 100, z, "rail[shape=north_south]");
                place(world, out, 12, 100, z, "rail[shape=north_south]");
            }
            place(world, out, 2, 100, 8, "rail[shape=south_east]");
            place(world, out, 12, 100, 8, "rail[shape=south_west]");
            place(world, out, 12, 100, 14, "rail[shape=north_west]");
            place(world, out, 2, 100, 14, "rail[shape=north_east]");
            return;
        }
        String track = switch (shape) {
            case "boost", "kick", "glass" -> powered;
            case "brake" -> "powered_rail[shape=east_west,powered=false]";
            case "activator", "hopper", "tnt", "command" -> "activator_rail[shape=east_west,powered=true]";
            default -> "rail[shape=east_west]";
        };
        int y = 100;
        for (int x = 1; x <= 14; x++) {
            String block = track;
            if (shape.equals("corner") && x == 6) {
                place(world, out, x, y, 8, "rail[shape=south_west]");
                for (int z = 9; z <= 14; z++) place(world, out, x, y, z, "rail[shape=north_south]");
                break;
            }
            if (shape.equals("wall") && x == 6 || shape.equals("kick") && x == 3) block = "stone";
            if (shape.equals("glass") && x == 3) block = "glass";
            boolean climb = switch (shape) {
                case "up", "down" -> x == 6;
                case "slope2" -> x == 7 || x == 8;
                default -> false;
            };
            for (int below = 100; below < y; below++)
                world.setBlock(new BlockPos(x, below, 8), Blocks.STONE.defaultBlockState(), 18);
            place(world, out, x, y, 8, climb ? "rail[shape=ascending_east]" : block);
            if (climb) y++;
        }
    }

    static Entity summon(ServerLevel world, String type, String pos) {
        var server = world.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "summon " + type + " " + pos);
        return world.getEntities((Entity)null, new AABB(0, 99, 0, 16, 112, 16)).stream()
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
