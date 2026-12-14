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
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.Connection;
import net.minecraft.network.chat.Component;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.*;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerEntity;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.MoverType;
import net.minecraft.world.entity.UpdateInterval;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.entity.player.Input;
import net.minecraft.world.entity.vehicle.boat.AbstractBoat;
import net.minecraft.world.entity.vehicle.boat.Boat;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.BubbleColumnBlock;
import net.minecraft.world.level.block.LiquidBlock;
import net.minecraft.world.level.block.SlabBlock;
import net.minecraft.world.level.block.state.properties.SlabType;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;

/** Records the outcomes of item use, riding, travel and packet tracking on a local course. */
public class BoatProbe {
    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("boats");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            try (var out = new PrintWriter("boats.txt")) {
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

    static void record(ServerLevel world, PrintWriter out) throws Exception {
        world.setChunkForced(0, 0, true);
        var tasks = GameTestServer.class.getDeclaredMethod("waitUntilNextTick");
        tasks.setAccessible(true);
        var clock = MinecraftServer.class.getDeclaredField("tickCount");
        clock.setAccessible(true);
        var poll = MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        long deadline = System.nanoTime() + 90_000_000_000L;
        while (!world.areEntitiesActuallyLoadedAndTicking(new ChunkPos(0, 0))) {
            tasks.invoke(world.getServer());
            clock.setInt(world.getServer(), clock.getInt(world.getServer()) + 1);
            for (int i = 0; i < 256 && (boolean) poll.invoke(world.getServer()); i++) {}
            for (int i = 0; i < 64 && world.getChunkSource().pollTask(); i++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Chunk never started ticking");
        }
        var profile = new GameProfile(UUID.randomUUID(), "Passenger");
        var player = new ServerPlayer(world.getServer(), world, profile, ClientInformation.createDefault()) {
            @Override public Vec3 getKnownMovement() { return getDeltaMovement(); }
        };
        player.connection = new ServerGamePacketListenerImpl(world.getServer(), new Connection(PacketFlow.SERVERBOUND),
                player, CommonListenerCookie.createInitial(profile, false)) {
            @Override public void send(Packet<?> packet) {}
        };
        player.setPos(8.5, 100, 4.5);
        world.addNewPlayer(player);
        player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        player.setGameMode(GameType.SURVIVAL);
        placeAndBreak(world, out, player);
        landings(world, out, player);
        buoyancy(world, out);
        dismounts(world, out, player);
        interactions(world, out, player);
        punches(world, out, player);
        for (String test : List.of("water", "flow", "waterfall", "ice", "packed_ice", "blue_ice", "stone",
                "wall", "swamped", "up", "down", "fall", "splash", "collision", "bystander",
                "capped", "capped_down", "minecart", "chicken", "skeleton_horse", "end_crystal")) {
            for (String rider : List.of("empty", "pig", "player", "steer")) {
                boolean steer = rider.equals("steer");
                boolean obstacle = List.of("minecart", "chicken", "skeleton_horse", "end_crystal").contains(test);
                if ((obstacle || test.startsWith("capped")) && !rider.equals("empty") && !steer) continue;
                if (test.equals("bystander") && rider.equals("player")) continue;
                if (steer && !List.of("water", "ice", "packed_ice", "blue_ice", "stone", "minecart").contains(test)) continue;
                course(world, obstacle ? "blue_ice" : test);
                if (test.equals("bystander")) player.setPos(7.5, 100, 8.5);
                else player.setPos(2.5, 100, 3.5);
                var boat = steer ? steeringBoat(world, test) : (AbstractBoat) summon(world, "oak_boat", switch (test) {
                    case "fall", "splash" -> "5.5 110 8.5";
                    case "swamped", "waterfall" -> "5.5 102 8.5";
                    case "water", "flow", "up", "down", "collision", "capped", "capped_down" -> "5.5 100.65 8.5";
                    default -> "5.5 100 8.5";
                });
                var pig = rider.equals("pig") ? summon(world, "pig", "5.5 100 8.5 {NoAI:1b}") : null;
                var other = test.equals("collision") ? summon(world, "oak_boat", "7.5 100.65 8.5") : null;
                if (obstacle) other = summon(world, test, "11.5 100 8.5 {NoAI:1b,NoGravity:1b}");
                if (pig != null) pig.startRiding(boat, true, false);
                if (steer || rider.equals("player")) player.startRiding(boat, true, false);
                if (rider.equals("player")) {
                    player.setLastClientInput(new Input(true, false, false, false, false, false, false));
                    player.connection.handlePaddleBoat(new ServerboundPaddleBoatPacket(true, true));
                }
                boat.setDeltaMovement(obstacle ? 1 : switch (test) {
                    case "up", "down", "fall", "splash", "capped", "capped_down" -> 0;
                    case "wall", "bystander" -> 1.6;
                    default -> 0.32;
                }, 0, 0);
                var type = boat.getType();
                out.printf("case %s %s %s %s %s %s %d %d %b%n",
                        test, rider, boat.getY(), boat.getDeltaMovement().x, boat.getBbWidth(),
                        boat.getBbHeight(), type.clientTrackingRange(), type.updateInterval(), type.trackDeltas());
                var tracker = new ServerEntity(world, boat, UpdateInterval.periodic(type.updateInterval()),
                        type.trackDeltas(), new Viewer(out));
                int ticks = switch (test) {
                    case "up", "down", "swamped", "waterfall" -> 75;
                    case "fall", "splash" -> 32;
                    case "end_crystal" -> 9; // Clear the crystal before running off the ice.
                    default -> 20;
                };
                for (int tick = 1; tick <= ticks; tick++) {
                    if (steer) boat.setInput(tick >= 8 && tick <= 10, tick >= 15, tick <= 12 || tick == 20, tick >= 18);
                    world.tickNonPassenger(boat);
                    if (other != null && !obstacle) world.tickNonPassenger(other);
                    var v = boat.getDeltaMovement();
                    out.printf("tick %d %s %s %s %s %s %s %s %b %b %b %s%n", tick,
                            boat.getX(), boat.getY(), boat.getZ(), v.x, v.y, v.z, boat.getYRot(),
                            boat.onGround(), boat.isVehicle(), boat.isRemoved(), boat.fallDistance);
                    if (other != null) out.printf("other %s %s %b%n", other.getX(),
                        other.getDeltaMovement().x, other.isPassenger());
                    tracker.sendChanges();
                    if (boat.isRemoved()) break;
                }
                player.stopRiding();
                if (pig != null) pig.discard();
                if (other != null) other.discard();
                boat.discard();
            }
        }
    }

    // A dedicated server expects a player to report positions. For the input
    // runs, keep physics local and supply steering at the movement boundary.
    static Boat steeringBoat(ServerLevel world, String test) throws Exception {
        var control = AbstractBoat.class.getDeclaredMethod("controlBoat");
        control.setAccessible(true);
        var boat = new Boat(EntityTypes.OAK_BOAT, world, () -> Items.OAK_BOAT) {
            @Override public boolean isClientAuthoritative() { return false; }
            @Override public void move(MoverType cause, Vec3 delta) {
                if (cause == MoverType.SELF) {
                    try {
                        control.invoke(this);
                    } catch (ReflectiveOperationException failure) {
                        throw new IllegalStateException(failure);
                    }
                    delta = getDeltaMovement();
                }
                super.move(cause, delta);
            }
        };
        boat.setPos(5.5, test.equals("water") ? 100.65 : 100, 8.5);
        world.addFreshEntity(boat);
        return boat;
    }

    static void buoyancy(ServerLevel world, PrintWriter out) {
        course(world, "water");
        for (double y : new double[]{100.3, 100.42, 100.46, 100.5, 100.54, 100.6, 101.5}) {
            var boat = summon(world, "oak_boat", "5.5 " + y + " 8.5 {NoGravity:1b}");
            out.print("float " + y);
            for (int tick = 1; tick <= 3; tick++) {
                world.tickNonPassenger(boat);
                out.print(" " + boat.getY() + " " + boat.getDeltaMovement().y);
            }
            out.println();
            boat.discard();
        }
    }

    static void dismounts(ServerLevel world, PrintWriter out, ServerPlayer player) {
        for (String surface : List.of("water", "shore", "bank", "low", "slab", "land")) {
            course(world, surface);
            double y = List.of("land", "low", "slab").contains(surface) ? 101 : 100.65;
            var boat = summon(world, "oak_boat", "6.2 " + y + " 8.5");
            for (int heading : new int[]{0, 90, 37}) {
                for (int look : new int[]{0, 90, 180, 270, 45, 200, 250, 300}) {
                    boat.setYRot(heading);
                    player.setPos(6.2, y, 8.5);
                    player.startRiding(boat, true, false);
                    player.setYRot(look);
                    player.stopRiding();
                    out.printf("exit %s %d %d %s %s %s %s%n", surface, heading, look,
                        player.getX(), player.getY(), player.getZ(), player.getBbHeight());
                }
            }
            boat.discard();
        }
    }

    static void interactions(ServerLevel world, PrintWriter out, ServerPlayer player) {
        course(world, "swamped");
        for (String type : List.of("oak_boat", "oak_chest_boat")) {
            for (int ticks : new int[]{0, 1, 5, 59, 61}) {
                var boat = summon(world, type, "5.5 100 8.5");
                for (int t = 0; t < ticks; t++) world.tickNonPassenger(boat);
                player.setPos(5.5, 100, 6.5);
                player.interactOn(boat, InteractionHand.MAIN_HAND, Vec3.ZERO);
                out.printf("use %s %d %b %b%n", type, ticks, player.getVehicle() == boat,
                    player.containerMenu != player.inventoryMenu);
                player.stopRiding();
                player.closeContainer();
                boat.discard();
            }
        }
        course(world, "stone");
        var cart = summon(world, "minecart", "5.5 100 6.5");
        var boat = summon(world, "oak_boat", "5.5 100 8.5");
        player.startRiding(cart, true, false);
        player.interactOn(boat, InteractionHand.MAIN_HAND, Vec3.ZERO);
        out.printf("switch %b %b%n", cart.isVehicle(), player.getVehicle() == boat);
        player.stopRiding();
        cart.discard();
        boat.discard();

        player.setPos(2.5, 100, 3.5);
        for (double rise : new double[]{0.25, 0.5525, 0.555, 0.5625}) {
            var lower = summon(world, "oak_boat", "5.5 100 8.5");
            var upper = summon(world, "oak_boat", "6.9 " + (100 + rise) + " 8.5");
            world.tickNonPassenger(lower);
            out.printf("push %s %s %s%n", rise, lower.getDeltaMovement().x, upper.getDeltaMovement().x);
            lower.discard();
            upper.discard();
        }
    }

    static void punches(ServerLevel world, PrintWriter out, ServerPlayer player) {
        course(world, "stone");
        player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
        var boat = (AbstractBoat) summon(world, "oak_boat", "5.5 100 8.5");
        // Include a weak second hit, wait for full decay, then hit on cooldown.
        for (int tick = -10; tick <= 70 && !boat.isRemoved(); tick++) {
            player.setPos(5.5, 100, 6.5);
            player.setDeltaMovement(Vec3.ZERO);
            player.tick();
            player.doTick();
            world.tickNonPassenger(boat);
            if (tick < 0) continue;
            boolean hit = tick == 0 || tick == 3 || tick >= 20 && tick % 5 == 0;
            if (hit) player.connection.handleAttack(new ServerboundAttackPacket(boat.getId()));
            out.printf("fist %d %b %d %d %s %b%n", tick, hit, boat.getHurtTime(),
                boat.getHurtDir(), boat.getDamage(), boat.isRemoved());
        }
        boat.discard();
    }

    static void placeAndBreak(ServerLevel world, PrintWriter out, ServerPlayer player) {
        var area = new AABB(1, 98, 6, 15, 105, 11);
        for (String surface : List.of("water", "flow", "stone", "ice", "packed_ice", "blue_ice")) {
            course(world, surface);
            for (var item : BuiltInRegistries.ITEM) {
                String id = BuiltInRegistries.ITEM.getKey(item).getPath();
                if (!id.endsWith("_boat") && !id.endsWith("_raft")) continue;
                player.setPos(5.5, 101, 6.5);
                player.setYRot(0);
                player.setXRot(45);
                var stack = new ItemStack(item);
                stack.set(DataComponents.CUSTOM_NAME, Component.literal("Named"));
                player.setItemInHand(InteractionHand.MAIN_HAND, stack);
                player.gameMode.useItem(player, world, stack, InteractionHand.MAIN_HAND);
                var found = world.getEntities((Entity) null, area, e -> e instanceof AbstractBoat);
                if (found.isEmpty()) {
                    out.printf("miss %s %s%n", surface, id);
                    continue;
                }
                var boat = found.getFirst();
                out.printf("place %s %s %s %s %s %s %s%n", surface, id, name(boat),
                    boat.getX(), boat.getY(), boat.getZ(), boat.getYRot());
                var source = world.damageSources().playerAttack(player);
                boat.hurtServer(world, source, 4);
                boolean survived = !boat.isRemoved();
                boat.hurtServer(world, source, 1);
                var drops = world.getEntities((Entity) null, area, e -> e instanceof ItemEntity);
                out.printf("break %b %b %d", survived, boat.isRemoved(), drops.size());
                for (var drop : drops) {
                    var dropped = ((ItemEntity) drop).getItem();
                    out.printf(" %s %d", BuiltInRegistries.ITEM.getKey(dropped.getItem()).getPath(), dropped.getCount());
                    out.print(" " + dropped.getOrDefault(DataComponents.CUSTOM_NAME, Component.empty()).getString());
                    drop.discard();
                }
                out.println();
                boat.discard();
            }
        }
    }

    static void landings(ServerLevel world, PrintWriter out, ServerPlayer player) {
        course(world, "stone");
        player.setPos(2, 100, 3);
        for (double distance : new double[]{3, 3.01, 4, 5, 6, 10, 12.5, 20, 42, 80}) {
            var boat = summon(world, "bamboo_chest_raft", "5.5 100 8.5");
            boat.setPos(5.5, 100 + distance, 8.5);
            var pig = (LivingEntity) summon(world, "pig", "5.5 100 8.5 {NoAI:1b}");
            pig.startRiding(boat, true, false);
            for (int tick = 1; tick <= 100; tick++) {
                world.tickNonPassenger(boat);
                if (boat.isRemoved() || boat.onGround()) {
                    out.printf("landing %s %d %b %s %b%n", distance, tick, boat.isRemoved(), pig.getHealth(), pig.isPassenger());
                    break;
                }
            }
            pig.discard();
            boat.discard();
        }
    }

    static void course(ServerLevel world, String test) {
        for (var p : BlockPos.betweenClosed(1, 99, 6, 14, 105, 10)) {
            int y = p.getY();
            var block = y == 99 ? switch (test) {
                case "ice" -> Blocks.ICE;
                case "packed_ice" -> Blocks.PACKED_ICE;
                case "blue_ice" -> Blocks.BLUE_ICE;
                case "up", "capped" -> Blocks.SOUL_SAND;
                case "down", "capped_down" -> Blocks.MAGMA_BLOCK;
                default -> Blocks.STONE;
            } : switch (test) {
                case "wall" -> p.getX() == 8 ? Blocks.STONE : Blocks.AIR;
                case "swamped", "waterfall" -> Blocks.WATER;
                case "water", "flow", "splash", "collision" -> y == 100 ? Blocks.WATER : Blocks.AIR;
                case "capped", "capped_down" -> switch (y) {
                    case 100 -> p.getX() == 5 && p.getZ() == 8 ? Blocks.BUBBLE_COLUMN : Blocks.WATER;
                    case 101 -> Blocks.STONE;
                    default -> Blocks.AIR;
                };
                case "shore" -> y == 100 ? (p.getX() >= 7 ? Blocks.STONE : Blocks.WATER) : Blocks.AIR;
                case "land", "slab" -> y == 100 ? Blocks.STONE : Blocks.AIR;
                case "low" -> y == 100 || y == 102 ? Blocks.STONE : Blocks.AIR;
                case "bank" -> p.getX() == 7 ? Blocks.STONE : y == 100 ? Blocks.WATER : Blocks.AIR;
                case "up", "down" -> y == 100 ? Blocks.BUBBLE_COLUMN : Blocks.AIR;
                default -> Blocks.AIR;
            };
            var state = block.defaultBlockState();
            if (test.equals("slab") && y == 102) {
                state = Blocks.STONE_SLAB.defaultBlockState().setValue(SlabBlock.TYPE, SlabType.TOP);
            } else if (block == Blocks.BUBBLE_COLUMN) {
                state = state.setValue(BubbleColumnBlock.DRAG_DOWN, test.endsWith("down"));
            } else if (block == Blocks.WATER && test.equals("waterfall")) {
                state = state.setValue(LiquidBlock.LEVEL, 8);
            } else if (block == Blocks.WATER && test.equals("flow")) {
                state = state.setValue(LiquidBlock.LEVEL, Math.clamp(p.getX() - 4, 0, 7));
            }
            world.setBlock(p, state, 18);
        }
    }

    static Entity summon(ServerLevel world, String type, String pos) {
        var server = world.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "summon " + type + " " + pos);
        return world.getEntities((Entity) null, new AABB(0, 99, 0, 16, 112, 16)).stream()
            .filter(e -> name(e).equals(type)).max(java.util.Comparator.comparingInt(Entity::getId)).orElseThrow();
    }

    record Viewer(PrintWriter out) implements ServerEntity.Synchronizer {
        public void sendToTrackingPlayers(Packet<? super ClientGamePacketListener> packet) {
            if (packet instanceof ClientboundSetEntityDataPacket p) {
                for (var field : p.packedItems()) out.println("data " + field.id() + " " + field.value());
            } else out.println("packet " + packet.getClass().getSimpleName());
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
