import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Proxy;
import java.nio.file.Path;
import java.nio.file.Files;
import java.io.PrintWriter;
import java.io.DataOutputStream;
import java.util.List;
import java.util.Optional;
import java.util.ArrayList;
import java.util.ArrayDeque;
import java.util.HashSet;
import java.util.UUID;
import java.util.function.Supplier;

import com.mojang.authlib.GameProfile;
import net.minecraft.network.Connection;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.game.ClientGamePacketListener;
import net.minecraft.network.protocol.game.ClientboundAddEntityMotionPacket;
import net.minecraft.network.protocol.game.ClientboundAddEntityPacket;
import net.minecraft.network.protocol.game.ClientboundRemoveEntitiesPacket;
import net.minecraft.network.protocol.game.ClientboundAnimatePacket;
import net.minecraft.network.protocol.game.ClientboundExplodePacket;
import net.minecraft.network.protocol.game.ClientboundBundlePacket;
import net.minecraft.network.protocol.game.ClientboundContainerSetSlotPacket;
import net.minecraft.network.protocol.game.ClientboundCooldownPacket;
import net.minecraft.network.protocol.game.ClientboundDamageEventPacket;
import net.minecraft.network.protocol.game.ClientboundEntityEventPacket;
import net.minecraft.network.protocol.game.ClientboundHurtAnimationPacket;
import net.minecraft.network.protocol.game.ClientboundLevelParticlesPacket;
import net.minecraft.network.protocol.game.ClientboundPlayerCombatKillPacket;
import net.minecraft.network.protocol.game.ClientboundSetEntityMotionPacket;
import net.minecraft.network.protocol.game.ClientboundSetEquipmentPacket;
import net.minecraft.network.protocol.game.ClientboundSoundPacket;
import net.minecraft.network.protocol.game.ServerboundAttackPacket;
import net.minecraft.network.protocol.game.ClientboundPlayerPositionPacket;
import net.minecraft.network.protocol.game.ServerboundAcceptTeleportationPacket;
import net.minecraft.network.protocol.game.ServerboundMovePlayerPacket;
import net.minecraft.network.protocol.game.ServerboundClientTickEndPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerActionPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket;
import net.minecraft.network.protocol.game.ClientboundMerchantOffersPacket;
import net.minecraft.network.protocol.game.ClientboundSetEntityDataPacket;
import net.minecraft.network.protocol.game.ClientboundSetHealthPacket;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerEntity;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.ai.attributes.Attributes;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.component.BlocksAttacks;
import net.minecraft.world.item.component.KineticWeapon;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.alchemy.PotionContents;
import net.minecraft.world.item.alchemy.Potions;
import net.minecraft.core.component.DataComponents;
import net.minecraft.world.item.enchantment.Enchantments;
import net.minecraft.util.profiling.Profiler;
import net.minecraft.util.profiling.ProfilerFiller;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.SpawnPlacementTypes;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.MobCategory;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.item.FallingBlockEntity;
import net.minecraft.world.entity.item.PrimedTnt;
import net.minecraft.world.entity.monster.Monster;
import net.minecraft.world.entity.npc.villager.Villager;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LocalMobCapCalculator;
import net.minecraft.world.level.LightLayer;
import net.minecraft.world.level.entity.PersistentEntitySectionManager;
import net.minecraft.world.level.entity.Visibility;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.storage.LevelData.RespawnData;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.levelgen.FlatLevelSource;
import net.minecraft.network.chat.Component;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.Registries;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.ListTag;
import net.minecraft.nbt.NbtIo;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.WorldLoader;
import net.minecraft.server.WorldStem;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.permissions.PermissionSet;
import net.minecraft.commands.Commands;
import net.minecraft.util.Util;
import net.minecraft.world.Difficulty;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.LevelSettings;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.storage.LevelDataAndDimensions.WorldDataAndGenSettings;
import net.minecraft.world.level.storage.PrimaryLevelData;
import net.minecraft.world.level.storage.PlayerDataStorage;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.players.PlayerList;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.util.ProblemReporter;
import net.minecraft.util.RandomSource;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.effect.MobEffectInstance;
import net.minecraft.world.effect.MobEffects;
import net.minecraft.world.attribute.EnvironmentAttribute;
import net.minecraft.world.attribute.EnvironmentAttributeReader;
import net.minecraft.world.attribute.SpatialAttributeInterpolator;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.SpawnPlacements;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.NaturalSpawner;
import net.minecraft.world.level.ServerLevelAccessor;
import net.minecraft.world.level.biome.BiomeManager;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.block.state.properties.SlabType;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.chunk.storage.SerializableChunkData;
import net.minecraft.world.level.levelgen.WorldGenSettings;
import net.minecraft.world.level.levelgen.WorldOptions;
import net.minecraft.world.level.levelgen.presets.WorldPresets;
import net.minecraft.world.level.levelgen.structure.BoundingBox;
import net.minecraft.world.level.levelgen.structure.StructurePiece;
import net.minecraft.world.level.levelgen.structure.StructureStart;
import net.minecraft.world.level.levelgen.structure.pieces.PiecesContainer;
import net.minecraft.world.level.levelgen.structure.pieces.StructurePieceSerializationContext;
import net.minecraft.world.level.levelgen.structure.pieces.StructurePieceType;
import net.minecraft.world.level.levelgen.LegacyRandomSource;
import net.minecraft.world.level.levelgen.WorldgenRandom;
import net.minecraft.world.level.levelgen.XoroshiroRandomSource;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.level.storage.TagValueInput;
import net.minecraft.world.phys.Vec3;

/** Observes vanilla population and natural spawning without opening a network listener. */
public final class MobProbe {
    static PrintWriter dump;

    static String vec12(Vec3 v) {
        return String.format(java.util.Locale.ROOT, "%.12f,%.12f,%.12f", v.x, v.y, v.z);
    }

    static void pushClear(ServerLevel world) {
        var box = new net.minecraft.world.phys.AABB(-4, 95, -4, 24, 115, 24);
        for (var e : world.getEntities((Entity) null, box, ent -> !(ent instanceof ServerPlayer))) {
            e.discard();
        }
        world.tick(() -> true);
    }

    static Mob pushSpawn(ServerLevel world, net.minecraft.world.entity.EntityType<? extends Mob> type,
            double x, double y, double z, boolean noAi, boolean zeroSpeed, boolean baby, boolean noGravity, long seed, long uuidLow) {
        var mob = type.create(world, EntitySpawnReason.COMMAND);
        mob.setUUID(new UUID(0, uuidLow));
        mob.getRandom().setSeed(seed);
        mob.setPos(x, y, z);
        mob.setDeltaMovement(Vec3.ZERO);
        mob.setOnGround(true);
        mob.setNoGravity(noGravity);
        mob.setNoAi(noAi);
        if (baby) mob.setBaby(true);
        if (zeroSpeed) {
            var attr = mob.getAttribute(Attributes.MOVEMENT_SPEED);
            if (attr != null) attr.setBaseValue(0.0);
        }
        if (!world.addFreshEntity(mob)) throw new IllegalStateException("Could not add " + mob);
        return mob;
    }

    static void pushFloor(ServerLevel world, boolean pit) {
        for (int x = 0; x <= 16; x++) {
            for (int z = 0; z <= 16; z++) {
                world.setBlock(new BlockPos(x, 99, z), Blocks.STONE.defaultBlockState(), Block.UPDATE_CLIENTS);
                for (int y = 100; y <= 106; y++) {
                    world.setBlock(new BlockPos(x, y, z), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
                }
            }
        }
        if (pit) {
            for (int x = 7; x <= 9; x++) {
                for (int z = 7; z <= 9; z++) {
                    if (x == 8 && z == 8) continue;
                    for (int y = 100; y <= 103; y++) {
                        world.setBlock(new BlockPos(x, y, z), Blocks.STONE.defaultBlockState(), Block.UPDATE_CLIENTS);
                    }
                }
            }
        }
    }

    static void chase(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        world.getGameRules().set(GameRules.ADVANCE_TIME, false, server);
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "time set midnight");
        forceArea(world, 1);
        pushFloor(world, false);
        var player = anchor(world, 0, 12.5, 100, 8.5, true);
        for (int t = 0; t < 30; t++) world.tick(() -> true);
        for (String plot : List.of("wolf", "iron_golem", "zombie", "recovery", "shove", "player")) {
            boolean search = plot.equals("player");
            player.setGameMode(search ? GameType.SURVIVAL : GameType.SPECTATOR);
            for (int seed = 0; seed < (search ? 512 : 64); seed++) {
                clearArenaEntities(world, player);
                // Alternate the goal update phase even for plots with two mobs.
                if (!search) EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
                var kind = switch (plot) {
                    case "wolf" -> EntityTypes.WOLF;
                    case "iron_golem" -> EntityTypes.IRON_GOLEM;
                    default -> EntityTypes.ZOMBIE;
                };
                var prey = search ? null : pushSpawn(world, plot.equals("iron_golem") ? EntityTypes.ZOMBIE :
                    EntityTypes.VILLAGER, 12.5, 100, 8.5, !plot.equals("shove"), true, false, false, seed, 7001);
                var mob = pushSpawn(world, kind, 4.5, 100, 8.5, false, false, false, false, seed, 7002);
                mob.setOnGround(false);
                if (!search) {
                    prey.getAttribute(Attributes.MAX_HEALTH).setBaseValue(100);
                    prey.setHealth(100);
                    mob.setTarget(prey);
                }
                int found = -1, moved = -1, first = -1, second = -1;
                for (int t = 1; t <= 160; t++) {
                    float hp = search ? 0 : prey.getHealth();
                    world.tick(() -> true);
                    if (found < 0 && mob.getTarget() != null) found = t;
                    if (moved < 0 && mob.getX() > 4.5001) moved = t;
                    if (search && moved > 0 && found > 0) break;
                    if (!search && prey.getHealth() < hp) {
                        if (first > 0) {
                            second = t;
                            break;
                        }
                        first = t;
                        if (plot.equals("recovery")) mob.knockback(0.6, 1, 0, world.damageSources().mobAttack(prey), 1);
                    }
                    if (seed < 2 && !search) dump.printf("step %s %d %d %.5f %.5f %.5f %.5f %b %b %.5f %.5f%n",
                        plot, seed, t, mob.getX(), mob.getY(), mob.getZ(), mob.getDeltaMovement().x,
                        mob.getNavigation().isDone(), mob.getTarget() != null, prey.getX(), prey.getY());
                }
                dump.printf("chase %s %d %d %d %d %d %d %.9f%n", plot, seed, mob.getId() & 1, found,
                    moved, first, second, search ? player.getX() : prey.getX());
                mob.discard();
                if (!search) prey.discard();
            }
        }
    }

    static void meleeWaits(ServerLevel world) throws Exception {
        var server = world.getServer();
        for (var rule : List.of(GameRules.SPAWN_MOBS, GameRules.ADVANCE_TIME, GameRules.MOB_GRIEFING))
            world.getGameRules().set(rule, false, server);
        cmd(world, "time set midnight");
        forceArea(world, 1);
        pushFloor(world, false);
        var player = anchor(world, 0, 12.5, 100, 8.5, false);
        player.setGameMode(GameType.SURVIVAL);
        tickN(world, 30);
        for (String plot : List.of("wither_skeleton", "silverfish", "endermite", "ravager", "enderman",
                "spider", "cave_spider", "creeper", "drowned", "frostbite", "zombie_villager", "swap", "long_swap")) {
            boolean swap = plot.endsWith("swap");
            var kind = (net.minecraft.world.entity.EntityType<Mob>) BuiltInRegistries.ENTITY_TYPE.getValue(
                Identifier.parse(swap ? "skeleton" : plot));
            for (int seed = 0; seed < 128; seed++) {
                clearArenaEntities(world, player);
                player.setPos(plot.endsWith("spider") ? 7.5 : 12.5, 100, 8.5);
                player.setYRot(90); player.setYHeadRot(90); player.yRotO = 90;
                player.setXRot(-7); player.xRotO = -7;
                var mob = pushSpawn(world, kind, 4.5, 100, 8.5, false, false, false, false, seed, 7002);
                if (swap) mob.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.IRON_SWORD));
                int found = 0, moved = 0, leap = 0, bow = 0, sword = 0, resumed = 0;
                for (int t = 1; t <= 100; t++) {
                    if (found > 0) { player.setYRot(0); player.setYHeadRot(0); }
                    if (swap && moved > 0 && t == moved + 2) {
                        bow = t;
                        mob.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.BOW));
                    }
                    if (bow > 0 && t == bow + (plot.equals("swap") ? 4 : 24)) {
                        sword = t;
                        mob.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.IRON_SWORD));
                    }
                    world.tick(() -> true);
                    if (found == 0 && mob.getTarget() != null) found = t;
                    if (moved == 0 && mob.getX() > 4.5001) moved = t;
                    if (leap == 0 && mob.getY() > 100.01) leap = t;
                    if (swap && seed < 4)
                        dump.printf("step %s %d %d %.4f %.4f %b %b%n", plot, seed, t, mob.getX(), mob.getSpeed(),
                            mob.isUsingItem(), mob.isAggressive());
                    if (sword > 0 && mob.getSpeed() > 0.29) resumed = t;
                    if (swap ? resumed > 0 : found > 0 && moved > 0) break;
                }
                dump.printf("wait %s %d %d %d %d %d %d %d%n", plot, seed, found, moved, leap, bow, sword, resumed);
                mob.discard();
            }
            dump.flush();
        }
    }

    static void noAiMotion(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 1);
        pushFloor(world, false);
        var src = server.createCommandSourceStack();
        server.getCommands().performPrefixedCommand(src, "setblock 7 100 8 piston[facing=east]");
        server.getCommands().performPrefixedCommand(src, "setblock 7 100 12 water");
        server.getCommands().performPrefixedCommand(src, "setblock 8 100 12 water[level=1]");
        var air = pushSpawn(world, EntityTypes.PIG, 8.5, 104, 2.5, true, false, false, false, 1, 9001);
        air.setOnGround(false);
        var hit = pushSpawn(world, EntityTypes.PIG, 8.5, 100, 5.5, true, false, false, false, 2, 9002);
        hit.knockback(0.4, -1, 0, world.damageSources().generic(), 1);
        var piston = pushSpawn(world, EntityTypes.PIG, 8.5, 100, 8.5, true, false, false, false, 3, 9003);
        var stream = pushSpawn(world, EntityTypes.PIG, 8.5, 100, 12.5, true, false, false, false, 4, 9004);
        world.setBlockAndUpdate(new BlockPos(6, 100, 8), Blocks.REDSTONE_BLOCK.defaultBlockState());
        for (int tick = 1; tick <= 4; tick++) {
            world.tick(() -> true);
            for (var mob : List.of(air, hit, piston, stream)) {
                dump.printf("%d %s %s%n", tick, vec12(mob.position()), vec12(mob.getDeltaMovement()));
            }
        }
    }

    static int horseFlags(Mob horse) {
        var data = horse.getEntityData().getNonDefaultValues();
        if (data != null) for (var field : data) if (field.id() == 18) return (byte)field.value();
        return 0;
    }

    static void horseTurns(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 1);
        pushFloor(world, false);
        var player = anchor(world, 0, 8.5, 106, 8.5, true);
        for (int i = 0; i < 30; i++) world.tick(() -> true);
        long id = 8000;
        for (String mode : List.of("death", "again", "driver", "player", "older", "newer", "fall", "loaded")) {
            boolean human = mode.equals("driver") || mode.equals("player");
            boolean moving = mode.equals("older") || mode.equals("newer");
            player.setGameMode(human ? GameType.SURVIVAL : GameType.SPECTATOR);
            int trials = mode.equals("again") ? 256 : moving ? 128 : 64;
            for (int seed = 0; seed < trials; seed++) {
                // Repeat each pair of hits at all four stages of settling.
                int draw = mode.equals("again") ? seed / 4 : seed;
                if (moving) EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
                var pig = mode.equals("older") ? pushSpawn(world, EntityTypes.PIG, 8.5, 100, 8.5, true, true, false, false, seed, id++) : null;
                var horse = (net.minecraft.world.entity.animal.equine.AbstractHorse)pushSpawn(world,
                    EntityTypes.HORSE, 8.5, 100, 8.5, !moving && !human, !moving, false, false, draw * 7919L, id++);
                horse.setYRot(0);
                horse.setYHeadRot(0);
                horse.yBodyRot = 0;
                if (mode.equals("driver")) {
                    horse.setTamed(true);
                    horse.setItemSlot(EquipmentSlot.SADDLE, new ItemStack(Items.SADDLE));
                }
                if (human) player.setPos(horse.position());
                else if (pig == null) pig = pushSpawn(world, EntityTypes.PIG, 8.5, 100, 8.5, true, true, false, false, seed, id++);
                LivingEntity rider = human ? player : pig;
                if (!rider.startRiding(horse, true, false)) throw new IllegalStateException("Missing rider");
                if (mode.equals("loaded")) horse.hurtTime = 10;
                else if (mode.equals("fall")) {
                    horse.setNoAi(false);
                    horse.setTamed(true);
                    horse.setOnGround(false);
                    horse.fallDistance = 10;
                    horse.setDeltaMovement(0, -0.1, 0);
                } else if (!moving && !mode.equals("player")) horse.hurtServer(world, world.damageSources().generic(), 1);
                for (int tick = 1; tick <= (moving ? 320 : 30); tick++) {
                    if (tick == 8 && mode.equals("death")) horse.hurtServer(world, world.damageSources().generic(), 100);
                    if (tick == 21 + seed % 4 && mode.equals("again")) horse.hurtServer(world, world.damageSources().generic(), 1);
                    int before = rider.tickCount;
                    int flags = horseFlags(horse);
                    world.tick(() -> true);
                    if (human && rider.isPassenger()) horse.positionRider(rider);
                    if (!moving || !rider.isPassenger() || tick == 320)
                        dump.printf("%s %d %d %b %d %d %s %.3f %d %d %.1f%n", mode, seed, tick, rider.isPassenger(),
                            rider.tickCount - before, horseFlags(horse), vec12(rider.position().subtract(horse.position())),
                            horse.position().distanceTo(new Vec3(8.5, 100, 8.5)), horse.getId() & 1, flags, horse.getHealth());
                    if (!rider.isPassenger()) break;
                }
                rider.stopRiding();
                if (!human) rider.discard();
                horse.discard();
            }
        }
        server.getPlayerList().remove(player);
    }

    static void riderPhysics(ServerLevel world) throws Exception {
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, world.getServer());
        forceArea(world, 1);
        long id = 7000;
        for (boolean pit : List.of(false, true)) {
            pushFloor(world, pit);
            for (String mode : List.of("still", "tame", "wild", "hurt")) {
                for (int seed = 0; seed < 128; seed++) {
                    var horse = (net.minecraft.world.entity.animal.equine.AbstractHorse)pushSpawn(world,
                        EntityTypes.HORSE, 8.5, 100, 8.5, mode.equals("still"), true, false, false, seed * 7919L, id++);
                    horse.setTamed(mode.equals("tame"));
                    horse.setYRot(0);
                    horse.setYHeadRot(0);
                    horse.yBodyRot = 0;
                    var pig = pushSpawn(world, EntityTypes.PIG, 8.5, 100, 8.5, true, true, false, false, seed, id++);
                    pig.startRiding(horse, true, false);
                    if (!mode.equals("wild")) horse.hurtServer(world, world.damageSources().generic(), 1);
                    for (int tick = 1; tick <= 40; tick++) {
                        world.tickNonPassenger(horse);
                        int flags = horseFlags(horse);
                        dump.printf("seat %b %s %d %d %b %s %.1f %.1f %d%n", pit, mode, seed, tick, pig.isPassenger(),
                            vec12(pig.position().subtract(horse.position())), horse.getHealth(), pig.getHealth(), flags);
                        if (!pig.isPassenger()) break;
                    }
                    pig.discard();
                    horse.discard();
                }
            }
        }
        for (boolean water : List.of(true, false)) {
            pushFloor(world, false);
            var liquid = water ? Blocks.WATER : Blocks.LAVA;
            var kind = water ? EntityTypes.PIG : EntityTypes.STRIDER;
            for (var pos : BlockPos.betweenClosed(4, 100, 4, 12, 102, 12))
                world.setBlock(pos, liquid.defaultBlockState(), Block.UPDATE_CLIENTS);
            if (!world.getBlockState(new BlockPos(8, 100, 8)).is(liquid)) throw new IllegalStateException("dry pool");
            for (boolean still : List.of(false, true)) {
                for (int seed = 0; seed < 256; seed++) {
                    var left = pushSpawn(world, kind, 8, 100, 8, still, true, false, false, seed * 7919L, id++);
                    var right = pushSpawn(world, kind, 8.6, 100, 8, still, true, false, false, seed * 7919L + 1, id++);
                    for (int tick = 1; tick <= 5; tick++) {
                        world.tickNonPassenger(left);
                        world.tickNonPassenger(right);
                        dump.printf("drift %s %b %d %d %s %s %s %s%n", water ? "pig" : "strider", still, seed, tick,
                            vec12(left.position()), vec12(left.getDeltaMovement()), vec12(right.position()), vec12(right.getDeltaMovement()));
                    }
                    left.discard();
                    right.discard();
                }
            }
        }
    }

    static void noAiPush(ServerLevel world) throws Exception {
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, world.getServer());
        forceArea(world, 1);
        pushFloor(world, false);
        var player = new CombatClient().join(world, new GameProfile(new UUID(0, 1001), "PushPlayer"));
        player.setGameMode(GameType.SURVIVAL);
        for (String kind : List.of("player", "pig", "boat", "cart")) {
            player.setPos(2, 100, 2);
            pushClear(world);
            var target = pushSpawn(world, EntityTypes.PIG, 8.6, 100, 8, true, true, false, true, 701, 7001);
            Entity source = switch (kind) {
                case "player" -> player;
                case "pig" -> pushSpawn(world, EntityTypes.PIG, 8, 100, 8, false, true, false, true, 702, 7002);
                default -> {
                    // Fill the seat so the vehicle pushes instead of picking up the pig.
                    var vehicle = (kind.equals("boat") ? EntityTypes.OAK_CHEST_BOAT : EntityTypes.MINECART)
                        .create(world, EntitySpawnReason.COMMAND);
                    vehicle.setPos(8, 100, 8);
                    world.addFreshEntity(vehicle);
                    var rider = pushSpawn(world, EntityTypes.BAT, 8, 100, 8, true, true, false, true, 703, 7003);
                    if (!rider.startRiding(vehicle, true, false)) throw new IllegalStateException(kind);
                    if (kind.equals("cart")) vehicle.setDeltaMovement(0.3, 0, 0);
                    yield vehicle;
                }
            };
            source.setPos(8, 100, 8);
            if (source == player) player.doTick();
            else world.tickNonPassenger(source);
            dump.printf("%s %.12f %.12f", kind, source.getX(), target.getDeltaMovement().x);
            source.setPos(2, 100, 2);
            if (source != player) source.discard();
            world.tickNonPassenger(target);
            dump.printf(" %.12f %.12f", target.getX(), target.getDeltaMovement().x);
            target.setNoAi(false);
            world.tickNonPassenger(target);
            dump.printf(" %.12f %.12f%n", target.getX(), target.getDeltaMovement().x);
        }
        world.getServer().getPlayerList().remove(player);
    }

    static void push(ServerLevel world) throws Exception {
        var server = world.getServer();
        var commands = server.getCommands();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        server.setDifficulty(Difficulty.NORMAL, true);
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        world.getGameRules().set(GameRules.ADVANCE_TIME, false, server);
        world.getGameRules().set(GameRules.RANDOM_TICK_SPEED, 0, server);
        world.getGameRules().set(GameRules.NATURAL_HEALTH_REGENERATION, false, server);
        world.getGameRules().set(GameRules.MAX_ENTITY_CRAMMING, 24, server);
        commands.performPrefixedCommand(source, "time set noon");
        forceArea(world, 1);
        pushFloor(world, false);
        long nextUuid = 10_000;

        // 1. Single-turn ordering check: does pushing happen before or after movement on A's turn?
        {
            pushClear(world);
            var a = pushSpawn(world, EntityTypes.PIG, 8.0, 100.0, 8.0, false, true, false, false, 101, nextUuid++);
            var b = pushSpawn(world, EntityTypes.PIG, 8.2, 100.0, 8.0, false, true, false, false, 102, nextUuid++);
            dump.printf("turn start A %s %s B %s %s%n", vec12(a.position()), vec12(a.getDeltaMovement()),
                vec12(b.position()), vec12(b.getDeltaMovement()));
            world.tickNonPassenger(a);
            dump.printf("turn afterA A %s %s B %s %s%n", vec12(a.position()), vec12(a.getDeltaMovement()),
                vec12(b.position()), vec12(b.getDeltaMovement()));
            world.tickNonPassenger(b);
            dump.printf("turn afterB A %s %s B %s %s%n", vec12(a.position()), vec12(a.getDeltaMovement()),
                vec12(b.position()), vec12(b.getDeltaMovement()));
            world.tickNonPassenger(a);
            dump.printf("turn afterA2 A %s %s B %s %s%n", vec12(a.position()), vec12(a.getDeltaMovement()),
                vec12(b.position()), vec12(b.getDeltaMovement()));
            world.tickNonPassenger(b);
            dump.printf("turn afterB2 A %s %s B %s %s%n", vec12(a.position()), vec12(a.getDeltaMovement()),
                vec12(b.position()), vec12(b.getDeltaMovement()));
        }

        // 2. Two overlapping pigs with various offsets and NoAI combinations.
        record PairCase(String name, double dx, double dy, double dz, boolean noAiA, boolean noAiB, boolean noGravB) {}
        var pairCases = List.of(
            new PairCase("exact", 0.0, 0.0, 0.0, false, false, false),
            new PairCase("tiny_005", 0.005, 0.0, 0.0, false, false, false),
            new PairCase("tiny_010", 0.01, 0.0, 0.0, false, false, false),
            new PairCase("tiny_015", 0.015, 0.0, 0.0, false, false, false),
            new PairCase("tiny_050", 0.05, 0.0, 0.0, false, false, false),
            new PairCase("x_200", 0.2, 0.0, 0.0, false, false, false),
            new PairCase("z_200", 0.0, 0.0, 0.2, false, false, false),
            new PairCase("diag", 0.2, 0.0, 0.1, false, false, false),
            new PairCase("edge_89", 0.89, 0.0, 0.0, false, false, false),
            new PairCase("edge_90", 0.90, 0.0, 0.0, false, false, false),
            new PairCase("edge_91", 0.91, 0.0, 0.0, false, false, false),
            new PairCase("dy_89", 0.2, 0.89, 0.0, false, false, true),
            new PairCase("dy_90", 0.2, 0.90, 0.0, false, false, true),
            new PairCase("dy_91", 0.2, 0.91, 0.0, false, false, true),
            new PairCase("noai_both", 0.2, 0.0, 0.0, true, true, false),
            new PairCase("noai_first", 0.2, 0.0, 0.0, true, false, false),
            new PairCase("noai_second", 0.2, 0.0, 0.0, false, true, false)
        );
        for (var c : pairCases) {
            pushClear(world);
            var a = pushSpawn(world, EntityTypes.PIG, 8.0, 100.0, 8.0, c.noAiA, true, false, false, 201, nextUuid++);
            var b = pushSpawn(world, EntityTypes.PIG, 8.0 + c.dx, 100.0 + c.dy, 8.0 + c.dz, c.noAiB, true, false, c.noGravB, 202, nextUuid++);
            for (int tick = 1; tick <= 6; tick++) {
                world.tick(() -> true);
                dump.printf("pair %s %d A %s %s B %s %s%n", c.name, tick,
                    vec12(a.position()), vec12(a.getDeltaMovement()),
                    vec12(b.position()), vec12(b.getDeltaMovement()));
            }
        }

        // 3. Several overlapping pigs in a cluster.
        {
            pushClear(world);
            double[][] coords = {
                {8.0, 8.0}, {8.1, 8.0}, {8.0, 8.15}, {8.15, 8.1}, {7.9, 7.95}
            };
            var pigs = new ArrayList<Mob>();
            for (int i = 0; i < coords.length; i++) {
                pigs.add(pushSpawn(world, EntityTypes.PIG, coords[i][0], 100.0, coords[i][1],
                    false, true, false, false, 300 + i, nextUuid++));
            }
            for (int tick = 1; tick <= 8; tick++) {
                world.tick(() -> true);
                for (int i = 0; i < pigs.size(); i++) {
                    var m = pigs.get(i);
                    dump.printf("cluster %d %d %s %s%n", tick, i, vec12(m.position()), vec12(m.getDeltaMovement()));
                }
            }
        }

        // 4. Babies and different sizes (including dx > 1.0 between two wide mobs).
        {
            record SizeCase(String name, net.minecraft.world.entity.EntityType<? extends Mob> typeA, boolean babyA,
                net.minecraft.world.entity.EntityType<? extends Mob> typeB, boolean babyB, double dx) {}
            var sizeCases = List.of(
                new SizeCase("baby_adult_pig", EntityTypes.PIG, true, EntityTypes.PIG, false, 0.2),
                new SizeCase("baby_baby_pig", EntityTypes.PIG, true, EntityTypes.PIG, true, 0.2),
                new SizeCase("baby_edge_in", EntityTypes.PIG, true, EntityTypes.PIG, false, 0.67),
                new SizeCase("baby_edge_out", EntityTypes.PIG, true, EntityTypes.PIG, false, 0.68),
                new SizeCase("chicken_cow", EntityTypes.CHICKEN, false, EntityTypes.COW, false, 0.2),
                new SizeCase("golem_golem_110", EntityTypes.IRON_GOLEM, false, EntityTypes.IRON_GOLEM, false, 1.1),
                new SizeCase("golem_golem_120", EntityTypes.IRON_GOLEM, false, EntityTypes.IRON_GOLEM, false, 1.2)
            );
            for (var c : sizeCases) {
                pushClear(world);
                var a = pushSpawn(world, c.typeA, 8.0, 100.0, 8.0, false, true, c.babyA, false, 401, nextUuid++);
                var b = pushSpawn(world, c.typeB, 8.0 + c.dx, 100.0, 8.0, false, true, c.babyB, false, 402, nextUuid++);
                for (int tick = 1; tick <= 6; tick++) {
                    world.tick(() -> true);
                    dump.printf("size %s %d A %s %s B %s %s%n", c.name, tick,
                        vec12(a.position()), vec12(a.getDeltaMovement()),
                        vec12(b.position()), vec12(b.getDeltaMovement()));
                }
            }
        }

        // 5. Sweep of mob types & non-living entities & special states: who pushes and who is pushed.
        {
            var mobTypes = List.<net.minecraft.world.entity.EntityType<? extends Mob>>of(
                EntityTypes.PIG, EntityTypes.COW, EntityTypes.SHEEP, EntityTypes.CHICKEN, EntityTypes.MOOSHROOM,
                EntityTypes.VILLAGER, EntityTypes.WANDERING_TRADER, EntityTypes.ZOMBIE, EntityTypes.HUSK,
                EntityTypes.DROWNED, EntityTypes.ZOMBIE_VILLAGER, EntityTypes.FROSTBITE, EntityTypes.SKELETON,
                EntityTypes.STRAY, EntityTypes.BOGGED, EntityTypes.PARCHED, EntityTypes.WITHER_SKELETON,
                EntityTypes.CREEPER, EntityTypes.SPIDER, EntityTypes.CAVE_SPIDER, EntityTypes.SLIME,
                EntityTypes.MAGMA_CUBE, EntityTypes.SILVERFISH, EntityTypes.ENDERMITE, EntityTypes.ENDERMAN,
                EntityTypes.WITCH, EntityTypes.PILLAGER, EntityTypes.VINDICATOR, EntityTypes.EVOKER,
                EntityTypes.RAVAGER, EntityTypes.VEX, EntityTypes.BLAZE, EntityTypes.GHAST, EntityTypes.WITHER,
                EntityTypes.PHANTOM, EntityTypes.BAT, EntityTypes.BEE, EntityTypes.STRIDER, EntityTypes.HOGLIN,
                EntityTypes.ZOGLIN, EntityTypes.PIGLIN, EntityTypes.PIGLIN_BRUTE, EntityTypes.ZOMBIFIED_PIGLIN,
                EntityTypes.IRON_GOLEM, EntityTypes.SNOW_GOLEM, EntityTypes.COPPER_GOLEM, EntityTypes.CREAKING,
                EntityTypes.HORSE, EntityTypes.DONKEY, EntityTypes.MULE, EntityTypes.SKELETON_HORSE,
                EntityTypes.ZOMBIE_HORSE, EntityTypes.LLAMA, EntityTypes.TRADER_LLAMA, EntityTypes.CAMEL,
                EntityTypes.CAMEL_HUSK, EntityTypes.ZOMBIE_NAUTILUS, EntityTypes.WOLF, EntityTypes.CAT,
                EntityTypes.OCELOT, EntityTypes.PARROT, EntityTypes.RABBIT, EntityTypes.COD, EntityTypes.SALMON,
                EntityTypes.PUFFERFISH, EntityTypes.TROPICAL_FISH, EntityTypes.SQUID, EntityTypes.GLOW_SQUID,
                EntityTypes.AXOLOTL, EntityTypes.TADPOLE, EntityTypes.GUARDIAN, EntityTypes.ELDER_GUARDIAN
            );
            for (var type : mobTypes) {
                pushClear(world);
                String name = BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
                // Use NoAI=true with NoGravity=true so flyers/swimmers/hoppers stay at y=100
                // and every type is 100% deterministic. (We verified above that NoAI still runs pushing.)
                var pig = pushSpawn(world, EntityTypes.PIG, 8.0, 100.0, 8.0, true, true, false, true, 501, nextUuid++);
                var other = pushSpawn(world, type, 8.2, 100.0, 8.0, true, true, false, true, 502, nextUuid++);
                world.tickNonPassenger(pig);
                var pigAfterPig = pig.getDeltaMovement();
                var otherAfterPig = other.getDeltaMovement();
                // Reset velocities and let other tick against pig.
                pig.setPos(8.0, 100.0, 8.0);
                pig.setDeltaMovement(Vec3.ZERO);
                other.setPos(8.2, 100.0, 8.0);
                other.setDeltaMovement(Vec3.ZERO);
                world.tickNonPassenger(other);
                var pigAfterOther = pig.getDeltaMovement();
                var otherAfterOther = other.getDeltaMovement();
                dump.printf("type %s pigTick pig=%s other=%s otherTick pig=%s other=%s%n",
                    name, vec12(pigAfterPig), vec12(otherAfterPig), vec12(pigAfterOther), vec12(otherAfterOther));
            }

            // Special states: roosting bat, sleeping villager, climbing pig, dying pig, sitting wolf/cat/camel,
            // riding/mounted mobs, non-living entities (item_frame, glow_item_frame, painting, item, xp_orb, arrow, end_crystal, tnt, falling_block).
            // Roosting bat:
            pushClear(world);
            world.setBlock(new BlockPos(8, 101, 8), Blocks.STONE.defaultBlockState(), Block.UPDATE_CLIENTS);
            var pig = pushSpawn(world, EntityTypes.PIG, 8.0, 100.0, 8.0, false, true, false, true, 511, nextUuid++);
            var bat = (net.minecraft.world.entity.ambient.Bat) pushSpawn(world, EntityTypes.BAT, 8.2, 100.0, 8.0, false, true, false, true, 512, nextUuid++);
            bat.setResting(true);
            world.tickNonPassenger(pig);
            dump.printf("special bat_resting pigTick pig=%s other=%s%n", vec12(pig.getDeltaMovement()), vec12(bat.getDeltaMovement()));
            pig.setPos(8.0, 100.0, 8.0); pig.setDeltaMovement(Vec3.ZERO);
            bat.setPos(8.2, 100.0, 8.0); bat.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(bat);
            dump.printf("special bat_resting otherTick pig=%s other=%s%n", vec12(pig.getDeltaMovement()), vec12(bat.getDeltaMovement()));
            world.setBlock(new BlockPos(8, 101, 8), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);

            // Sleeping villager:
            pushClear(world);
            commands.performPrefixedCommand(source, "time set midnight");
            commands.performPrefixedCommand(source, "setblock 8 100 8 red_bed[facing=south,part=head]");
            commands.performPrefixedCommand(source, "setblock 8 100 7 red_bed[facing=south,part=foot]");
            var villager = pushSpawn(world, EntityTypes.VILLAGER, 8.5, 100.0, 8.5, false, true, false, true, 513, nextUuid++);
            villager.startSleeping(new BlockPos(8, 100, 8));
            pig = pushSpawn(world, EntityTypes.PIG, 8.3, 100.0, 8.5, false, true, false, true, 514, nextUuid++);
            world.tickNonPassenger(pig);
            dump.printf("special villager_sleeping pigTick sleeping=%b pig=%s other=%s%n",
                villager.isSleeping(), vec12(pig.getDeltaMovement()), vec12(villager.getDeltaMovement()));
            pig.setPos(8.3, 100.0, 8.5); pig.setDeltaMovement(Vec3.ZERO);
            villager.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(villager);
            dump.printf("special villager_sleeping otherTick sleeping=%b pig=%s other=%s%n",
                villager.isSleeping(), vec12(pig.getDeltaMovement()), vec12(villager.getDeltaMovement()));
            world.setBlock(new BlockPos(8, 100, 8), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
            world.setBlock(new BlockPos(8, 100, 7), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
            commands.performPrefixedCommand(source, "time set noon");

            // Climbing pig on ladder:
            pushClear(world);
            world.setBlock(new BlockPos(8, 100, 7), Blocks.STONE.defaultBlockState(), Block.UPDATE_CLIENTS);
            world.setBlock(new BlockPos(8, 100, 8), Blocks.LADDER.defaultBlockState()
                .setValue(BlockStateProperties.HORIZONTAL_FACING, net.minecraft.core.Direction.SOUTH), Block.UPDATE_CLIENTS);
            pig = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, true, 515, nextUuid++);
            var climber = pushSpawn(world, EntityTypes.PIG, 8.7, 100.0, 8.5, false, true, false, true, 516, nextUuid++);
            world.tickNonPassenger(pig);
            dump.printf("special pig_on_ladder pigTick pigClimb=%b otherClimb=%b pig=%s other=%s%n",
                pig.onClimbable(), climber.onClimbable(), vec12(pig.getDeltaMovement()), vec12(climber.getDeltaMovement()));
            // One pig OFF ladder, one ON ladder:
            pushClear(world);
            pig = pushSpawn(world, EntityTypes.PIG, 7.8, 100.0, 8.5, false, true, false, true, 517, nextUuid++);
            climber = pushSpawn(world, EntityTypes.PIG, 8.2, 100.0, 8.5, false, true, false, true, 518, nextUuid++);
            world.tickNonPassenger(pig);
            dump.printf("special off_vs_ladder pigTick pigClimb=%b otherClimb=%b pig=%s other=%s%n",
                pig.onClimbable(), climber.onClimbable(), vec12(pig.getDeltaMovement()), vec12(climber.getDeltaMovement()));
            pig.setPos(7.8, 100.0, 8.5); pig.setDeltaMovement(Vec3.ZERO);
            climber.setPos(8.2, 100.0, 8.5); climber.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(climber);
            dump.printf("special off_vs_ladder otherTick pigClimb=%b otherClimb=%b pig=%s other=%s%n",
                pig.onClimbable(), climber.onClimbable(), vec12(pig.getDeltaMovement()), vec12(climber.getDeltaMovement()));
            world.setBlock(new BlockPos(8, 100, 8), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
            world.setBlock(new BlockPos(8, 100, 7), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);

            // Dying pig:
            pushClear(world);
            pig = pushSpawn(world, EntityTypes.PIG, 8.0, 100.0, 8.0, false, true, false, true, 519, nextUuid++);
            var dying = pushSpawn(world, EntityTypes.PIG, 8.2, 100.0, 8.0, false, true, false, true, 520, nextUuid++);
            dying.setHealth(0.0f);
            world.tickNonPassenger(pig);
            dump.printf("special dying_pig pigTick pig=%s other=%s%n", vec12(pig.getDeltaMovement()), vec12(dying.getDeltaMovement()));
            pig.setPos(8.0, 100.0, 8.0); pig.setDeltaMovement(Vec3.ZERO);
            dying.setPos(8.2, 100.0, 8.0); dying.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(dying);
            dump.printf("special dying_pig otherTick pig=%s other=%s%n", vec12(pig.getDeltaMovement()), vec12(dying.getDeltaMovement()));

            // Sitting wolf & sitting camel:
            pushClear(world);
            pig = pushSpawn(world, EntityTypes.PIG, 8.0, 100.0, 8.0, false, true, false, true, 521, nextUuid++);
            var wolf = (net.minecraft.world.entity.animal.wolf.Wolf) pushSpawn(world, EntityTypes.WOLF, 8.2, 100.0, 8.0, false, true, false, true, 522, nextUuid++);
            wolf.setOrderedToSit(true);
            wolf.setInSittingPose(true);
            world.tickNonPassenger(pig);
            dump.printf("special sitting_wolf pigTick pig=%s other=%s%n", vec12(pig.getDeltaMovement()), vec12(wolf.getDeltaMovement()));
            pig.setPos(8.0, 100.0, 8.0); pig.setDeltaMovement(Vec3.ZERO);
            wolf.setPos(8.2, 100.0, 8.0); wolf.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(wolf);
            dump.printf("special sitting_wolf otherTick pig=%s other=%s%n", vec12(pig.getDeltaMovement()), vec12(wolf.getDeltaMovement()));

            // Rider and mount: zombie riding horse vs bystander pig overlapping horse, and overlapping rider.
            pushClear(world);
            var horse = pushSpawn(world, EntityTypes.HORSE, 8.0, 100.0, 8.0, false, true, false, false, 523, nextUuid++);
            var rider = pushSpawn(world, EntityTypes.PIG, 8.0, 100.0, 8.0, false, true, false, false, 524, nextUuid++);
            rider.startRiding(horse, true, false);
            horse.positionRider(rider);
            var bystander = pushSpawn(world, EntityTypes.PIG, 8.3, 100.0, 8.0, false, true, false, false, 525, nextUuid++);
            world.tickNonPassenger(bystander);
            dump.printf("special mounted_horse bystanderTick by=%s horse=%s rider=%s%n",
                vec12(bystander.getDeltaMovement()), vec12(horse.getDeltaMovement()), vec12(rider.getDeltaMovement()));
            bystander.setPos(8.3, 100.0, 8.0); bystander.setDeltaMovement(Vec3.ZERO);
            horse.setPos(8.0, 100.0, 8.0); horse.setDeltaMovement(Vec3.ZERO); rider.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(horse);
            dump.printf("special mounted_horse horseTick by=%s horse=%s rider=%s%n",
                vec12(bystander.getDeltaMovement()), vec12(horse.getDeltaMovement()), vec12(rider.getDeltaMovement()));

            // Bystander overlapping rider's vertical height (horse height ~1.6, rider at y~101.2):
            pushClear(world);
            horse = pushSpawn(world, EntityTypes.HORSE, 8.0, 100.0, 8.0, false, true, false, true, 526, nextUuid++);
            rider = pushSpawn(world, EntityTypes.PIG, 8.0, 100.0, 8.0, false, true, false, true, 527, nextUuid++);
            rider.startRiding(horse, true, false);
            horse.positionRider(rider);
            bystander = pushSpawn(world, EntityTypes.PIG, 8.2, rider.getY(), 8.0, false, true, false, true, 528, nextUuid++);
            world.tickNonPassenger(bystander);
            dump.printf("special overlap_rider bystanderTick by=%s horse=%s rider=%s%n",
                vec12(bystander.getDeltaMovement()), vec12(horse.getDeltaMovement()), vec12(rider.getDeltaMovement()));

            // Detail checks for subtle cases:
            // 1. Dying pig after deathTime > 0:
            pushClear(world);
            pig = pushSpawn(world, EntityTypes.PIG, 8.0, 100.0, 8.0, false, true, false, true, 530, nextUuid++);
            var deadPig = pushSpawn(world, EntityTypes.PIG, 8.2, 100.0, 8.0, false, true, false, true, 531, nextUuid++);
            deadPig.setHealth(0.0f);
            deadPig.deathTime = 5;
            world.tickNonPassenger(pig);
            var dpPig1 = pig.getDeltaMovement();
            var dpOther1 = deadPig.getDeltaMovement();
            pig.setDeltaMovement(Vec3.ZERO); deadPig.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(deadPig);
            dump.printf("detail dead_pig5 pigTick pig=%s other=%s otherTick pig=%s other=%s%n",
                vec12(dpPig1), vec12(dpOther1), vec12(pig.getDeltaMovement()), vec12(deadPig.getDeltaMovement()));

            // 2. Ladder climber with initial vel alone vs with pig:
            pushClear(world);
            world.setBlock(new BlockPos(8, 100, 7), Blocks.STONE.defaultBlockState(), Block.UPDATE_CLIENTS);
            world.setBlock(new BlockPos(8, 100, 8), Blocks.LADDER.defaultBlockState()
                .setValue(BlockStateProperties.HORIZONTAL_FACING, net.minecraft.core.Direction.SOUTH), Block.UPDATE_CLIENTS);
            var climbSolo = pushSpawn(world, EntityTypes.PIG, 8.2, 100.0, 8.5, true, true, false, true, 532, nextUuid++);
            climbSolo.setDeltaMovement(0.2, 0.0, 0.0);
            world.tickNonPassenger(climbSolo);
            dump.printf("detail climb_solo_noai vel=%s%n", vec12(climbSolo.getDeltaMovement()));
            pushClear(world);
            var climbNoai = pushSpawn(world, EntityTypes.PIG, 8.2, 100.0, 8.5, true, true, false, true, 533, nextUuid++);
            var offNoai = pushSpawn(world, EntityTypes.PIG, 7.8, 100.0, 8.5, false, true, false, true, 534, nextUuid++);
            world.tickNonPassenger(climbNoai);
            dump.printf("detail climb_vs_off_noai climbTick climb=%s off=%s%n",
                vec12(climbNoai.getDeltaMovement()), vec12(offNoai.getDeltaMovement()));
            world.setBlock(new BlockPos(8, 100, 8), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
            world.setBlock(new BlockPos(8, 100, 7), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);

            // 3. Single-turn checks for boat+golem, cart+pig, pig+cart, cart+boat:
            pushClear(world);
            var bTurn = EntityTypes.OAK_BOAT.create(world, EntitySpawnReason.COMMAND);
            bTurn.setUUID(new UUID(0, nextUuid++));
            bTurn.setPos(8.0, 100.0, 8.0);
            world.addFreshEntity(bTurn);
            var gTurn = pushSpawn(world, EntityTypes.IRON_GOLEM, 8.6, 100.0, 8.0, false, true, false, true, 535, nextUuid++);
            world.tickNonPassenger(bTurn);
            dump.printf("detail boat_turn afterBoat bVel=%s gVel=%s%n", vec12(bTurn.getDeltaMovement()), vec12(gTurn.getDeltaMovement()));
            bTurn.setPos(8.0, 100.0, 8.0); bTurn.setDeltaMovement(Vec3.ZERO);
            gTurn.setPos(8.6, 100.0, 8.0); gTurn.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(gTurn);
            dump.printf("detail boat_turn afterGolem bVel=%s gVel=%s%n", vec12(bTurn.getDeltaMovement()), vec12(gTurn.getDeltaMovement()));

            pushClear(world);
            for (int x = 5; x <= 11; x++) {
                world.setBlock(new BlockPos(x, 100, 8), Blocks.RAIL.defaultBlockState(), Block.UPDATE_CLIENTS);
            }
            var cTurn = EntityTypes.CHEST_MINECART.create(world, EntitySpawnReason.COMMAND);
            cTurn.setUUID(new UUID(0, nextUuid++));
            cTurn.setPos(8.5, 100.0625, 8.5);
            world.addFreshEntity(cTurn);
            var pTurn = pushSpawn(world, EntityTypes.PIG, 8.8, 100.0, 8.5, false, true, false, true, 536, nextUuid++);
            world.tickNonPassenger(cTurn);
            dump.printf("detail cart_turn afterCart cVel=%s pVel=%s%n", vec12(cTurn.getDeltaMovement()), vec12(pTurn.getDeltaMovement()));
            cTurn.setPos(8.5, 100.0625, 8.5); cTurn.setDeltaMovement(Vec3.ZERO);
            pTurn.setPos(8.8, 100.0, 8.5); pTurn.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(pTurn);
            dump.printf("detail cart_turn afterPig cVel=%s pVel=%s%n", vec12(cTurn.getDeltaMovement()), vec12(pTurn.getDeltaMovement()));
            // Moving cart vs pig:
            cTurn.setPos(8.5, 100.0625, 8.5); cTurn.setDeltaMovement(0.2, 0.0, 0.0);
            pTurn.setPos(8.8, 100.0, 8.5); pTurn.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(pTurn);
            dump.printf("detail cart_moving_turn afterPig cVel=%s pVel=%s%n", vec12(cTurn.getDeltaMovement()), vec12(pTurn.getDeltaMovement()));
            for (int x = 5; x <= 11; x++) {
                world.setBlock(new BlockPos(x, 100, 8), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
            }

            // Boat vs minecart:
            pushClear(world);
            var bmc = EntityTypes.OAK_BOAT.create(world, EntitySpawnReason.COMMAND);
            bmc.setUUID(new UUID(0, nextUuid++));
            bmc.setPos(8.0, 100.0, 8.0);
            world.addFreshEntity(bmc);
            var cmc = EntityTypes.CHEST_MINECART.create(world, EntitySpawnReason.COMMAND);
            cmc.setUUID(new UUID(0, nextUuid++));
            cmc.setPos(8.6, 100.0, 8.0);
            world.addFreshEntity(cmc);
            world.tickNonPassenger(bmc);
            dump.printf("detail boat_cart afterBoat bVel=%s cVel=%s%n", vec12(bmc.getDeltaMovement()), vec12(cmc.getDeltaMovement()));
            bmc.setPos(8.0, 100.0, 8.0); bmc.setDeltaMovement(Vec3.ZERO);
            cmc.setPos(8.6, 100.0, 8.0); cmc.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(cmc);
            dump.printf("detail boat_cart afterCart bVel=%s cVel=%s%n", vec12(bmc.getDeltaMovement()), vec12(cmc.getDeltaMovement()));

            // 4. Bat cramming & rider in boat/cart cramming & cramming probability:
            pushFloor(world, true);
            world.getGameRules().set(GameRules.MAX_ENTITY_CRAMMING, 2, server);
            pushClear(world);
            var bp0 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 540, nextUuid++);
            var bat1 = pushSpawn(world, EntityTypes.BAT, 8.5, 100.0, 8.5, true, true, false, true, 541, nextUuid++);
            var bat2 = pushSpawn(world, EntityTypes.BAT, 8.5, 100.0, 8.5, true, true, false, true, 542, nextUuid++);
            for (int t = 0; t < 40; t++) world.tick(() -> true);
            dump.printf("detail cram_bats pigHp=%.1f bat1Hp=%.1f bat2Hp=%.1f%n", bp0.getHealth(), bat1.getHealth(), bat2.getHealth());

            pushClear(world);
            var horseCram = pushSpawn(world, EntityTypes.HORSE, 8.5, 100.0, 8.5, true, true, false, false, 543, nextUuid++);
            float horseStart = horseCram.getHealth();
            var riderCram = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 544, nextUuid++);
            riderCram.startRiding(horseCram, true, false);
            var cP1 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 545, nextUuid++);
            var cP2 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 546, nextUuid++);
            for (int t = 0; t < 40; t++) world.tick(() -> true);
            dump.printf("detail cram_horse_rider horseStart=%.1f horseEnd=%.1f riderEnd=%.1f p1End=%.1f p2End=%.1f%n",
                horseStart, horseCram.getHealth(), riderCram.getHealth(), cP1.getHealth(), cP2.getHealth());

            // 1 pig in boat + 2 pigs (total 4 entities, boat + 3 pigs) with rule=2:
            pushClear(world);
            var boatCram = EntityTypes.OAK_CHEST_BOAT.create(world, EntitySpawnReason.COMMAND);
            boatCram.setUUID(new UUID(0, nextUuid++));
            boatCram.setPos(8.5, 100.0, 8.5);
            world.addFreshEntity(boatCram);
            var boatRider = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 547, nextUuid++);
            boatRider.startRiding(boatCram, true, false);
            var bp1 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 548, nextUuid++);
            var bp2 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 549, nextUuid++);
            for (int t = 0; t < 40; t++) world.tick(() -> true);
            dump.printf("detail cram_boat_rider riderEnd=%.1f p1End=%.1f p2End=%.1f%n",
                boatRider.getHealth(), bp1.getHealth(), bp2.getHealth());

            // Cramming probability: 40 pigs on 1 tick with rule=1 (seeded!):
            pushClear(world);
            world.getGameRules().set(GameRules.MAX_ENTITY_CRAMMING, 1, server);
            var probPigs = new ArrayList<Mob>();
            for (int i = 0; i < 40; i++) {
                probPigs.add(pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 550 + i, nextUuid++));
            }
            world.tick(() -> true);
            int hurtCount = 0;
            for (var m : probPigs) if (m.getHealth() < m.getMaxHealth()) hurtCount++;
            dump.printf("detail cram_prob hurt=%d/40%n", hurtCount);

            // Vexes do not push on their own turn, but still take cramming damage (3 vexes + 1 pig, rule=2):
            pushFloor(world, false);
            world.getGameRules().set(GameRules.MAX_ENTITY_CRAMMING, 2, server);
            pushClear(world);
            var vx1 = pushSpawn(world, EntityTypes.VEX, 8.5, 100.0, 8.5, true, true, false, true, 591, nextUuid++);
            var vx2 = pushSpawn(world, EntityTypes.VEX, 8.5, 100.0, 8.5, true, true, false, true, 592, nextUuid++);
            var vx3 = pushSpawn(world, EntityTypes.VEX, 8.5, 100.0, 8.5, true, true, false, true, 593, nextUuid++);
            var vxp = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 594, nextUuid++);
            for (int t = 0; t < 40; t++) world.tick(() -> true);
            dump.printf("detail cram_vex v1=%.1f v2=%.1f v3=%.1f pig=%.1f%n",
                vx1.getHealth(), vx2.getHealth(), vx3.getHealth(), vxp.getHealth());

            // Passenger excluded from bystanders' cramming count, while rider counts its own boat (rule=2):
            pushClear(world);
            var pigA = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 595, nextUuid++);
            var passBoat = EntityTypes.OAK_CHEST_BOAT.create(world, EntitySpawnReason.COMMAND);
            passBoat.setUUID(new UUID(0, nextUuid++));
            passBoat.setPos(8.5, 100.0, 8.5);
            world.addFreshEntity(passBoat);
            var pigB = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 596, nextUuid++);
            pigB.startRiding(passBoat, true, false);
            for (int t = 0; t < 40; t++) world.tick(() -> true);
            dump.printf("detail cram_boat_passenger aHp=%.1f bHp=%.1f%n", pigA.getHealth(), pigB.getHealth());

            world.getGameRules().set(GameRules.MAX_ENTITY_CRAMMING, 24, server);

            // Non-living entities: item_frame, glow_item_frame, item, xp_orb, arrow, end_crystal, tnt, falling_block, armor_stand.
            pushClear(world);
            world.setBlock(new BlockPos(8, 100, 7), Blocks.STONE.defaultBlockState(), Block.UPDATE_CLIENTS);
            var frame = new net.minecraft.world.entity.decoration.ItemFrame(world, new BlockPos(8, 100, 8), net.minecraft.core.Direction.SOUTH);
            frame.setUUID(new UUID(0, nextUuid++));
            world.addFreshEntity(frame);
            var glowFrame = new net.minecraft.world.entity.decoration.GlowItemFrame(world, new BlockPos(9, 100, 8), net.minecraft.core.Direction.SOUTH);
            glowFrame.setUUID(new UUID(0, nextUuid++));
            world.addFreshEntity(glowFrame);
            var itemEnt = new net.minecraft.world.entity.item.ItemEntity(world, 8.2, 100.0, 8.0, new ItemStack(Items.STONE));
            itemEnt.setUUID(new UUID(0, nextUuid++));
            itemEnt.setDeltaMovement(Vec3.ZERO);
            world.addFreshEntity(itemEnt);
            var orb = new net.minecraft.world.entity.ExperienceOrb(world, 8.2, 100.0, 8.0, 1);
            orb.setUUID(new UUID(0, nextUuid++));
            orb.setDeltaMovement(Vec3.ZERO);
            world.addFreshEntity(orb);
            var crystal = EntityTypes.END_CRYSTAL.create(world, EntitySpawnReason.COMMAND);
            crystal.setUUID(new UUID(0, nextUuid++));
            crystal.setPos(8.2, 100.0, 8.0);
            world.addFreshEntity(crystal);
            var tnt = new PrimedTnt(world, 8.2, 100.0, 8.0, null);
            tnt.setUUID(new UUID(0, nextUuid++));
            tnt.setDeltaMovement(Vec3.ZERO);
            tnt.setFuse(100);
            world.addFreshEntity(tnt);
            pig = pushSpawn(world, EntityTypes.PIG, 8.0, 100.0, 8.0, false, true, false, true, 529, nextUuid++);
            world.tickNonPassenger(pig);
            dump.printf("special non_living pig=%s frame=%s item=%s orb=%s crystal=%s tnt=%s%n",
                vec12(pig.getDeltaMovement()), vec12(frame.getDeltaMovement()),
                vec12(itemEnt.getDeltaMovement()), vec12(orb.getDeltaMovement()),
                vec12(crystal.getDeltaMovement()), vec12(tnt.getDeltaMovement()));
            world.setBlock(new BlockPos(8, 100, 7), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
        }

        // 6. Mob against Player (server side), plus player against player.
        {
            var client = new CombatClient();
            var player = client.join(world, new GameProfile(new UUID(0, 1001), "PushPlayer"));
            player.setNoGravity(true);
            for (var mode : List.of(GameType.SURVIVAL, GameType.CREATIVE, GameType.ADVENTURE, GameType.SPECTATOR)) {
                pushClear(world);
                player.setGameMode(mode);
                player.setPos(8.0, 100.0, 8.0);
                player.setDeltaMovement(Vec3.ZERO);
                player.setOnGround(true);
                client.drain();
                var pig = pushSpawn(world, EntityTypes.PIG, 8.2, 100.0, 8.0, false, true, false, false, 601, nextUuid++);
                for (int tick = 1; tick <= 5; tick++) {
                    world.tick(() -> true);
                    player.doTick();
                    dump.printf("player %s %d pPos=%s pVel=%s mPos=%s mVel=%s pkts=%s%n",
                        mode.getName(), tick,
                        vec12(player.position()), vec12(player.getDeltaMovement()),
                        vec12(pig.position()), vec12(pig.getDeltaMovement()),
                        client.drain());
                }
            }
            // Player ticks alone vs pig ticks alone (turn order check for player):
            pushClear(world);
            player.setGameMode(GameType.SURVIVAL);
            player.setPos(8.0, 100.0, 8.0);
            player.setDeltaMovement(Vec3.ZERO);
            client.drain();
            var pig = pushSpawn(world, EntityTypes.PIG, 8.2, 100.0, 8.0, false, true, false, false, 602, nextUuid++);
            player.doTick();
            dump.printf("player_turn afterPlayer pPos=%s pVel=%s mPos=%s mVel=%s pkts=%s%n",
                vec12(player.position()), vec12(player.getDeltaMovement()),
                vec12(pig.position()), vec12(pig.getDeltaMovement()), client.drain());
            player.setDeltaMovement(Vec3.ZERO);
            pig.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(pig);
            dump.printf("player_turn afterPig pPos=%s pVel=%s mPos=%s mVel=%s pkts=%s%n",
                vec12(player.position()), vec12(player.getDeltaMovement()),
                vec12(pig.position()), vec12(pig.getDeltaMovement()), client.drain());

            // Player sleeping vs pig:
            pushClear(world);
            commands.performPrefixedCommand(source, "time set midnight");
            commands.performPrefixedCommand(source, "setblock 8 100 8 red_bed[facing=south,part=head]");
            commands.performPrefixedCommand(source, "setblock 8 100 7 red_bed[facing=south,part=foot]");
            player.setGameMode(GameType.SURVIVAL);
            player.startSleeping(new BlockPos(8, 100, 8));
            pig = pushSpawn(world, EntityTypes.PIG, 8.3, 100.0, 8.5, false, true, false, true, 603, nextUuid++);
            world.tickNonPassenger(pig);
            player.doTick();
            dump.printf("player_sleeping sleeping=%b pVel=%s mVel=%s%n",
                player.isSleeping(), vec12(player.getDeltaMovement()), vec12(pig.getDeltaMovement()));
            player.stopSleeping();
            world.setBlock(new BlockPos(8, 100, 8), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
            world.setBlock(new BlockPos(8, 100, 7), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
            commands.performPrefixedCommand(source, "time set noon");

            // Player on ladder vs pig:
            pushClear(world);
            world.setBlock(new BlockPos(8, 100, 7), Blocks.STONE.defaultBlockState(), Block.UPDATE_CLIENTS);
            world.setBlock(new BlockPos(8, 100, 8), Blocks.LADDER.defaultBlockState()
                .setValue(BlockStateProperties.HORIZONTAL_FACING, net.minecraft.core.Direction.SOUTH), Block.UPDATE_CLIENTS);
            player.setPos(8.5, 100.0, 8.5);
            player.setDeltaMovement(Vec3.ZERO);
            pig = pushSpawn(world, EntityTypes.PIG, 8.7, 100.0, 8.5, false, true, false, true, 604, nextUuid++);
            world.tickNonPassenger(pig);
            player.doTick();
            dump.printf("player_ladder pClimb=%b pVel=%s mVel=%s%n",
                player.onClimbable(), vec12(player.getDeltaMovement()), vec12(pig.getDeltaMovement()));
            world.setBlock(new BlockPos(8, 100, 8), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
            world.setBlock(new BlockPos(8, 100, 7), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);

            // Two survival players overlapping:
            var client2 = new CombatClient();
            var player2 = client2.join(world, new GameProfile(new UUID(0, 1002), "PushOther"));
            player2.setNoGravity(true);
            player.setGameMode(GameType.SURVIVAL);
            player2.setGameMode(GameType.SURVIVAL);
            player.setPos(8.0, 100.0, 8.0); player.setDeltaMovement(Vec3.ZERO);
            player2.setPos(8.2, 100.0, 8.0); player2.setDeltaMovement(Vec3.ZERO);
            client.drain(); client2.drain();
            player.doTick();
            player2.doTick();
            dump.printf("player_pair p1Vel=%s p2Vel=%s p1Pkts=%s p2Pkts=%s%n",
                vec12(player.getDeltaMovement()), vec12(player2.getDeltaMovement()),
                client.drain(), client2.drain());
            server.getPlayerList().remove(player2);

            // 7. Vehicles: boats and minecarts against mobs and players.
            // 7a. Full boat (chest boat with 1 passenger) vs pig:
            pushClear(world);
            player.setPos(2.0, 100.0, 2.0);
            var chestBoat = EntityTypes.OAK_CHEST_BOAT.create(world, EntitySpawnReason.COMMAND);
            chestBoat.setUUID(new UUID(0, nextUuid++));
            chestBoat.setPos(8.0, 100.0, 8.0);
            world.addFreshEntity(chestBoat);
            var passenger = pushSpawn(world, EntityTypes.PIG, 8.0, 100.0, 8.0, false, true, false, false, 701, nextUuid++);
            passenger.startRiding(chestBoat, true, false);
            pig = pushSpawn(world, EntityTypes.PIG, 8.6, 100.0, 8.0, false, true, false, false, 702, nextUuid++);
            for (int tick = 1; tick <= 6; tick++) {
                world.tick(() -> true);
                dump.printf("vehicle boat_full_pig %d vPos=%s vVel=%s mPos=%s mVel=%s%n", tick,
                    vec12(chestBoat.position()), vec12(chestBoat.getDeltaMovement()),
                    vec12(pig.position()), vec12(pig.getDeltaMovement()));
            }

            // 7b. Empty oak boat vs wide mob (iron golem, cannot board):
            pushClear(world);
            var boat = EntityTypes.OAK_BOAT.create(world, EntitySpawnReason.COMMAND);
            boat.setUUID(new UUID(0, nextUuid++));
            boat.setPos(8.0, 100.0, 8.0);
            world.addFreshEntity(boat);
            var golem = pushSpawn(world, EntityTypes.IRON_GOLEM, 8.6, 100.0, 8.0, false, true, false, false, 703, nextUuid++);
            for (int tick = 1; tick <= 6; tick++) {
                world.tick(() -> true);
                dump.printf("vehicle boat_empty_golem %d vPos=%s vVel=%s mPos=%s mVel=%s%n", tick,
                    vec12(boat.position()), vec12(boat.getDeltaMovement()),
                    vec12(golem.position()), vec12(golem.getDeltaMovement()));
            }

            // 7c. Empty oak boat vs survival player:
            pushClear(world);
            boat = EntityTypes.OAK_BOAT.create(world, EntitySpawnReason.COMMAND);
            boat.setUUID(new UUID(0, nextUuid++));
            boat.setPos(8.0, 100.0, 8.0);
            world.addFreshEntity(boat);
            player.setPos(8.6, 100.0, 8.0);
            player.setDeltaMovement(Vec3.ZERO);
            for (int tick = 1; tick <= 6; tick++) {
                world.tick(() -> true);
                player.doTick();
                dump.printf("vehicle boat_player %d vPos=%s vVel=%s pPos=%s pVel=%s%n", tick,
                    vec12(boat.position()), vec12(boat.getDeltaMovement()),
                    vec12(player.position()), vec12(player.getDeltaMovement()));
            }
            player.setPos(2.0, 100.0, 2.0);

            // 7d. Two empty boats overlapping:
            pushClear(world);
            var boat1 = EntityTypes.OAK_BOAT.create(world, EntitySpawnReason.COMMAND);
            boat1.setUUID(new UUID(0, nextUuid++));
            boat1.setPos(8.0, 100.0, 8.0);
            world.addFreshEntity(boat1);
            var boat2 = EntityTypes.OAK_BOAT.create(world, EntitySpawnReason.COMMAND);
            boat2.setUUID(new UUID(0, nextUuid++));
            boat2.setPos(8.6, 100.0, 8.0);
            world.addFreshEntity(boat2);
            for (int tick = 1; tick <= 6; tick++) {
                world.tick(() -> true);
                dump.printf("vehicle boat_boat %d aPos=%s aVel=%s bPos=%s bVel=%s%n", tick,
                    vec12(boat1.position()), vec12(boat1.getDeltaMovement()),
                    vec12(boat2.position()), vec12(boat2.getDeltaMovement()));
            }

            // 7e. Stationary rideable minecart on rail vs pig:
            pushClear(world);
            for (int x = 5; x <= 11; x++) {
                world.setBlock(new BlockPos(x, 100, 8), Blocks.RAIL.defaultBlockState(), Block.UPDATE_CLIENTS);
            }
            var cart = EntityTypes.MINECART.create(world, EntitySpawnReason.COMMAND);
            cart.setUUID(new UUID(0, nextUuid++));
            cart.setPos(8.5, 100.0625, 8.5);
            world.addFreshEntity(cart);
            pig = pushSpawn(world, EntityTypes.PIG, 8.8, 100.0, 8.5, false, true, false, false, 704, nextUuid++);
            for (int tick = 1; tick <= 6; tick++) {
                world.tick(() -> true);
                dump.printf("vehicle cart_rail_pig %d vPos=%s vVel=%s mPos=%s mVel=%s ridden=%b%n", tick,
                    vec12(cart.position()), vec12(cart.getDeltaMovement()),
                    vec12(pig.position()), vec12(pig.getDeltaMovement()), !cart.getPassengers().isEmpty());
            }

            // 7f. Stationary chest minecart on rail vs pig:
            pushClear(world);
            var chestCart = EntityTypes.CHEST_MINECART.create(world, EntitySpawnReason.COMMAND);
            chestCart.setUUID(new UUID(0, nextUuid++));
            chestCart.setPos(8.5, 100.0625, 8.5);
            world.addFreshEntity(chestCart);
            pig = pushSpawn(world, EntityTypes.PIG, 8.8, 100.0, 8.5, false, true, false, false, 705, nextUuid++);
            for (int tick = 1; tick <= 6; tick++) {
                world.tick(() -> true);
                dump.printf("vehicle chest_cart_rail_pig %d vPos=%s vVel=%s mPos=%s mVel=%s%n", tick,
                    vec12(chestCart.position()), vec12(chestCart.getDeltaMovement()),
                    vec12(pig.position()), vec12(pig.getDeltaMovement()));
            }

            // 7g. Stationary minecart on rail vs survival player:
            pushClear(world);
            cart = EntityTypes.MINECART.create(world, EntitySpawnReason.COMMAND);
            cart.setUUID(new UUID(0, nextUuid++));
            cart.setPos(8.5, 100.0625, 8.5);
            world.addFreshEntity(cart);
            player.setPos(8.8, 100.0, 8.5);
            player.setDeltaMovement(Vec3.ZERO);
            for (int tick = 1; tick <= 6; tick++) {
                world.tick(() -> true);
                player.doTick();
                dump.printf("vehicle cart_rail_player %d vPos=%s vVel=%s pPos=%s pVel=%s%n", tick,
                    vec12(cart.position()), vec12(cart.getDeltaMovement()),
                    vec12(player.position()), vec12(player.getDeltaMovement()));
            }
            player.setPos(2.0, 100.0, 2.0);
            for (int x = 5; x <= 11; x++) {
                world.setBlock(new BlockPos(x, 100, 8), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
            }

            // 7h. Stationary minecart off-rail vs pig:
            pushClear(world);
            cart = EntityTypes.MINECART.create(world, EntitySpawnReason.COMMAND);
            cart.setUUID(new UUID(0, nextUuid++));
            cart.setPos(8.5, 100.0, 8.5);
            world.addFreshEntity(cart);
            pig = pushSpawn(world, EntityTypes.PIG, 8.8, 100.0, 8.5, false, true, false, false, 706, nextUuid++);
            for (int tick = 1; tick <= 6; tick++) {
                world.tick(() -> true);
                dump.printf("vehicle cart_offrail_pig %d vPos=%s vVel=%s mPos=%s mVel=%s%n", tick,
                    vec12(cart.position()), vec12(cart.getDeltaMovement()),
                    vec12(pig.position()), vec12(pig.getDeltaMovement()));
            }

            // 8. max_entity_cramming: 0, 2, 24 (default), plus edge cases.
            pushFloor(world, true);
            // 8a. Basic counts at rule = 0, 2, 24:
            record CramCase(String name, int rule, int count, int ticks) {}
            for (var c : List.of(
                new CramCase("rule0_30", 0, 30, 20),
                new CramCase("rule2_2", 2, 2, 40),
                new CramCase("rule2_3", 2, 3, 40),
                new CramCase("rule24_24", 24, 24, 20),
                new CramCase("rule24_25", 24, 25, 20)
            )) {
                pushClear(world);
                world.getGameRules().set(GameRules.MAX_ENTITY_CRAMMING, c.rule, server);
                var mobs = new ArrayList<Mob>();
                for (int i = 0; i < c.count; i++) {
                    mobs.add(pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, false, 800 + i, nextUuid++));
                }
                int hurtEvents = 0;
                String dmgType = "-";
                float firstLoss = 0;
                int firstTick = -1;
                for (int tick = 1; tick <= c.ticks; tick++) {
                    float[] beforeHp = new float[mobs.size()];
                    for (int i = 0; i < mobs.size(); i++) beforeHp[i] = mobs.get(i).getHealth();
                    world.tick(() -> true);
                    for (int i = 0; i < mobs.size(); i++) {
                        float loss = beforeHp[i] - mobs.get(i).getHealth();
                        if (loss > 0) {
                            hurtEvents++;
                            if (firstTick < 0) {
                                firstTick = tick;
                                firstLoss = loss;
                                var src = mobs.get(i).getLastDamageSource();
                                dmgType = src == null ? "null" : src.typeHolder().unwrapKey().map(k -> k.identifier().toString()).orElse("?");
                            }
                            if (c.name.equals("rule2_3")) {
                                dump.printf("cram_tick %s tick=%d mob=%d loss=%.1f hp=%.1f%n", c.name, tick, i, loss, mobs.get(i).getHealth());
                            }
                        }
                    }
                }
                dump.printf("cram %s rule=%d count=%d events=%d firstTick=%d loss=%.1f type=%s%n",
                    c.name, c.rule, c.count, hurtEvents, firstTick, firstLoss, dmgType);
            }

            // 8b. Cramming edge cases at rule = 2:
            world.getGameRules().set(GameRules.MAX_ENTITY_CRAMMING, 2, server);

            // Boats counting toward cramming (1 pig + 2 chest boats):
            pushClear(world);
            pig = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, false, 850, nextUuid++);
            for (int i = 0; i < 2; i++) {
                var b = EntityTypes.OAK_CHEST_BOAT.create(world, EntitySpawnReason.COMMAND);
                b.setUUID(new UUID(0, nextUuid++));
                b.setPos(8.5, 100.0, 8.5);
                world.addFreshEntity(b);
                var riderP = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, false, 851 + i, nextUuid++);
                riderP.startRiding(b, true, false);
            }
            for (int t = 0; t < 40 && pig.getHealth() == pig.getMaxHealth(); t++) world.tick(() -> true);
            dump.printf("cram_edge boats hp=%.1f%n", pig.getHealth());

            // Minecarts counting toward cramming (1 pig + 2 chest minecarts):
            pushClear(world);
            pig = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, false, 853, nextUuid++);
            for (int i = 0; i < 2; i++) {
                var c = EntityTypes.CHEST_MINECART.create(world, EntitySpawnReason.COMMAND);
                c.setUUID(new UUID(0, nextUuid++));
                c.setPos(8.5, 100.0, 8.5);
                world.addFreshEntity(c);
            }
            for (int t = 0; t < 40 && pig.getHealth() == pig.getMaxHealth(); t++) world.tick(() -> true);
            dump.printf("cram_edge carts hp=%.1f%n", pig.getHealth());

            // NoAI pigs: 3 NoAI pigs, and 1 AI + 2 NoAI pigs:
            pushClear(world);
            var noaiPigs = new ArrayList<Mob>();
            for (int i = 0; i < 3; i++) {
                noaiPigs.add(pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 854 + i, nextUuid++));
            }
            for (int t = 0; t < 40; t++) world.tick(() -> true);
            dump.printf("cram_edge noai_all hp=%.1f,%.1f,%.1f%n", noaiPigs.get(0).getHealth(), noaiPigs.get(1).getHealth(), noaiPigs.get(2).getHealth());

            pushClear(world);
            pig = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, false, 857, nextUuid++);
            var na1 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 858, nextUuid++);
            var na2 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 859, nextUuid++);
            for (int t = 0; t < 40 && pig.getHealth() == pig.getMaxHealth(); t++) world.tick(() -> true);
            dump.printf("cram_edge ai_with_noai aiHp=%.1f na1Hp=%.1f na2Hp=%.1f%n", pig.getHealth(), na1.getHealth(), na2.getHealth());

            // Climbing disables cramming (3 pigs on ladder):
            pushClear(world);
            world.setBlock(new BlockPos(8, 100, 8), Blocks.LADDER.defaultBlockState()
                .setValue(BlockStateProperties.HORIZONTAL_FACING, net.minecraft.core.Direction.SOUTH), Block.UPDATE_CLIENTS);
            var climbPigs = new ArrayList<Mob>();
            for (int i = 0; i < 3; i++) {
                climbPigs.add(pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, false, 860 + i, nextUuid++));
            }
            for (int t = 0; t < 40; t++) world.tick(() -> true);
            dump.printf("cram_edge ladder onClimb=%b hp=%.1f,%.1f,%.1f%n",
                climbPigs.get(0).onClimbable(), climbPigs.get(0).getHealth(), climbPigs.get(1).getHealth(), climbPigs.get(2).getHealth());
            world.setBlock(new BlockPos(8, 100, 8), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);

            // Riding: 1 pig riding tame horse + 2 pigs (rule=2):
            pushClear(world);
            var mountH = pushSpawn(world, EntityTypes.HORSE, 8.5, 100.0, 8.5, false, true, false, false, 863, nextUuid++);
            if (mountH instanceof net.minecraft.world.entity.animal.equine.AbstractHorse h) {
                h.setTamed(true);
            }
            float mountStart = mountH.getHealth();
            var riderM = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, false, 864, nextUuid++);
            riderM.startRiding(mountH, true, false);
            var p1 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, false, 865, nextUuid++);
            var p2 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, false, 866, nextUuid++);
            for (int t = 0; t < 40; t++) world.tick(() -> true);
            dump.printf("cram_edge riding mountStart=%.1f mountHp=%.1f riderHp=%.1f p1Hp=%.1f p2Hp=%.1f%n",
                mountStart, mountH.getHealth(), riderM.getHealth(), p1.getHealth(), p2.getHealth());

            // Sleeping player still crams with 2 overlapping pigs (rule=2):
            pushClear(world);
            pushFloor(world, false);
            commands.performPrefixedCommand(source, "time set midnight");
            world.tick(() -> true);
            commands.performPrefixedCommand(source, "setblock 8 100 8 red_bed[facing=south,part=head]");
            commands.performPrefixedCommand(source, "setblock 8 100 7 red_bed[facing=south,part=foot]");
            player.getRandom().setSeed(878);
            player.setGameMode(GameType.SURVIVAL);
            player.setHealth(player.getMaxHealth());
            player.startSleeping(new BlockPos(8, 100, 8));
            var sp1 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 876, nextUuid++);
            var sp2 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, false, 877, nextUuid++);
            for (int t = 0; t < 40 && player.getHealth() == player.getMaxHealth(); t++) {
                player.doTick();
            }
            dump.printf("cram_edge player_sleeping sleeping=%b pHp=%.1f%n",
                player.isSleeping(), player.getHealth());
            player.stopSleeping();
            world.setBlock(new BlockPos(8, 100, 8), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
            world.setBlock(new BlockPos(8, 100, 7), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
            commands.performPrefixedCommand(source, "time set noon");
            pushFloor(world, true);

            // Sleeping players and villagers count towards a mob's cramming count (rule=2):
            for (var variant : List.of("none", "player_awake", "player_sleeping", "villager_awake", "villager_sleeping")) {
                pushClear(world);
                pushFloor(world, false);
                world.getGameRules().set(GameRules.MAX_ENTITY_CRAMMING, 2, server);
                commands.performPrefixedCommand(source, "time set midnight");
                commands.performPrefixedCommand(source, "setblock 8 100 8 red_bed[facing=south,part=head]");
                commands.performPrefixedCommand(source, "setblock 8 100 7 red_bed[facing=south,part=foot]");
                Mob vill = null;
                player.setPos(2.0, 100.0, 2.0);
                player.setGameMode(GameType.SURVIVAL);
                player.setHealth(player.getMaxHealth());
                if (variant.startsWith("player")) {
                    player.setPos(8.5, 100.0, 8.5);
                    if (variant.endsWith("sleeping")) player.startSleeping(new BlockPos(8, 100, 8));
                } else if (variant.startsWith("villager")) {
                    vill = pushSpawn(world, EntityTypes.VILLAGER, 8.5, 100.0, 8.5, true, true, false, true, 880, nextUuid++);
                    commands.performPrefixedCommand(source, "data merge entity " + vill.getStringUUID() + " {Invulnerable:1b}");
                    if (variant.endsWith("sleeping")) vill.startSleeping(new BlockPos(8, 100, 8));
                }
                var q1 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, true, 881, nextUuid++);
                var q2 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, true, true, false, true, 882, nextUuid++);
                int firstHurt = -1;
                for (int t = 0; t < 40; t++) {
                    world.tick(() -> true);
                    if (firstHurt < 0 && (q1.getHealth() < q1.getMaxHealth() || q2.getHealth() < q2.getMaxHealth())) firstHurt = t;
                }
                dump.printf("cram_sleepcount %s q1=%.1f q2=%.1f firstHurt=%d otherSleeping=%b%n", variant,
                    q1.getHealth(), q2.getHealth(), firstHurt,
                    vill != null ? vill.isSleeping() : player.isSleeping());
                if (player.isSleeping()) player.stopSleeping();
                player.setPos(2.0, 100.0, 2.0);
                world.setBlock(new BlockPos(8, 100, 8), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
                world.setBlock(new BlockPos(8, 100, 7), Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
                commands.performPrefixedCommand(source, "time set noon");
            }
            pushFloor(world, true);

            // Player cramming (survival, creative, spectator) + spectator counting toward pig:
            for (var mode : List.of(GameType.SURVIVAL, GameType.CREATIVE, GameType.SPECTATOR)) {
                pushClear(world);
                player.setGameMode(mode);
                player.setHealth(player.getMaxHealth());
                player.setPos(8.5, 100.0, 8.5);
                var pm1 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, false, 867, nextUuid++);
                var pm2 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, false, 868, nextUuid++);
                for (int t = 0; t < 40; t++) {
                    world.tick(() -> true);
                    player.doTick();
                }
                dump.printf("cram_edge player_%s pHp=%.1f m1Hp=%.1f m2Hp=%.1f%n",
                    mode.getName(), player.getHealth(), pm1.getHealth(), pm2.getHealth());
            }
            player.setPos(2.0, 100.0, 2.0);
            player.setGameMode(GameType.SURVIVAL);
            player.setHealth(player.getMaxHealth());

            // Team collisionRule=never vs cramming (3 pigs on never team):
            pushClear(world);
            var sb = world.getScoreboard();
            var tNeverCram = sb.addPlayerTeam("cram_never");
            tNeverCram.setCollisionRule(net.minecraft.world.scores.Team.CollisionRule.NEVER);
            var teamCramPigs = new ArrayList<Mob>();
            for (int i = 0; i < 3; i++) {
                var m = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, false, 870 + i, nextUuid++);
                sb.addPlayerToTeam(m.getScoreboardName(), tNeverCram);
                teamCramPigs.add(m);
            }
            for (int t = 0; t < 40; t++) world.tick(() -> true);
            dump.printf("cram_edge team_never hp=%.1f,%.1f,%.1f%n",
                teamCramPigs.get(0).getHealth(), teamCramPigs.get(1).getHealth(), teamCramPigs.get(2).getHealth());
            sb.removePlayerTeam(tNeverCram);

            // Team collisionRule=never with 1 pig on never team + 2 unteamed pigs:
            pushClear(world);
            tNeverCram = sb.addPlayerTeam("cram_never");
            tNeverCram.setCollisionRule(net.minecraft.world.scores.Team.CollisionRule.NEVER);
            var tn0 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, false, 873, nextUuid++);
            sb.addPlayerToTeam(tn0.getScoreboardName(), tNeverCram);
            var tu1 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, false, 874, nextUuid++);
            var tu2 = pushSpawn(world, EntityTypes.PIG, 8.5, 100.0, 8.5, false, true, false, false, 875, nextUuid++);
            for (int t = 0; t < 40; t++) world.tick(() -> true);
            dump.printf("cram_edge team_never_mixed neverHp=%.1f u1Hp=%.1f u2Hp=%.1f%n",
                tn0.getHealth(), tu1.getHealth(), tu2.getHealth());
            sb.removePlayerTeam(tNeverCram);

            // 9. Team collision rules matrix (always, never, pushOtherTeams, pushOwnTeam, none).
            world.getGameRules().set(GameRules.MAX_ENTITY_CRAMMING, 24, server);
            pushFloor(world, false);
            var tAlways1 = sb.addPlayerTeam("t_always1");
            tAlways1.setCollisionRule(net.minecraft.world.scores.Team.CollisionRule.ALWAYS);
            var tAlways2 = sb.addPlayerTeam("t_always2");
            tAlways2.setCollisionRule(net.minecraft.world.scores.Team.CollisionRule.ALWAYS);
            var tNever1 = sb.addPlayerTeam("t_never1");
            tNever1.setCollisionRule(net.minecraft.world.scores.Team.CollisionRule.NEVER);
            var tNever2 = sb.addPlayerTeam("t_never2");
            tNever2.setCollisionRule(net.minecraft.world.scores.Team.CollisionRule.NEVER);
            var tOther1 = sb.addPlayerTeam("t_other1");
            tOther1.setCollisionRule(net.minecraft.world.scores.Team.CollisionRule.PUSH_OTHER_TEAMS);
            var tOther2 = sb.addPlayerTeam("t_other2");
            tOther2.setCollisionRule(net.minecraft.world.scores.Team.CollisionRule.PUSH_OTHER_TEAMS);
            var tOwn1 = sb.addPlayerTeam("t_own1");
            tOwn1.setCollisionRule(net.minecraft.world.scores.Team.CollisionRule.PUSH_OWN_TEAM);
            var tOwn2 = sb.addPlayerTeam("t_own2");
            tOwn2.setCollisionRule(net.minecraft.world.scores.Team.CollisionRule.PUSH_OWN_TEAM);

            var teamMap = new java.util.LinkedHashMap<String, net.minecraft.world.scores.PlayerTeam>();
            teamMap.put("none", null);
            teamMap.put("always1", tAlways1);
            teamMap.put("always2", tAlways2);
            teamMap.put("never1", tNever1);
            teamMap.put("never2", tNever2);
            teamMap.put("other1", tOther1);
            teamMap.put("other2", tOther2);
            teamMap.put("own1", tOwn1);
            teamMap.put("own2", tOwn2);

            String[][] teamPairs = {
                {"none", "none"},
                {"none", "always1"}, {"none", "never1"}, {"none", "other1"}, {"none", "own1"},
                {"always1", "always1"}, {"always1", "always2"},
                {"never1", "never1"}, {"never1", "never2"},
                {"other1", "other1"}, {"other1", "other2"},
                {"own1", "own1"}, {"own1", "own2"},
                {"always1", "never1"}, {"always1", "other1"}, {"always1", "own1"},
                {"never1", "other1"}, {"never1", "own1"},
                {"other1", "own1"},
            };
            for (var pair : teamPairs) {
                pushClear(world);
                var a = pushSpawn(world, EntityTypes.PIG, 8.0, 100.0, 8.0, false, true, false, false, 901, nextUuid++);
                var b = pushSpawn(world, EntityTypes.PIG, 8.2, 100.0, 8.0, false, true, false, false, 902, nextUuid++);
                if (teamMap.get(pair[0]) != null) sb.addPlayerToTeam(a.getScoreboardName(), teamMap.get(pair[0]));
                if (teamMap.get(pair[1]) != null) sb.addPlayerToTeam(b.getScoreboardName(), teamMap.get(pair[1]));
                world.tick(() -> true);
                world.tick(() -> true);
                dump.printf("team %s %s aVel=%s bVel=%s aPos=%s bPos=%s%n",
                    pair[0], pair[1],
                    vec12(a.getDeltaMovement()), vec12(b.getDeltaMovement()),
                    vec12(a.position()), vec12(b.position()));
            }

            // Team collision rules with player and vehicles:
            for (var ruleName : List.of("never1", "other1", "own1")) {
                pushClear(world);
                sb.addPlayerToTeam(player.getScoreboardName(), teamMap.get(ruleName));
                player.setPos(8.0, 100.0, 8.0);
                player.setDeltaMovement(Vec3.ZERO);
                var mSame = pushSpawn(world, EntityTypes.PIG, 8.2, 100.0, 8.0, false, true, false, false, 950, nextUuid++);
                sb.addPlayerToTeam(mSame.getScoreboardName(), teamMap.get(ruleName));
                world.tick(() -> true);
                player.doTick();
                dump.printf("team_player same %s pVel=%s mVel=%s%n", ruleName, vec12(player.getDeltaMovement()), vec12(mSame.getDeltaMovement()));
                pushClear(world);
                player.setPos(8.0, 100.0, 8.0);
                player.setDeltaMovement(Vec3.ZERO);
                var mDiff = pushSpawn(world, EntityTypes.PIG, 8.2, 100.0, 8.0, false, true, false, false, 951, nextUuid++);
                world.tick(() -> true);
                player.doTick();
                dump.printf("team_player diff %s pVel=%s mVel=%s%n", ruleName, vec12(player.getDeltaMovement()), vec12(mDiff.getDeltaMovement()));
                sb.removePlayerFromTeam(player.getScoreboardName(), teamMap.get(ruleName));
            }
            player.setPos(2.0, 100.0, 2.0);

            // Team never / other / own vs full boat and minecart:
            for (var entry : List.of(
                    java.util.Map.entry("never", tNever1),
                    java.util.Map.entry("other", tOther1),
                    java.util.Map.entry("own", tOwn1))) {
                pushClear(world);
                var b = EntityTypes.OAK_CHEST_BOAT.create(world, EntitySpawnReason.COMMAND);
                b.setUUID(new UUID(0, nextUuid++));
                b.setPos(8.0, 100.0, 8.0);
                world.addFreshEntity(b);
                var rp = pushSpawn(world, EntityTypes.PIG, 8.0, 100.0, 8.0, false, true, false, false, 960, nextUuid++);
                rp.startRiding(b, true, false);
                var mTeam = pushSpawn(world, EntityTypes.PIG, 8.6, 100.0, 8.0, false, true, false, false, 961, nextUuid++);
                sb.addPlayerToTeam(mTeam.getScoreboardName(), entry.getValue());
                world.tick(() -> true);
                world.tick(() -> true);
                dump.printf("team_vehicle boat_%s vVel=%s mVel=%s%n",
                    entry.getKey(), vec12(b.getDeltaMovement()), vec12(mTeam.getDeltaMovement()));

                pushClear(world);
                var c = EntityTypes.CHEST_MINECART.create(world, EntitySpawnReason.COMMAND);
                c.setUUID(new UUID(0, nextUuid++));
                c.setPos(8.5, 100.0, 8.5);
                world.addFreshEntity(c);
                mTeam = pushSpawn(world, EntityTypes.PIG, 8.8, 100.0, 8.5, false, true, false, false, 962, nextUuid++);
                sb.addPlayerToTeam(mTeam.getScoreboardName(), entry.getValue());
                world.tick(() -> true);
                world.tick(() -> true);
                dump.printf("team_vehicle cart_%s vVel=%s mVel=%s%n",
                    entry.getKey(), vec12(c.getDeltaMovement()), vec12(mTeam.getDeltaMovement()));
            }

            // 10. Large-entity prefilter margins: tall giant (downward) and wide ghast (horizontal).
            for (double py : new double[] {103.0, 104.5, 106.0, 110.0}) {
                pushClear(world);
                var giant = pushSpawn(world, EntityTypes.GIANT, 8.5, 100.0, 8.5, true, true, false, true, 970, nextUuid++);
                var gp = pushSpawn(world, EntityTypes.PIG, 8.9, py, 8.5, false, true, false, true, 971, nextUuid++);
                world.tickNonPassenger(gp);
                dump.printf("margin giant_pig y=%.1f pig=%s giant=%s%n", py, vec12(gp.getDeltaMovement()), vec12(giant.getDeltaMovement()));
                gp.setPos(8.9, py, 8.5);
                gp.setDeltaMovement(Vec3.ZERO);
                giant.setDeltaMovement(Vec3.ZERO);
                world.tickNonPassenger(giant);
                dump.printf("margin giant_turn y=%.1f pig=%s giant=%s%n", py, vec12(gp.getDeltaMovement()), vec12(giant.getDeltaMovement()));
            }
            pushClear(world);
            var giantPlayer = pushSpawn(world, EntityTypes.GIANT, 8.5, 100.0, 8.5, false, true, false, true, 972, nextUuid++);
            player.setPos(8.9, 106.0, 8.5);
            player.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(giantPlayer);
            dump.printf("margin giant_player_mob giant=%s player=%s%n", vec12(giantPlayer.getDeltaMovement()), vec12(player.getDeltaMovement()));
            giantPlayer.setDeltaMovement(Vec3.ZERO);
            giantPlayer.setPos(8.5, 100.0, 8.5);
            player.setDeltaMovement(Vec3.ZERO);
            player.setPos(8.9, 106.0, 8.5);
            player.doTick();
            dump.printf("margin giant_player_turn giant=%s player=%s%n", vec12(giantPlayer.getDeltaMovement()), vec12(player.getDeltaMovement()));
            player.setPos(2.0, 100.0, 2.0);

            for (double dx : new double[] {1.2, 2.3}) {
                pushClear(world);
                pushSpawn(world, EntityTypes.GHAST, 8.5, 100.0, 8.5, true, true, false, true, 973, nextUuid++);
                var gp = pushSpawn(world, EntityTypes.PIG, 8.5 + dx, 101.0, 8.5, false, true, false, true, 974, nextUuid++);
                world.tickNonPassenger(gp);
                dump.printf("margin ghast_pig dx=%.1f pig=%s%n", dx, vec12(gp.getDeltaMovement()));
            }

            server.getPlayerList().remove(player);
        }
    }

    static void portalBlocks(ServerLevel world) throws Exception {
        var server = world.getServer();
        var nether = server.getLevel(Level.NETHER);
        forceArea(world, 0);
        var source = server.createCommandSourceStack();
        if (System.getenv("GLOWBERRY_BORDER_PLOT") != null) {
            var commands = server.getCommands();
            commands.performPrefixedCommand(source, "execute in minecraft:the_nether run worldborder center 6 6");
            commands.performPrefixedCommand(source, "execute in minecraft:the_nether run worldborder set 8");
            dump.println("border");
            var border = nether.getWorldBorder();
            dump.println("clamp " + border.clampToBounds(0.95, 100, 1.05));
            for (int x = 1; x <= 11; x++) {
                dump.printf("inside %d %b%n", x, border.isWithinBounds(new BlockPos(x, 64, 5)));
            }
        }
        for (String command : List.of("fill 6 99 8 9 103 8 obsidian", "fill 7 100 8 8 102 8 air",
                "setblock 7 100 8 fire", "summon pig 7.6 100 8.4 {NoAI:1b}"))
            server.getCommands().performPrefixedCommand(source, command);
        dump.println("before " + nether.hasChunk(0, 0));
        for (int i = 0; i < 2; i++) world.tick(() -> true);
        dump.println("after " + nether.hasChunk(0, 0));
        for (int x = -18; x <= 18; x++) for (int z = -18; z <= 18; z++) {
            if (!nether.hasChunk(x >> 4, z >> 4)) continue;
            for (int y = 1; y < 128; y++) {
                var at = new BlockPos(x, y, z);
                var state = nether.getBlockState(at);
                if (state.is(Blocks.NETHER_PORTAL) || state.is(Blocks.OBSIDIAN))
                    dump.printf("exit %d %d %d %s%n", x, y, z, state);
            }
        }
        server.getCommands().performPrefixedCommand(source, "setblock 6 100 8 air");
        dump.println("broken " + world.getBlockState(new BlockPos(8, 102, 8)));
    }

    // The entity draws its own variant before placement returns. Two subsequent
    // outputs identify the 48-bit java.util.Random state. Step back past both
    // the first observed draw and the choice to get a seed for the replay.
    static long paintingSeed(Entity e) {
        long first = Integer.toUnsignedLong(e.getRandom().nextInt()) << 16;
        long second = Integer.toUnsignedLong(e.getRandom().nextInt());
        long mask = (1L << 48) - 1;
        for (long state = first; state < first + 65536; state++) {
            if (((state * 0x5deece66dL + 11) & mask) >>> 16 != second) continue;
            long choice = (state - 11) * 0xdfe05bcb1365L;
            return (((choice - 11) * 0xdfe05bcb1365L) & mask) ^ 0x5deece66dL;
        }
        throw new AssertionError("Unknown painting random source");
    }

    static void paintings(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var p = anchor(world, 1, 4.5, 80, 4.5, false);
        p.setGameMode(GameType.SURVIVAL);
        var at = new BlockPos(8, 80, 8);
        var area = new net.minecraft.world.phys.AABB(at).inflate(5);
        var hand = InteractionHand.MAIN_HAND;
        for (var face : net.minecraft.core.Direction.values())
        for (int size = 1; size <= 5; size++)
        for (int seed : List.of(0, 42, 1337, 7901)) {
            var side = face.getAxis().isVertical() ? net.minecraft.core.Direction.EAST : face.getCounterClockWise();
            for (int x = -1; x <= 2; x++) for (int y = -1; y <= 2; y++) {
                var support = at.relative(side, x).above(y);
                boolean solid = x >= -(size-1)/2 && x <= size/2 && y >= -(size-1)/2 && y <= size/2;
                world.setBlockAndUpdate(support, (solid ? Blocks.STONE : Blocks.AIR).defaultBlockState());
                if (face.getAxis().isHorizontal())
                    world.setBlockAndUpdate(support.relative(face), (size == 5 && x == 1 && y == 1 ? Blocks.STONE : Blocks.AIR).defaultBlockState());
            }
            var hit = new net.minecraft.world.phys.BlockHitResult(Vec3.atCenterOf(at), face, at, false);
            p.setItemInHand(hand, new ItemStack(Items.PAINTING, 2));
            world.getRandom().setSeed(seed);
            p.gameMode.useItemOn(p, world, p.getItemInHand(hand), hand, hit);
            dump.printf("%s %d %d %d", face, size, seed, p.getItemInHand(hand).getCount());
            for (var e : world.getEntities(p, area, entity -> entity.getType() == EntityTypes.PAINTING)) {
                var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                e.saveWithoutId(output);
                var tag = output.buildResult();
                tag.putString("id", "minecraft:painting");
                var bytes = new java.io.ByteArrayOutputStream();
                NbtIo.write(tag, new java.io.DataOutputStream(bytes));
                dump.printf(" %d %s", paintingSeed(e), java.util.HexFormat.of().formatHex(bytes.toByteArray()));
                var tracker = new ServerEntity(world, e, net.minecraft.world.entity.UpdateInterval.periodic(2), false, null);
                var buf = new RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), world.registryAccess());
                net.minecraft.network.protocol.game.ClientboundAddEntityPacket.STREAM_CODEC.encode(buf,
                    (net.minecraft.network.protocol.game.ClientboundAddEntityPacket)e.getAddEntityPacket(tracker));
                buf.readVarInt();
                buf.skipBytes(16);
                dump.printf(" %s %s", tag.getStringOr("variant", "?"), io.netty.buffer.ByteBufUtil.hexDump(buf));
                buf.clear();
                var values = e.getEntityData().getNonDefaultValues();
                if (values != null) ClientboundSetEntityDataPacket.STREAM_CODEC.encode(buf, new ClientboundSetEntityDataPacket(1, values));
                dump.print(" " + (values == null ? "-" : io.netty.buffer.ByteBufUtil.hexDump(buf)));
                buf.release();
                p.gameMode.useItemOn(p, world, p.getItemInHand(hand), hand, hit);
                world.setBlockAndUpdate(at, Blocks.AIR.defaultBlockState());
                int ticks = 0;
                while (!e.isRemoved() && ticks < 150) {
                    e.tick();
                    ticks++;
                }
                dump.printf(" %d %d", p.getItemInHand(hand).getCount(), ticks);
                for (var drop : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, area)) {
                    dump.printf(" %s %s %s %s", drop.getItem().getItem(), drop.getX(), drop.getY(), drop.getZ());
                    drop.discard();
                }
                e.discard();
            }
            dump.println();
        }
        var server = world.getServer();
        var source = server.createCommandSourceStack().withLevel(world).withEntity(p).withSuppressedOutput();
        var fixed = new BlockPos(8, 85, 8);
        var hitArea = new net.minecraft.world.phys.AABB(fixed).inflate(4);
        for (String variant : List.of("kebab", "earth", "pointer")) {
            for (int width : List.of(1, 4)) {
                for (int x = -2; x <= 1; x++) for (int y = -1; y <= 2; y++) {
                    var block = width == 4 || (x == 0 && y == 0) ? Blocks.STONE : Blocks.AIR;
                    world.setBlockAndUpdate(fixed.offset(x, y, 0), block.defaultBlockState());
                }
                server.getCommands().performPrefixedCommand(source,
                    "item replace entity @s weapon.mainhand with painting[painting/variant=" + variant + "]");
                var hit = new net.minecraft.world.phys.BlockHitResult(Vec3.atCenterOf(fixed),
                    net.minecraft.core.Direction.NORTH, fixed, false);
                p.gameMode.useItemOn(p, world, p.getItemInHand(hand), hand, hit);
                dump.printf("fixed %s %d %d", variant, width, p.getItemInHand(hand).getCount());
                for (var e : world.getEntities(p, hitArea, entity -> entity.getType() == EntityTypes.PAINTING)) {
                    var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                    e.saveWithoutId(output);
                    dump.print(" " + output.buildResult().getStringOr("variant", "?"));
                    world.setBlockAndUpdate(fixed, Blocks.AIR.defaultBlockState());
                    for (int tick = 0; tick < 110 && !e.isRemoved(); tick++) e.tick();
                    for (var drop : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, hitArea)) {
                        dump.print(" " + stackBytes(world, drop.getItem()));
                        drop.discard();
                    }
                    e.discard();
                }
                dump.println();
            }
        }
        var north = net.minecraft.core.Direction.NORTH;
        var click = new net.minecraft.world.phys.BlockHitResult(Vec3.atCenterOf(at), north, at, false);
        Runnable use = () -> p.gameMode.useItemOn(p, world, p.getItemInHand(hand), hand, click);
        server.getCommands().performPrefixedCommand(source, "fill 5 77 5 11 83 11 air");
        world.setBlockAndUpdate(at.below(), Blocks.STONE.defaultBlockState());
        for (var item : List.of(Items.PAINTING, Items.ITEM_FRAME)) {
            for (var block : List.of(Blocks.CHEST, Blocks.BARREL, Blocks.CRAFTING_TABLE, Blocks.HOPPER,
                    Blocks.BEACON, Blocks.ANVIL, Blocks.LECTERN, Blocks.OAK_DOOR, Blocks.OAK_TRAPDOOR,
                    Blocks.NOTE_BLOCK, Blocks.OAK_SIGN, Blocks.REPEATER, Blocks.COMPARATOR, Blocks.STONE)) {
                for (boolean sneak : List.of(false, true)) {
                    world.setBlockAndUpdate(at, block.defaultBlockState());
                    p.setShiftKeyDown(sneak);
                    p.setItemInHand(hand, new ItemStack(item, 2));
                    use.run();
                    p.closeContainer();
                    dump.printf("use %s %s %b %d", item, BuiltInRegistries.BLOCK.getKey(block),
                        sneak, p.getItemInHand(hand).getCount());
                    for (var e : world.getEntities(p, area, e -> e.getType() == EntityTypes.PAINTING || e.getType() == EntityTypes.ITEM_FRAME)) {
                        if (block == Blocks.STONE) world.setBlockAndUpdate(at, Blocks.AIR.defaultBlockState());
                        int ticks = 0;
                        while (!e.isRemoved() && ticks < 110) { e.tick(); ticks++; }
                        dump.print(" " + ticks);
                        e.discard();
                    }
                    dump.println();
                    world.setBlockAndUpdate(at, Blocks.AIR.defaultBlockState());
                    for (var drop : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, area)) drop.discard();
                }
            }
        }
        p.setShiftKeyDown(false);
        world.setBlockAndUpdate(at, Blocks.STONE.defaultBlockState());
        var earth = world.registryAccess().lookupOrThrow(Registries.PAINTING_VARIANT)
            .getOrThrow(ResourceKey.create(Registries.PAINTING_VARIANT, Identifier.withDefaultNamespace("earth")));
        var inline = new ItemStack(Items.PAINTING);
        inline.set(DataComponents.PAINTING_VARIANT, net.minecraft.core.Holder.direct(earth.value()));
        p.setItemInHand(hand, inline);
        use.run();
        dump.printf("inline %d%n", p.getItemInHand(hand).getCount());
        p.setItemInHand(hand, new ItemStack(Items.ITEM_FRAME));
        use.run();
        p.setItemInHand(hand, new ItemStack(Items.PAINTING));
        world.getRandom().setSeed(42);
        long first = world.getRandom().nextLong();
        world.getRandom().setSeed(42);
        use.run();
        dump.printf("overlap %d %b%n", p.getItemInHand(hand).getCount(), world.getRandom().nextLong() == first);
        for (var e : world.getEntities(p, area, e -> e.getType() == EntityTypes.ITEM_FRAME)) e.discard();
        // Place east first and remove the west support first. Observe the
        // order in which a real level tick adds the two drops.
        var east = new BlockPos(11, 90, 8);
        var west = new BlockPos(5, 90, 8);
        for (int visit = 0; visit < 2; visit++) {
            for (var support : List.of(east, west)) {
                world.setBlockAndUpdate(support, Blocks.STONE.defaultBlockState());
                var hit = new net.minecraft.world.phys.BlockHitResult(Vec3.atCenterOf(support),
                    net.minecraft.core.Direction.NORTH, support, false);
                p.setItemInHand(hand, new ItemStack(Items.PAINTING));
                p.gameMode.useItemOn(p, world, p.getItemInHand(hand), hand, hit);
            }
            if (visit == 1) break; // Keep the second pair for the entity region replay.
            world.setBlockAndUpdate(west, Blocks.AIR.defaultBlockState());
            world.setBlockAndUpdate(east, Blocks.AIR.defaultBlockState());
            int drops = 0;
            for (int tick = 1; tick <= 110 && drops < 2; tick++) {
                world.tick(() -> true);
                for (var e : com.google.common.collect.ImmutableList.copyOf(world.getAllEntities())) {
                    if (e instanceof net.minecraft.world.entity.item.ItemEntity drop && drop.getItem().is(Items.PAINTING)) {
                        dump.printf("drop %d %s%n", tick, drop.getX());
                        drops++;
                        e.discard();
                    }
                }
            }
            if (drops != 2) throw new AssertionError("Missing drops");
        }
    }

    static void placementClicks(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var p = anchor(world, 1, 8.5, 80, 5.5, false);
        var listener = new CombatClient() {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                    io.netty.channel.ChannelFutureListener listener, boolean flush) {
                if (packet instanceof ClientboundSoundPacket sound &&
                        sound.getSound().value().location().getPath().equals("item.bucket.empty_powder_snow"))
                    dump.printf("pitch %s%n", sound.getPitch());
            }
        }.join(world, "Listener");
        listener.setPos(8.5, 80, 4.5);
        var pos = new BlockPos(8, 80, 8);
        var hand = InteractionHand.MAIN_HAND;
        for (var item : BuiltInRegistries.ITEM) {
            var name = BuiltInRegistries.ITEM.getKey(item).getPath();
            boolean shelf = name.endsWith("_shelf");
            if (!shelf && item != Items.LIGHT && item != Items.VAULT && item != Items.POWDER_SNOW_BUCKET) continue;
            for (var face : net.minecraft.core.Direction.values()) {
                if (shelf != face.getAxis().isHorizontal() || !shelf && face != net.minecraft.core.Direction.UP) continue;
                var base = pos.relative(face.getOpposite());
                world.setBlockAndUpdate(base, Blocks.STONE.defaultBlockState());
                for (int yaw = 0; yaw < (shelf ? 360 : 1); yaw += 45) {
                    world.setBlockAndUpdate(pos, (item == Items.LIGHT ? Blocks.WATER : Blocks.AIR).defaultBlockState());
                    p.setYRot(yaw);
                    p.setItemInHand(hand, new ItemStack(item));
                    var hit = new net.minecraft.world.phys.BlockHitResult(Vec3.atCenterOf(base), face, base, false);
                    p.gameMode.useItemOn(p, world, p.getItemInHand(hand), hand, hit);
                    dump.printf("place %s %d %d %d%n", name, face.ordinal(), yaw, Block.getId(world.getBlockState(pos)));
                    if (item == Items.VAULT) dump.println("vault " + world.getBlockEntity(pos).saveWithoutMetadata(world.registryAccess()));
                }
                world.setBlockAndUpdate(base, Blocks.AIR.defaultBlockState());
                world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
            }
        }
        world.getServer().getPlayerList().remove(listener);
    }

    static void eggComponents(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var server = world.getServer();
        server.setDifficulty(Difficulty.NORMAL, true);
        var p = anchor(world, 1, 8.5, 81, 6, false);
        p.setGameMode(GameType.SURVIVAL);
        var source = server.createCommandSourceStack().withLevel(world).withEntity(p).withSuppressedOutput();
        var hand = InteractionHand.MAIN_HAND;
        var pos = new BlockPos(8, 80, 8);
        var area = new net.minecraft.world.phys.AABB(pos).inflate(10);
        var hit = new net.minecraft.world.phys.BlockHitResult(Vec3.atCenterOf(pos), net.minecraft.core.Direction.UP, pos, false);
        // An entity tag is not an item. Check the same key on a direct summon.
        server.getCommands().performPrefixedCommand(source, "summon sheep 8 81 8 {components:{'minecraft:sheep/color':'red'}}");
        for (var mob : world.getEntitiesOfClass(Mob.class, area)) {
            dump.println("summon sheep Color sheep=" + saveMob(world, mob).get("Color"));
            mob.discard();
        }
        // Component, item value, saved field, conflicting entity data, optional related mob.
        for (String row : """
                axolotl/variant blue Variant 2
                cat/collar blue CollarColor 3b
                cat/variant jellie variant 'minecraft:white'
                cat/sound_variant royal sound_variant 'minecraft:classic'
                chicken/variant cold variant 'minecraft:warm'
                chicken/sound_variant picky sound_variant 'minecraft:classic'
                cow/variant cold variant 'minecraft:warm'
                cow/sound_variant moody sound_variant 'minecraft:classic'
                cow/variant cold variant 'minecraft:warm' mooshroom
                cow/sound_variant moody sound_variant 'minecraft:classic' mooshroom
                cushion/color blue Color 3b
                fox/variant snow Type 'red'
                frog/variant cold variant 'minecraft:warm'
                horse/variant black Variant 258
                llama/variant gray Variant 2
                llama/variant gray Variant 2 trader_llama
                mooshroom/variant brown Type 'red'
                painting/variant kebab variant 'minecraft:aztec'
                parrot/variant green Variant 3
                pig/variant cold variant 'minecraft:warm'
                pig/sound_variant mini sound_variant 'minecraft:big'
                rabbit/variant evil RabbitType 4
                salmon/size large type 'small'
                sheep/color red Color 3b
                sheep/color red Color bogus
                fox/variant snow Type 99
                cow/variant cold variant bogus
                cow/variant cold variant 99
                cow/sound_variant moody sound_variant bogus
                villager/variant desert VillagerData bogus
                villager/variant desert VillagerData {type:bogus}
                villager/variant desert VillagerData bogus zombie_villager
                villager/variant desert VillagerData {type:bogus} zombie_villager
                shulker/color blue Color 3b
                tropical_fish/base_color red Variant 0
                tropical_fish/pattern clayfish Variant 0
                tropical_fish/pattern_color blue Variant 0
                villager/variant swamp VillagerData {type:'minecraft:desert',profession:'minecraft:none',level:1}
                villager/variant swamp VillagerData {type:'minecraft:desert',profession:'minecraft:none',level:1} zombie_villager
                wolf/collar blue CollarColor 3b
                wolf/variant snowy variant 'minecraft:woods'
                wolf/sound_variant cute sound_variant 'minecraft:angry'
                zombie_nautilus/variant warm variant 'minecraft:temperate'
                """.strip().split("\\n")) {
            String[] f = row.split(" ");
            String kind = f.length == 5 ? f[4] : f[0].split("/")[0];
            boolean egg = BuiltInRegistries.ITEM.getOptional(net.minecraft.resources.Identifier.withDefaultNamespace(kind + "_spawn_egg")).isPresent();
            for (String mode : List.of("invalid", "wrong", "hand", "dispense", "data", "dispense-data", "spawner", "baby", "baby-data")) {
                if (!egg && !List.of("wrong", "invalid").contains(mode)) continue;
                String target = mode.equals("wrong") || !egg ? "creeper" : kind;
                String conflict = ",entity_data={id:'minecraft:" + target + "'," + f[2] + ":" + f[3] + "}";
                String item = target + "_spawn_egg[" + f[0] + "=" + (mode.equals("invalid") ? "bogus" : f[1])
                    + (mode.endsWith("data") || mode.equals("spawner") ? conflict : "") + "]";
                p.setItemInHand(hand, ItemStack.EMPTY);
                server.getCommands().performPrefixedCommand(source, "item replace entity @s weapon.mainhand with " + item);
                var held = p.getItemInHand(hand);
                dump.printf("%s %s %s", mode, item, f[2]);
                if (held.isEmpty()) {
                    dump.println(" rejected");
                    continue;
                }
                world.setBlockAndUpdate(pos, Blocks.STONE.defaultBlockState());
                Mob adult = null;
                switch (mode) {
                    case "baby", "baby-data" -> {
                        var type = BuiltInRegistries.ENTITY_TYPE.getOptional(net.minecraft.resources.Identifier.withDefaultNamespace(kind)).orElseThrow();
                        adult = placeMob(world, (Mob)type.create(world, EntitySpawnReason.COMMAND), 8.5, 81, 8.5);
                        adult.finalizeSpawn(world, world.getCurrentDifficultyAt(pos), EntitySpawnReason.COMMAND, null);
                        p.interactOn(adult, hand, Vec3.ZERO);
                        p.stopRiding();
                        if (p.containerMenu != p.inventoryMenu) p.closeContainer();
                    }
                    case "dispense", "dispense-data" -> {
                        var state = Blocks.DISPENSER.defaultBlockState();
                        world.setBlockAndUpdate(pos, state);
                        var box = (net.minecraft.world.Container)world.getBlockEntity(pos);
                        box.setItem(0, held.copy());
                        state.tick(world, pos, world.getRandom());
                        box.clearContent();
                    }
                    case "spawner" -> {
                        world.setBlockAndUpdate(pos, Blocks.SPAWNER.defaultBlockState());
                        p.gameMode.useItemOn(p, world, held, hand, hit);
                        var tag = world.getBlockEntity(pos).saveWithoutMetadata(world.registryAccess());
                        dump.print(" " + tag.getCompoundOrEmpty("SpawnData").getCompoundOrEmpty("entity"));
                    }
                    default -> p.gameMode.useItemOn(p, world, held, hand, hit);
                }
                var mobs = world.getEntitiesOfClass(Mob.class, area);
                // A rare young zombie villager arrives on a chicken. Look for those
                // before the loop takes the rider off.
                var ridden = mobs.stream().filter(m -> m.getType() == EntityTypes.CHICKEN
                    && m.hasPassenger(r -> r.getType() == EntityTypes.ZOMBIE_VILLAGER && ((Mob) r).isBaby())).toList();
                for (var mob : mobs) {
                    if (mob != adult && !ridden.contains(mob)) {
                        var tag = saveMob(world, mob);
                        var value = f[2].equals("VillagerData") ? tag.getCompoundOrEmpty(f[2]).get("type") : tag.get(f[2]);
                        dump.printf(" %s=%s", BuiltInRegistries.ENTITY_TYPE.getKey(mob.getType()).getPath(), value);
                    }
                    mob.discard();
                }
                dump.println();
            }
        }
    }

    static void eggUse(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var p = anchor(world, 1, 8.5, 82, 8.5, false);
        p.setGameMode(GameType.SURVIVAL);
        p.setXRot(90);
        var hand = InteractionHand.MAIN_HAND;
        var pos = new BlockPos(8, 80, 8);
        var area = new net.minecraft.world.phys.AABB(pos).inflate(10);
        var hit = new net.minecraft.world.phys.BlockHitResult(Vec3.atCenterOf(pos), net.minecraft.core.Direction.UP, pos, false);
        for (var difficulty : List.of(Difficulty.PEACEFUL, Difficulty.NORMAL)) {
            world.getServer().setDifficulty(difficulty, true);
            for (var item : BuiltInRegistries.ITEM) {
                var name = BuiltInRegistries.ITEM.getKey(item).getPath();
                if (!name.endsWith("_spawn_egg")) continue;
                var type = BuiltInRegistries.ENTITY_TYPE.getOptional(net.minecraft.resources.Identifier.withDefaultNamespace(
                    name.substring(0, name.length() - "_spawn_egg".length()))).orElseThrow();
                dump.printf("%s %s", difficulty.name(), name);
                for (String mode : List.of("block", "water", "parent", "dispenser")) {
                    p.setPos(8.5, 82, 8.5);
                    p.setXRot(90);
                    world.setBlockAndUpdate(pos, (mode.equals("water") ? Blocks.WATER : Blocks.STONE).defaultBlockState());
                    var held = new ItemStack(item, 2);
                    p.setItemInHand(hand, held);
                    switch (mode) {
                        case "block" -> p.gameMode.useItemOn(p, world, held, hand, hit);
                        case "water" -> p.gameMode.useItem(p, world, held, hand);
                        case "parent" -> {
                            world.getServer().setDifficulty(Difficulty.NORMAL, true);
                            var mob = placeMob(world, (Mob)type.create(world, EntitySpawnReason.COMMAND), 8.5, 81, 8.5);
                            mob.finalizeSpawn(world, world.getCurrentDifficultyAt(pos), EntitySpawnReason.COMMAND, null);
                            world.getServer().setDifficulty(difficulty, true);
                            p.interactOn(mob, hand, Vec3.ZERO);
                            p.stopRiding();
                            if (p.containerMenu != p.inventoryMenu) p.closeContainer();
                        }
                        case "dispenser" -> {
                            var state = Blocks.DISPENSER.defaultBlockState();
                            world.setBlockAndUpdate(pos, state);
                            var box = (net.minecraft.world.Container)world.getBlockEntity(pos);
                            box.setItem(0, held.copy());
                            state.tick(world, pos, world.getRandom());
                            held = box.getItem(0);
                            box.clearContent();
                        }
                    }
                    dump.printf(" %d", held.getCount());
                    world.getEntities(p, area, e -> true).forEach(e -> e.discard());
                }
                dump.println();
            }
        }
        // Count companions before either the new mob or its passengers can tick.
        world.setBlockAndUpdate(pos, Blocks.STONE.defaultBlockState());
        p.setPos(8.5, 81, 6);
        for (var egg : List.of(Items.ZOMBIE_HORSE_SPAWN_EGG, Items.HUSK_SPAWN_EGG,
                Items.DROWNED_SPAWN_EGG, Items.SPIDER_SPAWN_EGG, Items.STRIDER_SPAWN_EGG)) {
            var server = world.getServer();
            var source = server.createCommandSourceStack().withLevel(world).withEntity(p).withSuppressedOutput();
            for (String suffix : List.of("", "[chicken/variant=cold]")) {
                String item = BuiltInRegistries.ITEM.getKey(egg).getPath() + suffix;
                server.getCommands().performPrefixedCommand(source, "item replace entity @s weapon.mainhand with " + item);
                var stack = p.getItemInHand(hand);
                if (!stack.is(egg)) throw new AssertionError(item);
                int groups = 0;
                int trials = 1024;
                for (int i = 0; i < trials; i++) {
                    var held = stack.copy();
                    p.setItemInHand(hand, held);
                    p.gameMode.useItemOn(p, world, held, hand, hit);
                    var spawned = world.getEntities(p, area, e -> e instanceof Mob);
                    if (spawned.isEmpty()) throw new AssertionError(egg);
                    // A baby can find a chicken independently of a mounted group.
                    if (spawned.stream().filter(e -> e.getType() != EntityTypes.CHICKEN).count() > 1) groups++;
                    spawned.forEach(e -> e.discard());
                }
                dump.printf("group %s %d %d%n", item, trials, groups);
            }
        }
        for (int x = 3; x <= 13; x++) for (int z = 3; z <= 13; z++)
            world.setBlockAndUpdate(new BlockPos(x, 80, z), Blocks.STONE.defaultBlockState());
        p.setPos(8.5, 81, 6);
        p.setItemInHand(hand, new ItemStack(Items.BEEF, 2));
        for (int x : List.of(8, 9)) {
            var wolf = placeMob(world, EntityTypes.WOLF.create(world, EntitySpawnReason.COMMAND), x, 81, 8);
            p.interactOn(wolf, hand, Vec3.ZERO);
            dump.printf("feed %d %b%n", p.getItemInHand(hand).getCount(), wolf.isInLove());
        }
        tickN(world, 150);
        for (var wolf : world.getEntitiesOfClass(net.minecraft.world.entity.animal.wolf.Wolf.class, area))
            dump.printf("wolf %b %b%n", wolf.isBaby(), wolf.isTame());
    }

    static void utility(ServerLevel world, boolean spawners) throws Exception {
        forceArea(world, 0);
        var p = anchor(world, 1, 8.5, 82, 8.5, false);
        p.setXRot(90);
        var pos = new BlockPos(8, 80, 8);
        var area = new net.minecraft.world.phys.AABB(pos).inflate(4);
        var server = world.getServer();
        var source = server.createCommandSourceStack().withLevel(world).withEntity(p).withSuppressedOutput();
        java.util.function.Consumer<String> run = cmd -> server.getCommands().performPrefixedCommand(source, cmd);
        var cases = spawners ? List.of("spawner", "cooldown-spawner") : List.of("block", "slab", "blocked", "water", "miss", "configured",
            "offspring", "custom-child", "mismatch", "baby", "zombie", "tag", "blank", "missing",
            "side-air", "side-slab", "side-fence", "top-fence", "top-snow3", "top-grass", "lava", "flowing",
            "data-name", "data-rot", "named-zombie", "plain-zombie", "rename", "same-name", "leashed",
            "saddled-pig", "wolf", "horse", "villager-tag", "villager-egg", "cow-egg-villager",
            "villager-other", "villager-cooldown", "squid-egg", "chicken-egg", "cooldown", "cooldown-water", "cooldown-tag",
            "cooldown-offspring", "cooldown-mixed");
        for (var mode : List.of(GameType.SURVIVAL, GameType.CREATIVE, GameType.ADVENTURE))
        for (var hand : InteractionHand.values())
        for (String test : cases) {
            p.setGameMode(mode);
            p.setPos(8.5, 82, 8.5);
            if (p.containerMenu != p.inventoryMenu) p.closeContainer();
            for (String group : List.of("cow_spawn_egg", "villager_spawn_egg", "name_tag"))
                p.getCooldowns().removeCooldown(net.minecraft.resources.Identifier.withDefaultNamespace(group));
            run.accept("fill 8 80 8 9 81 8 air");
            run.accept("fill 8 79 8 9 79 8 stone");
            run.accept("setblock 8 80 8 stone");
            switch (test) {
                case "blocked" -> run.accept("setblock 8 81 8 stone");
                case "water", "cooldown-water" -> run.accept("setblock 8 80 8 water");
                case "slab" -> run.accept("setblock 8 80 8 stone_slab");
                case "side-air" -> run.accept("setblock 9 79 8 air");
                case "side-slab" -> run.accept("setblock 9 80 8 stone_slab");
                case "side-fence" -> run.accept("setblock 9 79 8 oak_fence");
                case "top-fence" -> run.accept("setblock 8 80 8 oak_fence");
                case "top-snow3" -> run.accept("setblock 8 80 8 snow[layers=3]");
                case "top-grass" -> run.accept("setblock 8 81 8 short_grass");
                case "lava" -> run.accept("setblock 8 80 8 lava");
                case "flowing" -> run.accept("setblock 8 80 8 water[level=1]");
            }
            var face = test.startsWith("side-") ? net.minecraft.core.Direction.EAST : net.minecraft.core.Direction.UP;
            var at = test.equals("top-grass") ? pos.above() : pos;
            var hit = new net.minecraft.world.phys.BlockHitResult(Vec3.atCenterOf(at), face, at, false);
            if (spawners) run.accept("setblock 8 80 8 spawner{Delay:45s,"
                + "SpawnPotentials:[{weight:2,data:{entity:{id:'minecraft:sheep'}}},{weight:1,data:{entity:{id:'minecraft:pig'}}}],"
                + "SpawnData:{entity:{id:'minecraft:pig',NoAI:1b}}}");
            String slot = hand == InteractionHand.MAIN_HAND ? "weapon.mainhand" : "weapon.offhand";
            String item = switch (test) {
                case "blank" -> "name_tag";
                case "missing" -> "cow_spawn_egg[!entity_data]";
                case "zombie" -> "zombie_spawn_egg";
                case "cooldown", "cooldown-water", "cooldown-spawner", "cooldown-offspring", "cooldown-mixed" -> "cow_spawn_egg[use_cooldown={seconds:5}]";
                case "data-name" -> "cow_spawn_egg[entity_data={id:'minecraft:cow',CustomName:'Data'},custom_name='Pip']";
                case "data-rot" -> "cow_spawn_egg[entity_data={id:'minecraft:cow',Rotation:[90f,0f]}]";
                case "named-zombie" -> "zombie_spawn_egg[custom_name='Pip']";
                case "plain-zombie" -> "zombie_spawn_egg";
                case "tag", "rename", "same-name", "leashed", "saddled-pig", "wolf", "horse", "villager-tag" -> "name_tag[custom_name='Pip']";
                case "villager-egg", "villager-cooldown" -> "villager_spawn_egg";
                case "cow-egg-villager" -> "cow_spawn_egg";
                case "squid-egg" -> "squid_spawn_egg";
                case "chicken-egg" -> "chicken_spawn_egg";
                case "villager-other" -> "villager_spawn_egg[entity_data={id:'minecraft:cow'}]";
                case "cooldown-tag" -> "name_tag[custom_name='Pip',use_cooldown={seconds:5}]";
                case "configured", "custom-child" -> "pig_spawn_egg[entity_data={id:'minecraft:cow',NoAI:1b,Health:4f},custom_name='Pip']";
                default -> "cow_spawn_egg[custom_name='Pip']";
            };
            run.accept("item replace entity @s " + slot + " with " + item + " 2");
            var held = p.getItemInHand(hand);
            if (held.getCount() != 2) throw new IllegalStateException(item);
            var stat = net.minecraft.stats.Stats.ITEM_USED.get(held.getItem());
            int before = p.getStats().getValue(stat);
            var kind = switch (test) {
                case "tag", "blank", "rename", "same-name", "cooldown-tag" -> EntityTypes.CREEPER;
                case "zombie" -> EntityTypes.ZOMBIE;
                case "offspring", "custom-child", "baby", "leashed", "cooldown-offspring" -> EntityTypes.COW;
                case "mismatch", "saddled-pig" -> EntityTypes.PIG;
                case "wolf" -> EntityTypes.WOLF;
                case "horse" -> EntityTypes.HORSE;
                case "villager-tag", "villager-egg", "cow-egg-villager", "villager-other", "villager-cooldown" -> EntityTypes.VILLAGER;
                case "squid-egg" -> EntityTypes.SQUID;
                case "chicken-egg" -> EntityTypes.CHICKEN;
                default -> null;
            };
            if (kind != null) {
                Mob target = placeMob(world, kind.create(world, EntitySpawnReason.COMMAND), 8.5, 81, 8.5);
                if (kind == EntityTypes.VILLAGER)
                    run.accept("data merge entity @e[type=villager,limit=1] {VillagerData:{profession:'minecraft:farmer',level:1,type:'minecraft:plains'}}");
                switch (test) {
                    case "baby" -> target.setBaby(true);
                    case "rename", "same-name" -> target.setCustomName(Component.literal(test.equals("rename") ? "Old" : "Pip"));
                    case "saddled-pig" -> target.setItemSlot(EquipmentSlot.SADDLE, new ItemStack(Items.SADDLE));
                    case "leashed" -> ((net.minecraft.world.entity.Leashable) target).setLeashedTo(p, true);
                    case "wolf" -> ((net.minecraft.world.entity.TamableAnimal) target).tame(p);
                    case "villager-cooldown" -> p.getCooldowns().addCooldown(held, 100);
                }
                p.interactOn(target, hand, Vec3.ZERO);
                if (test.equals("cooldown-tag") || test.equals("cooldown-offspring")) p.interactOn(target, hand, Vec3.ZERO);
                if (test.equals("tag") || test.equals("blank")) {
                    p.setPos(200, 82, 8);
                    for (int tick = 0; tick < 650 && !target.isRemoved(); tick++) target.checkDespawn();
                } else if (!item.startsWith("name_tag")) target.discard();
            } else if (List.of("water", "cooldown-water", "lava", "flowing", "miss").contains(test)) {
                p.gameMode.useItem(p, world, held, hand);
            } else {
                p.gameMode.useItemOn(p, world, held, hand, hit);
                if (test.equals("cooldown")) p.gameMode.useItemOn(p, world, p.getItemInHand(hand), hand, hit);
                for (var mob : world.getEntitiesOfClass(Mob.class, area)) {
                    if (test.equals("cooldown-mixed")) p.interactOn(mob, hand, Vec3.ZERO);
                    if (test.endsWith("-zombie")) {
                        p.setPos(200, 82, 8);
                        for (int tick = 0; tick < 650 && !mob.isRemoved(); tick++) mob.checkDespawn();
                    }
                }
            }
            dump.printf("%s %s %s %s %s %d %d", mode.name(), hand.name(), test, item,
                kind == null ? "-" : BuiltInRegistries.ENTITY_TYPE.getKey(kind), p.getItemInHand(hand).getCount(),
                p.getStats().getValue(stat) - before);
            if (test.startsWith("cooldown")) dump.printf(" cooldown=%b", p.getCooldowns().isOnCooldown(held));
            if (kind != null) dump.printf(" riding=%b trading=%b", p.getVehicle() != null, p.containerMenu != p.inventoryMenu);
            if (spawners) {
                var tag = world.getBlockEntity(pos).saveWithFullMetadata(world.registryAccess());
                var entity = tag.getCompoundOrEmpty("SpawnData").getCompoundOrEmpty("entity");
                dump.printf(" %s %b %d %d %s", entity.getStringOr("id","-"), entity.getBooleanOr("NoAI",false),
                    tag.getIntOr("Delay", -1), tag.getListOrEmpty("SpawnPotentials").size(),
                    tag.getListOrEmpty("SpawnPotentials").getCompoundOrEmpty(0).getCompoundOrEmpty("data")
                        .getCompoundOrEmpty("entity").getStringOr("id", "-"));
            }
            for (var mob : world.getEntitiesOfClass(Mob.class, area)) {
                var tag = saveMob(world, mob);
                dump.printf(" %s %.2f %s %b %b %b %.1f", BuiltInRegistries.ENTITY_TYPE.getKey(mob.getType()),
                    mob.getY(), mob.hasCustomName() ? mob.getName().getString() : "-", mob.isBaby(),
                    tag.getBooleanOr("PersistenceRequired", false), mob.isNoAi(), mob.getHealth());
                if (test.equals("data-rot")) dump.printf(" yaw=%.0f", mob.getYRot());
                if (test.equals("leashed")) dump.printf(" leashed=%b", ((net.minecraft.world.entity.Leashable) mob).isLeashed());
                if (test.equals("wolf")) dump.printf(" sitting=%b", ((net.minecraft.world.entity.TamableAnimal) mob).isOrderedToSit());
                mob.discard();
            }
            dump.println();
        }
    }

    static void portalSpawns(ServerLevel world) throws Exception {
        var server = world.getServer();
        var nether = server.getLevel(Level.NETHER);
        forceArea(world, 0);
        forceArea(nether, 0);
        var player = new CombatClient().join(world, "Observer");
        player.setPos(7.5, 100., 5.);
        var at = new BlockPos(7, 101, 8);
        for (var level : List.of(world, nether)) {
            for (String command : List.of("fill 6 99 8 9 103 8 obsidian",
                     "fill 7 100 8 8 102 8 nether_portal[axis=x]"))
                server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withLevel(level), command);
            for (var scenario : List.of("peaceful", "easy", "normal", "hard", "no-mobs", "no-monsters")) {
                server.setDifficulty(switch (scenario) {
                    case "peaceful" -> Difficulty.PEACEFUL;
                    case "easy" -> Difficulty.EASY;
                    case "hard" -> Difficulty.HARD;
                    default -> Difficulty.NORMAL;
                }, true);
                level.getGameRules().set(GameRules.SPAWN_MOBS, !scenario.equals("no-mobs"), server);
                level.getGameRules().set(GameRules.SPAWN_MONSTERS, !scenario.equals("no-monsters"), server);
                var state = level.getBlockState(at);
                dump.printf("state %s %s %s%n", state, state.isRandomlyTicking(), level.getDifficulty());
                var random = new LegacyRandomSource(42) {
                    int calls;
                    @Override public int nextInt(int bound) {
                        if (calls++ == 0) dump.println("bound " + bound);
                        return super.nextInt(bound);
                    }
                };
                level.tick(() -> true);
                for (int i = 0; i < 40000; i++) state.randomTick(level, at, random);
                level.tick(() -> true);
                int count = 0;
                for (var e : com.google.common.collect.ImmutableList.copyOf(level.getAllEntities())) {
                    if (e.getType() != EntityTypes.ZOMBIFIED_PIGLIN || e.getY() < 99) continue;
                    if (count++ == 0) dump.printf("spawn %s %s %s%n", e.getType(), e.position(), saveMob(level, (Mob) e).getIntOr("PortalCooldown", -1));
                    e.discard();
                }
                dump.printf("%s %s %d%n", level == world ? "overworld" : "nether", scenario, count);
            }
        }
        world.getGameRules().set(GameRules.SPAWN_MONSTERS, true, server);
        for (String floor : List.of("obsidian", "glass", "oak_slab", "magma_block", "air")) {
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
                "setblock 7 99 8 " + floor + " strict");
            var state = world.getBlockState(at);
            var random = new LegacyRandomSource(42);
            for (int i = 0; i < 40000; i++) state.randomTick(world, at, random);
            int count = 0;
            for (var e : com.google.common.collect.ImmutableList.copyOf(world.getAllEntities())) {
                if (e.getType() != EntityTypes.ZOMBIFIED_PIGLIN) continue;
                count++;
                e.discard();
            }
            dump.printf("floor %s %s %d%n", floor, state, count);
        }
        server.getPlayerList().remove(player);
    }

    static void portals(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 0);
        var nether = server.getLevel(Level.NETHER);
        var end = server.getLevel(Level.END);
        forceArea(nether, 0);
        var source = server.createCommandSourceStack();
        for (String command : List.of(
                "fill 6 99 7 10 103 9 obsidian", "fill 7 100 7 8 102 9 air",
                "fill 7 100 8 8 102 8 nether_portal[axis=x]",
                "execute in the_nether run fill 0 99 0 2 103 3 obsidian",
                "execute in the_nether run fill 0 100 1 2 102 2 air",
                "execute in the_nether run fill 1 100 1 1 102 2 nether_portal[axis=z]"))
            server.getCommands().performPrefixedCommand(source, command);
        for (String kind : List.of("pig {NoAI:1b}", "item {Item:{id:stone,count:1}}", "experience_orb {}",
                "oak_boat {}", "minecart {}", "arrow {}", "snowball {}", "ender_pearl {}", "shulker_bullet {}",
                "falling_block {BlockState:\"minecraft:sand\",Time:1}", "tnt {}",
                "cow {NoAI:1b,Passengers:[{id:pig,NoAI:1b}]}")) {
            String[] parts = kind.split(" ", 2);
            server.getCommands().performPrefixedCommand(source, "summon " + parts[0] +
                " 7.6 101 8.4 " + parts[1].replaceFirst("\\{", "{NoGravity:1b,Rotation:[12f,5f],Motion:[0.03d,0.01d,0.02d],"));
            recordTrip(world, nether, parts[0]);
        }
        playerTrip(world, "nether", 101);
        server.getCommands().performPrefixedCommand(source, "summon pig 7.6 100 8.4 {NoAI:1b,PortalCooldown:3}");
        recordTrip(world, nether, "cooldown");
        server.getCommands().performPrefixedCommand(source, "gamerule allow_entering_nether_using_portals false");
        server.getCommands().performPrefixedCommand(source, "summon pig 7.6 100 8.4 {NoAI:1b}");
        recordTrip(world, nether, "disabled");
        server.getCommands().performPrefixedCommand(source, "gamerule allow_entering_nether_using_portals true");
        var player = new CombatClient().join(world, "Rider");
        player.setPos(7.5, 100, 6.5);
        server.getCommands().performPrefixedCommand(source, "summon cow 7.6 100 8.4 {NoAI:1b}");
        world.getEntitiesOfClass(Mob.class, PLOT, e -> e.getType() == EntityTypes.COW).getFirst().setLeashedTo(player, true);
        recordTrip(world, nether, "leashed");
        server.getCommands().performPrefixedCommand(source, "summon pig 7.6 100 8.4 {NoAI:1b}");
        var pig = world.getEntitiesOfClass(Mob.class, PLOT, e -> e.getType() == EntityTypes.PIG).getFirst();
        if (!player.startRiding(pig, true, false)) throw new IllegalStateException("seat");
        recordTrip(world, nether, "ridden");
        server.getPlayerList().remove(player);
        forceArea(end, 0);
        end.getChunk(6, 0);
        server.getCommands().performPrefixedCommand(source, "setblock 7 100 8 end_portal");
        server.getCommands().performPrefixedCommand(source, "summon pig 7.6 100 8.4 {NoAI:1b,Rotation:[12f,5f],Motion:[0.03d,0.01d,0.02d]}");
        recordTrip(world, end, "end");
        for (String kind : List.of("cow {NoAI:1b}", "item {Item:{id:stone,count:1}}", "oak_boat {}", "minecart {}", "arrow {}")) {
            String[] parts = kind.split(" ", 2);
            server.getCommands().performPrefixedCommand(source, "summon " + parts[0] + " 7.6 100.45 8.4 " + parts[1]);
            recordTrip(world, end, "end-" + parts[0]);
        }
        playerTrip(world, "end", 100.45);
        for (String kind : List.of("pig {NoAI:1b}", "cow {NoAI:1b}", "item {Item:{id:stone,count:1}}", "oak_boat {}", "minecart {}", "arrow {}", "player")) {
            server.getCommands().performPrefixedCommand(source, "setblock 7 100 8 air");
            server.getCommands().performPrefixedCommand(source, "setblock 7 100 8 end_gateway{exit_portal:[I;12,120,5],ExactTeleport:1b}");
            if (kind.equals("player")) {
                playerTrip(world, "gateway", 100.45);
            } else {
                String[] parts = kind.split(" ", 2);
                server.getCommands().performPrefixedCommand(source, "summon " + parts[0] + " 7.6 100.45 8.4 " + parts[1]);
                recordTrip(world, nether, "gateway-" + parts[0]);
            }
        }
        server.getCommands().performPrefixedCommand(source, "execute in the_end run setblock 7 100 8 end_portal");
        server.getCommands().performPrefixedCommand(source, "execute in the_end run summon pig 7.6 100 8.4 {NoAI:1b,Rotation:[12f,5f],Motion:[0.03d,0.01d,0.02d]}");
        recordTrip(end, world, "return");
        server.getCommands().performPrefixedCommand(source, "worldborder set 16");
        server.getCommands().performPrefixedCommand(source, "execute in the_nether run summon pig 1.5 100 1.5 {NoAI:1b}");
        recordTrip(nether, world, "border");
    }

    static void playerTrip(ServerLevel world, String name, double y) throws Exception {
        var player = new CombatClient().join(world, "Walker");
        player.setGameMode(GameType.CREATIVE);
        player.setPos(7.6, y, 8.4);
        for (int tick = 0; tick < 5; tick++) {
            world.tick(() -> true);
            player.doTick();
            dump.printf("player-%s %d %s %s %d%n", name, tick + 1, player.level().dimension(), player.position(), player.getPortalCooldown());
        }
        world.getServer().getPlayerList().remove(player);
    }

    static void recordTrip(ServerLevel from, ServerLevel to, String name) {
        for (int tick = 0; tick <= 3; tick++) {
            if (tick > 0) from.tick(() -> true);
            for (var level : List.of(from, to)) {
                for (var e : com.google.common.collect.ImmutableList.copyOf(level.getAllEntities())) {
                    if (e.getType() == EntityTypes.END_CRYSTAL) continue;
                    var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, level.registryAccess());
                    e.saveWithoutId(output);
                    dump.printf("%s %d %s %s %s %s %s %s %s %s%n", name, tick, level == from ? "in" : "out",
                        e.getType(), e.position(), e.getDeltaMovement(), e.getYRot(), e.getXRot(),
                        output.buildResult().getIntOr("PortalCooldown", -1), e.isPassenger());
                }
            }
        }
        for (var level : List.of(from, to))
            for (var e : com.google.common.collect.ImmutableList.copyOf(level.getAllEntities()))
                if (!(e instanceof ServerPlayer) && e.getType() != EntityTypes.END_CRYSTAL) e.discard();
    }

    static void dumpAll(String name, ServerLevel a, ServerLevel b, int tick) {
        for (var level : List.of(a, b)) {
            for (var e : com.google.common.collect.ImmutableList.copyOf(level.getAllEntities())) {
                if (e.getType() == EntityTypes.END_CRYSTAL) continue;
                var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, level.registryAccess());
                e.saveWithoutId(output);
                var tag = output.buildResult();
                dump.printf("%s %d %s %s %s %s %s %s %s leash=%s item=%s%n", name, tick, level == a ? "A" : "B",
                    e.getType(), e.position(), e.getDeltaMovement(), e.getYRot(),
                    tag.getIntOr("PortalCooldown", -1), e.isPassenger(), tag.get("leash"),
                    e instanceof net.minecraft.world.entity.item.ItemEntity item ? item.getItem().toString() : "-");
            }
        }
    }

    static void portalReview(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 0);
        var nether = server.getLevel(Level.NETHER);
        var end = server.getLevel(Level.END);
        forceArea(nether, 0);
        var source = server.createCommandSourceStack();
        for (String command : List.of(
                "fill 6 99 7 10 103 9 obsidian", "fill 7 100 7 8 102 9 air",
                "fill 7 100 8 8 102 8 nether_portal[axis=x]",
                "execute in the_nether run fill 0 99 0 2 103 3 obsidian",
                "execute in the_nether run fill 0 100 1 2 102 2 air",
                "execute in the_nether run fill 1 100 1 1 102 2 nether_portal[axis=z]"))
            server.getCommands().performPrefixedCommand(source, command);
        // The arrow starts and ends outside the lava.
        server.getCommands().performPrefixedCommand(source, "setblock 3 101 2 lava");
        server.getCommands().performPrefixedCommand(source, "summon arrow 1.5 101.5 2.5 {Motion:[4.0d,0.0d,0.0d],NoGravity:1b}");
        world.tick(() -> true);
        for (var e : world.getAllEntities()) {
            if (e.getType() == EntityTypes.ARROW) dump.printf("lava %s %d%n", e.position(), e.getRemainingFireTicks());
        }
        clearPortalPlot(world, nether);
        server.getCommands().performPrefixedCommand(source, "setblock 3 101 2 air");
        // Follow both ends of the lead for several ticks.
        var player = new CombatClient().join(world, "Holder");
        player.setPos(7.5, 100, 6.5);
        server.getCommands().performPrefixedCommand(source, "summon cow 7.6 100 8.4 {NoAI:1b}");
        world.getEntitiesOfClass(Mob.class, PLOT, e -> e.getType() == EntityTypes.COW).getFirst().setLeashedTo(player, true);
        for (int t = 0; t <= 8; t++) {
            if (t > 0) { world.tick(() -> true); nether.tick(() -> true); }
            dumpAll("leash", world, nether, t);
        }
        clearPortalPlot(world, nether);
        // Fence knot leash.
        server.getCommands().performPrefixedCommand(source, "setblock 7 100 6 oak_fence");
        server.getCommands().performPrefixedCommand(source, "summon cow 7.6 100 8.4 {NoAI:1b}");
        var knot = net.minecraft.world.entity.decoration.LeashFenceKnotEntity.getOrCreateKnot(world, new BlockPos(7, 100, 6));
        world.getEntitiesOfClass(Mob.class, PLOT, e -> e.getType() == EntityTypes.COW).getFirst().setLeashedTo(knot, true);
        for (int t = 0; t <= 8; t++) {
            if (t > 0) { world.tick(() -> true); nether.tick(() -> true); }
            dumpAll("knot", world, nether, t);
        }
        clearPortalPlot(world, nether);
        server.getCommands().performPrefixedCommand(source, "setblock 7 100 6 air");
        // A cart carrying a pig.
        server.getCommands().performPrefixedCommand(source, "summon minecart 7.6 100 8.4 {Passengers:[{id:pig,NoAI:1b}]}");
        for (int t = 0; t <= 3; t++) {
            if (t > 0) world.tick(() -> true);
            dumpAll("cartpig", world, nether, t);
        }
        clearPortalPlot(world, nether);
        // Only the rider touches the portal: the cow sits below the opening.
        for (String command : List.of("fill 6 99 7 10 106 9 air", "fill 6 101 8 9 105 8 obsidian",
                "fill 7 102 8 8 104 8 nether_portal[axis=x]"))
            server.getCommands().performPrefixedCommand(source, command);
        server.getCommands().performPrefixedCommand(source, "summon cow 7.6 100 8.4 {NoAI:1b,NoGravity:1b,Passengers:[{id:pig,NoAI:1b}]}");
        for (int t = 0; t <= 4; t++) {
            if (t > 0) world.tick(() -> true);
            dumpAll("rideronly", world, nether, t);
        }
        clearPortalPlot(world, nether);
        dump.println("player " + player.level().dimension() + " " + player.position());
        server.getPlayerList().remove(player);
        // End return to a covered world spawn.
        forceArea(end, 0);
        end.getChunk(6, 0);
        server.getCommands().performPrefixedCommand(source, "fill -1 -60 -1 1 -50 1 stone");
        server.getCommands().performPrefixedCommand(source, "setblock 0 -45 0 stone");
        dump.println("spawn " + world.getRespawnData());
        server.getCommands().performPrefixedCommand(source, "execute in the_end run setblock 7 100 8 end_portal");
        server.getCommands().performPrefixedCommand(source, "execute in the_end run summon pig 7.6 100 8.4 {NoAI:1b}");
        server.getCommands().performPrefixedCommand(source, "execute in the_end run summon item 7.6 100 8.4 {Item:{id:stone,count:1}}");
        for (int t = 0; t <= 3; t++) {
            if (t > 0) end.tick(() -> true);
            dumpAll("covered", end, world, t);
        }
        clearPortalPlot(end, world);
    }

    static void clearPortalPlot(ServerLevel a, ServerLevel b) {
        for (var level : List.of(a, b))
            for (var e : com.google.common.collect.ImmutableList.copyOf(level.getAllEntities()))
                if (!(e instanceof ServerPlayer) && e.getType() != EntityTypes.END_CRYSTAL) e.discard();
    }

    static void leashLong(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 0);
        var nether = server.getLevel(Level.NETHER);
        forceArea(nether, 0);
        var source = server.createCommandSourceStack();
        for (String command : List.of(
                "fill 6 99 7 10 103 9 obsidian", "fill 7 100 7 8 102 9 air",
                "fill 7 100 8 8 102 8 nether_portal[axis=x]",
                "execute in the_nether run fill 0 99 0 2 103 3 obsidian",
                "execute in the_nether run fill 0 100 1 2 102 2 air",
                "execute in the_nether run fill 1 100 1 1 102 2 nether_portal[axis=z]",
                "execute in the_nether run fill 6 100 5 8 102 7 air",
                "setblock 7 100 6 oak_fence"))
            server.getCommands().performPrefixedCommand(source, command);
        var holder = new CombatClient().join(world, "Holder");
        holder.setPos(7.5, 100, 6.5);
        for (String kind : List.of("knot", "player")) {
            server.getCommands().performPrefixedCommand(source, "summon cow 7.6 100 8.4 {NoAI:1b}");
            Entity holderEntity = kind.equals("knot") ? net.minecraft.world.entity.decoration.LeashFenceKnotEntity.getOrCreateKnot(world, new BlockPos(7, 100, 6)) : holder;
            world.getEntitiesOfClass(Mob.class, PLOT, e -> e.getType() == EntityTypes.COW).getFirst().setLeashedTo(holderEntity, true);
            String last = "";
            for (int t = 0; t <= 400; t++) {
                if (t > 0) { world.tick(() -> true); nether.tick(() -> true); }
                var sb = new StringBuilder();
                for (var level : List.of(world, nether))
                    for (var e : com.google.common.collect.ImmutableList.copyOf(level.getAllEntities())) {
                        if (e instanceof ServerPlayer) continue;
                        var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, level.registryAccess());
                        e.saveWithoutId(output);
                        sb.append(level == world ? " OW " : " N ").append(e.getType()).append(" leash=").append(output.buildResult().get("leash"))
                          .append(e instanceof Mob m ? " leashed=" + m.isLeashed() + " tc=" + (m.tickCount / 50) + " pos=" + m.blockPosition() : "")
                          .append(e instanceof net.minecraft.world.entity.item.ItemEntity item ? " " + item.getItem() + " " + e.blockPosition() : "");
                    }
                var now = sb.toString();
                if (!now.equals(last)) dump.println(kind + "long " + t + now);
                last = now;
            }
            clearPortalPlot(world, nether);
        }
        server.getPlayerList().remove(holder);
    }

    static void residency(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 0);
        var nether = server.getLevel(Level.NETHER);
        var source = server.createCommandSourceStack();
        for (String command : List.of("fill 6 99 8 9 103 8 obsidian", "fill 7 100 8 8 102 8 air",
                "setblock 7 100 8 fire", "summon item 7.6 101 8.4 {Item:{id:stone,count:1},Motion:[0.0d,0.0d,0.0d]}",
                "summon pig 7.6 100 8.4 {}"))
            server.getCommands().performPrefixedCommand(source, command);
        dump.println("before " + nether.hasChunk(0, 0) + " " + nether.hasChunk(-1, 0));
        String last = "";
        for (int t = 1; t <= 1500; t++) {
            world.tick(() -> true);
            nether.tick(() -> true);
            var sb = new StringBuilder();
            sb.append(" chunks");
            for (int x = -2; x <= 1; x++) for (int z = -2; z <= 1; z++) if (nether.hasChunk(x, z)) sb.append(" ").append(x).append(",").append(z);
            for (var e : com.google.common.collect.ImmutableList.copyOf(nether.getAllEntities()))
                sb.append(" | ").append(e.getType()).append(" ").append(e.blockPosition()).append(" ticking=").append(nether.isPositionEntityTicking(e.blockPosition()));
            var now = sb.toString();
            if (!now.equals(last)) dump.println("t " + t + now);
            if (t % 100 == 0) for (var e : com.google.common.collect.ImmutableList.copyOf(nether.getAllEntities()))
                dump.println("  at " + t + " " + e.getType() + " " + e.position() + " age " + e.tickCount);
            last = now;
        }
    }

    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("mobs");
            var packs = ServerPacksSource.createPackRepository(storage);
            boolean live = args[0].equals("siege") || args[0].equals("mount-clicks") || args[0].equals("animal-gear") || args[0].equals("worn") || args[0].equals("item-edges") || args[0].equals("armour-timing") || args[0].equals("walk-edges") || args[0].equals("walk-surfaces") || args[0].equals("idle-walks") || WildlifeProbe.MODES.contains(args[0]) || List.of("reinforcements", "script", "push", "guardian-boxed", "guardian-review", "guardians", "guardian-spawns", "wither-fight", "wither", "paintings", "placement-clicks", "egg-use", "egg-components", "utility", "egg-spawners", "rabbit-gardens", "rabbits", "rabbit-spawns", "wildlife-spawns", "bat-dark", "bat-floor", "bat-night3", "bats", "bat-flight", "bat-spawns", "residency", "leash-long", "portal-review", "portal-blocks", "portal-spawns", "portals", "hearts", "trader-spawns", "village-mobs", "special", "phantoms", "melee-waits", "vindicator", "illagers", "patrols", "tamePack", "skelFamily", "catPlots", "companionBehaviour", "companionDetails", "companion-spawns", "companions", "farm-animals", "farm-spawns", "effects", "effects-reactions", "copper", "copper-reach", "aquatic", "aquatic-reload", "water-spawns", "bee-spawns", "bees", "bee-farms", "natural", "slimes", "suffocation", "peaceful", "path", "stray-conversion", "zombie-doors", "mob-pickup", "creeper-drops", "frostbite", "zombie-variants", "variant-spawns", "variant-groups", "swimming", "winter-data",
                "bee-routes", "wolf-hunts", "noai-motion", "chase", "shulkers", "horse-turns", "rider-physics", "noai-push", "winter-review", "villager-restock", "village", "trade-progress", "trades", "trade-rebalance", "trade-maps", "trade-normal", "trade-repeat", "village-work").contains(args[0]);
            boolean netherMobs = args[0].equals("nether-mobs");
            boolean netherRules = args[0].equals("rules") && args.length > 1 && args[1].equals("nether");
            boolean fixture = live || netherMobs || List.of("rules", "ghast", "strider", "falls", "falls-pack").contains(args[0]);
            boolean real = fixture || args[0].equals("normal") || args[0].equals("survey");
            repeatMaps = args[0].equals("trade-repeat");
            boolean normalMaps = (args[0].equals("siege") && args.length > 1 && args[1].equals("natural")) || repeatMaps || args[0].equals("trade-normal");
            mapsEnabled = args[0].equals("trade-maps") || normalMaps;
            rebalance = args[0].equals("trade-rebalance");
            // The third desert village lies beyond the first 1,024 grid cells.
            long fixtureSeed = repeatMaps ? 3667843499152960800L : 42;
            var server = real ? probeServer(storage, packs, fixture ? fixtureSeed : Long.parseLong(args[1]), fixture && !normalMaps)
                : GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = real ? MinecraftServer.class.getDeclaredMethod("createLevels")
                : GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            try (var file = new PrintWriter(Files.newBufferedWriter(Path.of(args[0].equals("aquatic-reload") ? "reload.txt" : "mobs.txt")))) {
                dump = file;
                switch (args[0]) {
                    case "shulkers" -> ShellProbe.run(server.overworld());
                    case "script" -> StandProbe.run(server.overworld(), List.of(args).subList(1, args.length));
                    case "push" -> push(server.overworld());
                    case "chase" -> chase(server.overworld());
                    case "noai-motion" -> noAiMotion(server.overworld());
                    case "horse-turns" -> horseTurns(server.overworld());
                    case "rider-physics" -> riderPhysics(server.overworld());
                    case "noai-push" -> noAiPush(server.overworld());
                    case "paintings" -> paintings(server.overworld());
                    case "portal-blocks" -> portalBlocks(server.overworld());
                    case "placement-clicks" -> placementClicks(server.overworld());
                    case "egg-use" -> eggUse(server.overworld());
                    case "egg-components" -> eggComponents(server.overworld());
                    case "utility", "egg-spawners" -> utility(server.overworld(), args[0].equals("egg-spawners"));
                    case "portal-spawns" -> portalSpawns(server.overworld());
                    case "portals" -> portals(server.overworld());
                    case "portal-review" -> portalReview(server.overworld());
                    case "leash-long" -> leashLong(server.overworld());
                    case "residency" -> residency(server.overworld());
                    case "boats" -> boats(server.overworld());
                    case "guardian-boxed" -> guardianBoxed(server.overworld());
                    case "guardian-review" -> guardianReview(server.overworld());
                    case "guardians" -> guardians(server.overworld());
                    case "guardian-spawns" -> guardianSpawns(server.overworld());
                    case "water-spawns" -> waterSpawns(server.overworld());
                    case "aquatic" -> aquatic(server.overworld());
                    case "aquatic-reload" -> aquaticReload(server.overworld());
                    case "camel-idle" -> camelIdle(server.overworld());
                    case "mounts", "mount-spawns" -> mounts(server.overworld(), args[0].equals("mount-spawns"));
                    case "bounce" -> bounce(server.overworld());
                    case "riding" -> riding(server.overworld());
                    case "jockeys" -> jockeys(server.overworld());
                    case "projectiles" -> projectiles(server.overworld());
                    case "burn-edges" -> burnEdges(server.overworld());
                    case "local-rain" -> localRain(server.overworld());
                    case "burning" -> burning(server.overworld());
                    case "hit-motion" -> hitMotion(server.overworld(), false);
                    case "hit-tracking" -> hitMotion(server.overworld(), true);
                    case "sweeps" -> sweeps(server.overworld());
                    case "player-fields" -> playerFields(server.overworld());
                    case "combat" -> combat(server.overworld());
                    case "tools" -> tools(server.overworld());
                    case "weapons" -> weapons(server.overworld());
                    case "grudges" -> grudges(server.overworld());
                    case "effects" -> effects(server.overworld());
                    case "effects-reactions" -> effectReactions(server.overworld());
                    case "tuning" -> tuning(server.overworld());
                    case "attributes" -> attributes(server.overworld());
                    case "mount-clicks" -> AnimalGear.clicks(server.overworld());
                    case "animal-gear" -> AnimalGear.run(server.overworld());
                    case "worn" -> worn(server.overworld());
                    case "armour-timing" -> armourTiming(server.overworld());
                    case "item-edges" -> itemEdges(server.overworld());
                    case "damage" -> damage(server.overworld());
                    case "falls", "falls-pack" -> falls(server.overworld());
                    case "bee-spawns" -> nestSpawns(server.overworld());
                    case "wither-fight" -> {
                        if (args.length > 1 && args[1].equals("outcomes")) WitherProbe.outcomes(server.overworld());
                        else WitherProbe.record(server.overworld());
                    }
                    case "wither" -> wither(server.overworld());
                    case "copper" -> copper(server.overworld());
                    case "copper-reach" -> copperReach(server.overworld());
                    case "walk-edges" -> walkEdges(server.overworld());
                    case "walk-surfaces" -> walkSurfaces(server.overworld());
                    case "stroll-waits" -> strollWaits(server.overworld());
                    case "melee-waits" -> meleeWaits(server.overworld());
                    case "idle-walks" -> idleWalks(server.overworld(), args);
                    case "farm-animals" -> farmAnimals(server.overworld());
                    case "farm-spawns" -> farmSpawns(server.overworld());
                    case "bees" -> bees(server.overworld());
                    case "hearts" -> hearts(server.overworld());
                    case "special", "phantoms" -> special(server.overworld(), args[0].equals("phantoms"));
                    case "bee-farms" -> beeFarms(server.overworld());
                    case "first-bees" -> firstBees(server.overworld());
                    case "bee-stings" -> beeStings(server.overworld());
                    case "bee-routes" -> beeRoutes(server.overworld());
                    case "wolf-hunts" -> wolfHunts(server.overworld());
                    case "flat" -> flat(server.overworld(), args);
                    case "normal" -> normal(server.overworld(), args);
                    case "survey" -> survey(server.overworld(), args);
                    case "placements" -> placements(args);
                    case "rules" -> {
                        var level = netherRules ? server.getLevel(Level.NETHER) : server.overworld();
                        rules(level);
                        if (netherRules) netherSpawnGroups(level);
                    }
                    case "rabbits" -> rabbits(server.overworld());
                    case "rabbit-gardens" -> gardens(server.overworld(), args);
                    case "rabbit-spawns" -> groups(server.overworld(), EntityTypes.RABBIT,
                        List.of(Blocks.SAND, Blocks.GRASS_BLOCK, Blocks.SNOW_BLOCK, Blocks.STONE),
                        tag -> "" + tag.getIntOr("RabbitType", -1));
                    case "wildlife-spawns" -> wildlifeSpawns(server.overworld());
                    case "bat-spawns" -> batSpawns(server.overworld());
                    case "bats" -> bats(server.overworld());
                    case "bat-flight" -> batFlight(server.overworld());
                    case "bat-night3" -> batNight3(server.overworld());
                    case "bat-floor" -> batFloor(server.overworld());
                    case "bat-dark" -> batDark(server.overworld());
                    case "slimes" -> slimes(server.overworld());
                    case "natural" -> natural(server.overworld(), args);
                    case "suffocation" -> suffocation(server.overworld());
                    case "peaceful" -> peaceful(server.overworld());
                    case "nether-mobs" -> netherMobs(server.overworld());
                    case "ghast" -> ghast(server.overworld());
                    case "strider" -> strider(server.getLevel(Level.NETHER));
                    case "path" -> pathRecompute(server.overworld());
                    case "impacts", "throw-spawns" -> impacts(server.overworld(), args[0].equals("throw-spawns"));
                    case "potions" -> potions(server.overworld());
                    case "variant-spawns" -> variantSpawns(server.overworld());
                    case "companion-spawns" -> companionSpawns(server.overworld());
                    case "companions" -> companions(server.overworld());
                    case "catPlots" -> catPlots(server.overworld());
                    case "skelFamily" -> skelFamily(server.overworld());
                    case "tamePack" -> tamePack(server.overworld());
                    case "companionBehaviour" -> companionBehaviour(server.overworld());
                    case "companionDetails" -> companionDetails(server.overworld());
                    case "reinforcements" -> reinforcements(server.overworld());
                    case "zombie-variants" -> zombieVariants(server.overworld());
                    case "swimming" -> swimming(server.overworld());
                    case "variant-groups" -> variantGroups(server.overworld());
                    case "vindicator" -> vindicator(server.overworld());
                    case "illagers" -> illagers(server.overworld());
                    case "siege" -> SiegeProbe.run(server.overworld(), args);
                    case "patrols" -> patrols(server.overworld());
                    case "stray-conversion" -> strayConversion(server.overworld());
                    case "zombie-doors" -> zombieDoors(server.overworld());
                    case "mob-pickup" -> mobPickup(server.overworld());
                    case "creeper-drops" -> creeperDrops(server.overworld());
                    case "frostbite" -> frostbite(server.overworld());
                    case "winter-data" -> winterData(server.overworld());
                    case "winter-review" -> winterReview(server.overworld());
                    case "village-work" -> villageWork(server.overworld());
                    case "trade-progress" -> tradeProgress(server.overworld());
                    case "trader-spawns" -> traderSpawns(server.overworld());
                    case "village-mobs" -> villageMobs(server.overworld());
                    case "village" -> village(server.overworld());
                    case "trades", "trade-rebalance", "trade-maps", "trade-normal", "trade-repeat" -> trades(server.overworld(), mapsEnabled);
                    case "villager-restock" -> villagerRestock(server.overworld());
                    default -> WildlifeProbe.run(server.overworld(), args[0]);
                }
            }
            server.close();
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static boolean mapsEnabled, repeatMaps, rebalance;
    /** Moves a ridden mob on the server, as the rider's client would. */
    static boolean steered;

    static boolean biomeHasWrecks() {
        var biome = System.getenv("MOB_PROBE_BIOME");
        return biome != null && biome.endsWith("ocean");
    }

    static GameTestServer probeServer(LevelStorageSource.LevelStorageAccess storage, PackRepository packs, long seed, boolean flat) throws Exception {
        var configData = WorldDataConfiguration.DEFAULT;
        if (rebalance) configData = new WorldDataConfiguration(
            new net.minecraft.world.level.DataPackConfig(List.of("vanilla", "trade_rebalance"), List.of()),
            configData.enabledFeatures());
        var packConfig = new WorldLoader.PackConfig(packs, configData, false, true);
        var config = new WorldLoader.InitConfig(packConfig, Commands.CommandSelection.DEDICATED, PermissionSet.ALL_PERMISSIONS);
        var stem = Util.blockUntilDone(executor -> WorldLoader.load(config, context -> {
            var dimensions = flat
                ? context.datapackWorldRegistries().lookupOrThrow(Registries.WORLD_PRESET)
                    .getOrThrow(WorldPresets.FLAT).value().createWorldDimensions()
                : WorldPresets.createNormalWorldDimensions(context.datapackWorldRegistries());
            var biome = System.getenv("MOB_PROBE_BIOME");
            if (flat && biome != null) {
                var registries = context.datapackWorldRegistries();
                var holder = registries.lookupOrThrow(Registries.BIOME)
                    .getOrThrow(ResourceKey.create(Registries.BIOME, Identifier.parse(biome)));
                var settings = ((FlatLevelSource) dimensions.overworld()).settings();
                // An ocean keeps the structures a dolphin leads to.
                var wrecks = registries.lookupOrThrow(Registries.STRUCTURE_SET);
                Optional<net.minecraft.core.HolderSet<net.minecraft.world.level.levelgen.structure.StructureSet>> structures =
                    biome.endsWith("ocean") ? Optional.of(net.minecraft.core.HolderSet.direct(
                        wrecks.getOrThrow(net.minecraft.world.level.levelgen.structure.BuiltinStructureSets.SHIPWRECKS),
                        wrecks.getOrThrow(net.minecraft.world.level.levelgen.structure.BuiltinStructureSets.OCEAN_RUINS))) : Optional.empty();
                var generator = new FlatLevelSource(settings.withBiomeAndLayers(
                    settings.getLayersInfo(), structures, holder));
                dimensions = dimensions.replaceOverworldGenerator(registries, generator);
            }
            var baked = dimensions.bake(context.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM));
            var difficulty = new LevelSettings.DifficultySettings(Difficulty.NORMAL, false, false);
            var settings = new LevelSettings("Mob Probe", GameType.SURVIVAL, difficulty, false, context.dataConfiguration());
            var data = new PrimaryLevelData(settings, baked.specialWorldProperty(), com.mojang.serialization.Lifecycle.stable());
            // Skip spawn preparation so every requested chunk is still a protochunk.
            data.setInitialized(true);
            var options = new WorldOptions(seed, mapsEnabled || biomeHasWrecks(), false);
            var generation = new WorldGenSettings(options, dimensions);
            return new WorldLoader.DataLoadOutput<>(new WorldDataAndGenSettings(data, generation), baked.dimensionsRegistryAccess());
        }, WorldStem::new, Util.backgroundExecutor(), executor)).get();
        var constructor = GameTestServer.class.getDeclaredConstructor(Thread.class, LevelStorageSource.LevelStorageAccess.class,
            PackRepository.class, WorldStem.class, Optional.class, boolean.class, int.class);
        constructor.setAccessible(true);
        var server = constructor.newInstance(Thread.currentThread(), storage, packs, stem, Optional.empty(), false, 1);
        server.setPlayerList(new PlayerList(server, server.registries(),
            new PlayerDataStorage(storage, DataFixers.getDataFixer()), server.notificationManager()) {});
        return server;
    }

    static ServerPlayer anchor(ServerLevel world, int index, double x, double y, double z, boolean spectator) {
        var profile = new GameProfile(new UUID(0, index + 1), "Anchor" + index);
        var server = world.getServer();
        var player = new ServerPlayer(server, world, profile, ClientInformation.createDefault()) {
            @Override public void tick() {}
            @Override public void doTick() {}
        };
        player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND),
            player, CommonListenerCookie.createInitial(profile, false)) {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet) {}
        };
        player.setPos(x, y, z);
        player.setGameMode(spectator ? GameType.SPECTATOR : GameType.CREATIVE);
        world.addNewPlayer(player);
        return player;
    }

    static <T extends Mob> T placeMob(ServerLevel world, T mob, double x, double y, double z) {
        world.getChunk((int) x >> 4, (int) z >> 4);
        mob.setPos(x, y, z);
        mob.setNoGravity(true);
        if (!world.addFreshEntity(mob)) throw new IllegalStateException("Could not add " + mob);
        return mob;
    }

    // One connection per player. Preserve packet order within each stream.
    static class CombatClient extends Connection {
        final List<String> events = new ArrayList<>();

        boolean preciseMotion;
        ClientboundPlayerPositionPacket correction;
        String deathKey = "-";
        CombatClient() { super(PacketFlow.SERVERBOUND); }
        @Override public <T extends net.minecraft.network.PacketListener> void setupInboundProtocol(
            net.minecraft.network.ProtocolInfo<T> protocol, T listener) {}
        @Override public boolean isConnected() { return true; }
        @Override public void flushChannel() {}
        @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                io.netty.channel.ChannelFutureListener listener, boolean flush) {
            switch (packet) {
                case ClientboundPlayerPositionPacket p -> correction = p;
                case ClientboundBundlePacket bundle -> bundle.subPackets().forEach(this::send);
                case net.minecraft.network.protocol.game.ClientboundLevelEventPacket e -> {
                    if (e.getType() == 2013) events.add("impact:" + e.getPos().asLong() + ":" + e.getData());
                }
                case ClientboundSoundPacket p -> events.add(p.getSound().value().location().getPath());
                case ClientboundSetEntityMotionPacket p -> events.add("motion:" + (preciseMotion ? exact(p.movement()) : vector(p.movement())));
                case ClientboundAddEntityMotionPacket p -> events.add("push:" + p.impulse().x + "," + p.impulse().y + "," + p.impulse().z);
                case ClientboundExplodePacket p -> events.add("blast:" + vector(p.center()) + ":" + p.radius() + ":" +
                    BuiltInRegistries.PARTICLE_TYPE.getKey(p.explosionParticle().orElseThrow().getType()).getPath() +
                    ":" + p.explosionSound().orElseThrow().value().location().getPath());
                case ClientboundCooldownPacket p -> events.add("cooldown:" + p.cooldownGroup() + ":" + p.duration());
                case ClientboundHurtAnimationPacket p -> events.add("hurt:" + p.yaw());
                case ClientboundDamageEventPacket p -> events.add("damage:" + p.sourceType().value().msgId());
                case ClientboundEntityEventPacket p -> events.add("event:" + p.getEventId());
                case ClientboundSetHealthPacket p -> events.add("hp:" + p.getHealth());
                case ClientboundAnimatePacket p -> events.add("animate:" + p.getAction());
                case ClientboundLevelParticlesPacket p -> events.add("particles:" + BuiltInRegistries.PARTICLE_TYPE.getKey(p.particle().getType()).getPath() + ":" + p.count());
                case ClientboundSetEquipmentPacket p -> events.add("equip");
                case ClientboundContainerSetSlotPacket p -> events.add("slot:" + p.getSlot());
                case ClientboundPlayerCombatKillPacket p -> {
                    deathKey = p.message().getContents() instanceof net.minecraft.network.chat.contents.TranslatableContents t
                        ? t.getKey() : "empty";
                    events.add("death:" + p.message().getString().replace(' ', '_'));
                }
                default -> {}
            }
        }

        ServerPlayer join(ServerLevel level, String name) {
            return join(level, new GameProfile(UUID.randomUUID(), name));
        }

        ServerPlayer join(ServerLevel level, GameProfile profile) {
            var server = level.getServer();
            var player = new ServerPlayer(server, level, profile, ClientInformation.createDefault()) {
                @Override public boolean isClientAuthoritative() { return !steered; }
            };
            server.getPlayerList().placeNewPlayer(this, player, CommonListenerCookie.createInitial(profile, false));
            player.setGameMode(GameType.SURVIVAL);
            player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
            return player;
        }

        String drain() {
            String result = events.isEmpty() ? "-" : String.join("/", events);
            events.clear();
            return result;
        }
    }

    static String vector(Vec3 v) {
        return String.format(java.util.Locale.ROOT, "%.5f,%.5f,%.5f", v.x, v.y, v.z);
    }

    // Include the stack patches so the replay uses the same names, enchantments
    // and blocking rules as the server, even on items that normally cannot block.
    static String stackBytes(ServerLevel world, ItemStack stack) {
        var buffer = new RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), world.registryAccess());
        try {
            ItemStack.OPTIONAL_STREAM_CODEC.encode(buffer, stack);
            return io.netty.buffer.ByteBufUtil.hexDump(buffer);
        } finally {
            buffer.release();
        }
    }

    static void projectiles(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var client = new CombatClient();
        var plains = world.registryAccess().lookupOrThrow(Registries.BIOME)
            .getOrThrow(net.minecraft.world.level.biome.Biomes.PLAINS);
        world.getChunk(0, 0).fillBiomes((x, y, z) -> plains);
        var player = client.join(world, "Shooter");
        player.setNoGravity(true);
        var enchantments = world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT);
        var area = new net.minecraft.world.phys.AABB(0, 90, 0, 16, 110, 16);
        var hand = InteractionHand.MAIN_HAND;
        player.setPos(8.5, 100, 4.5);
        for (int level = 0; level <= 3; level++) {
            var bow = new ItemStack(Items.CROSSBOW);
            bow.enchant(enchantments.getOrThrow(Enchantments.MULTISHOT), 1);
            if (level > 0) bow.enchant(enchantments.getOrThrow(Enchantments.QUICK_CHARGE), level);
            player.setItemInHand(hand, bow);
            player.setItemInHand(InteractionHand.OFF_HAND, new ItemStack(Items.ARROW));
            player.gameMode.useItem(player, world, bow, hand);
            client.drain();
            for (int tick = 1; tick <= 26; tick++) {
                player.doTick();
                for (var event : client.events) if (event.startsWith("item.crossbow")) {
                    dump.printf("sound %d %d %s%n", level, tick, event);
                }
                client.drain();
            }
            player.releaseUsingItem();
            var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
            player.saveWithoutId(output);
            if (level == 0) {
                dump.println("loaded " + output.buildResult().getList("Inventory"));
                dump.println("wire " + stackBytes(world, bow));
            }
        }
        for (String test : List.of("spectral", "plain", "impaling", "aquatic", "spin", "spinFull", "spinRain", "rain", "thunder", "rodSide", "rodTop", "roof")) {
            boolean spin = test.startsWith("spin");
            boolean rod = test.startsWith("rod");
            boolean storm = rod || test.equals("thunder") || test.equals("roof");
            boolean spectral = test.equals("spectral");
            player.getInventory().clearContent();
            player.setPos(8.5, 100, 4.5);
            player.setXRot(0);
            player.setYRot(0);
            player.setDeltaMovement(Vec3.ZERO);
            world.setRainLevel(storm || test.equals("rain") || test.equals("spinRain") ? 1 : 0);
            world.setThunderLevel(storm ? 1 : 0);
            world.setBlockAndUpdate(player.blockPosition(), (spin && !test.equals("spinRain") ? Blocks.WATER : Blocks.AIR).defaultBlockState());
            if (test.equals("spinRain") && !world.isRainingAt(player.blockPosition()))
                throw new IllegalStateException("No rain over the player");
            if (test.equals("roof")) {
                for (int x = 6; x <= 10; x++) for (int z = 4; z <= 8; z++)
                    world.setBlockAndUpdate(new BlockPos(x, 106, z), Blocks.STONE.defaultBlockState());
                awaitRoofLight(world);
            }
            player.doTick();
            player.setDeltaMovement(Vec3.ZERO);
            var weapon = new ItemStack(spectral ? Items.BOW : Items.TRIDENT);
            if (spectral) player.setItemInHand(InteractionHand.OFF_HAND, new ItemStack(Items.SPECTRAL_ARROW));
            if (spin) weapon.enchant(enchantments.getOrThrow(Enchantments.RIPTIDE), 2);
            if (storm || test.equals("rain")) weapon.enchant(enchantments.getOrThrow(Enchantments.CHANNELING), 1);
            if (test.equals("impaling") || test.equals("aquatic")) weapon.enchant(enchantments.getOrThrow(Enchantments.IMPALING), 3);
            player.setItemInHand(hand, weapon);
            player.gameMode.useItem(player, world, weapon, hand);
            for (int t = 0; t < (test.equals("spinFull") ? 30 : 10); t++) player.doTick();
            player.setOnGround(false);
            client.drain();
            player.releaseUsingItem();
            var shot = world.getEntities(player, area).stream().findFirst().orElse(null);
            if (rod) {
                boolean side = test.equals("rodSide");
                var pos = side ? new BlockPos(8, 101, 13) : new BlockPos(8, 95, 9);
                var block = BuiltInRegistries.BLOCK.getValue(net.minecraft.resources.Identifier.withDefaultNamespace("lightning_rod"));
                world.setBlockAndUpdate(pos, block.defaultBlockState());
                shot.setPos(8.5, side ? 101.3 : 99.5, side ? 6.5 : 9.5);
                shot.setDeltaMovement(0, side ? 0 : -2.5, side ? 2.5 : 0);
                for (int t = 0; t < (side ? 3 : 2); t++) world.tickNonPassenger(shot);
                var bolt = world.getEntities(player, area).stream()
                    .filter(e -> e.getType() == EntityTypes.LIGHTNING_BOLT).findFirst().orElseThrow();
                world.tickNonPassenger(bolt);
                dump.printf("rod %s %s %s%n", test, vector(bolt.position()),
                    world.getBlockState(pos).getValue(net.minecraft.world.level.block.state.properties.BlockStateProperties.POWERED));
                world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
                world.getEntities(player, area).forEach(Entity::discard);
                continue;
            }
            Mob mob = test.equals("aquatic") ? EntityTypes.SQUID.create(world, EntitySpawnReason.COMMAND)
                : EntityTypes.COW.create(world, EntitySpawnReason.COMMAND);
            mob.getAttribute(Attributes.MAX_HEALTH).setBaseValue(100);
            mob.setHealth(100);
            if (test.equals("thunder")) placeMob(world, mob, 8.8, 101.4, 6.7);
            else placeMob(world, mob, 8.5, spin ? 100 : 101, spin ? 4.8 : 6.5);
            if (spin) {
                player.doTick();
            } else {
                shot.setDeltaMovement(0, 0, 2.5);
                world.tickNonPassenger(shot);
            }
            var effect = mob.getEffect(MobEffects.GLOWING);
            var bolts = world.getEntities(player, area).stream().filter(e -> e.getType() == EntityTypes.LIGHTNING_BOLT).toList();
            dump.printf("hit %s %s %d %d %d %s %s%n", test, 100 - mob.getHealth(),
                effect == null ? 0 : effect.getDuration(), bolts.size(), weapon.getDamageValue(),
                vector(shot == null ? player.getDeltaMovement() : shot.getDeltaMovement()), client.drain());
            for (var bolt : bolts) dump.printf("bolt %s %s%n", test, vector(bolt.position()));
            world.getEntities(player, area).forEach(Entity::discard);
        }
        var server = world.getServer();
        for (int stars : new int[] {0, 1, 3, 7}) {
            var effects = java.util.Collections.nCopies(stars, "{shape:'star',colors:[16711680]}");
            var data = "{ShotAtAngle:1b,LifeTime:0,FireworksItem:{id:'minecraft:firework_rocket',count:1,"
                + "components:{'minecraft:fireworks':{flight_duration:1b,explosions:" + effects + "}}}}";
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "summon firework_rocket 8.5 101 9.5 " + data);
            var rocket = world.getEntities(player, area).getFirst();
            var cows = new ArrayList<Mob>();
            for (double distance : new double[] {0, 1, 3, 5}) {
                var cow = placeMob(world, EntityTypes.COW.create(world, EntitySpawnReason.COMMAND), 8.5 + distance, 101, 9.5);
                cow.getAttribute(Attributes.MAX_HEALTH).setBaseValue(100);
                cow.setHealth(100);
                cows.add(cow);
            }
            rocket.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(rocket);
            for (var cow : cows) {
                dump.printf("burst %d %s %s%n", stars, cow.getX() - 8.5, 100 - cow.getHealth());
                cow.discard();
            }
            rocket.discard();
        }
        var other = new CombatClient().join(world, "Target");
        world.getGameRules().set(GameRules.PVP, false, server);
        world.setBlockAndUpdate(new BlockPos(8, 100, 4), Blocks.WATER.defaultBlockState());
        for (String test : List.of("protected", "pending", "pendingHit")) {
            player.setPos(8.5, 100, 4.5);
            player.setDeltaMovement(Vec3.ZERO);
            other.setPos(8.5, 100, 12.5);
            player.doTick();
            var weapon = new ItemStack(Items.TRIDENT);
            weapon.enchant(enchantments.getOrThrow(Enchantments.RIPTIDE), 2);
            player.setItemInHand(hand, weapon);
            player.gameMode.useItem(player, world, weapon, hand);
            for (int t = 0; t < 10; t++) player.doTick();
            player.setOnGround(false);
            player.releaseUsingItem();
            if (!player.isAutoSpinAttack()) throw new IllegalStateException("No spin");
            if (test.equals("protected")) other.setPos(8.5, 100, 4.8);
            else server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "tp Shooter 8.5 100 4.5");
            var cow = test.equals("pendingHit")
                ? placeMob(world, EntityTypes.COW.create(world, EntitySpawnReason.COMMAND), 8.5, 100, 4.8) : null;
            player.doTick();
            dump.printf("spinEnd %s %s %s %s%n", test, player.isAutoSpinAttack(),
                vector(player.getDeltaMovement()), cow == null ? other.getHealth() : cow.getHealth());
            if (cow != null) cow.discard();
            for (int t = 0; t < 20; t++) player.doTick();
        }
        server.getPlayerList().remove(other);
        world.getServer().getPlayerList().remove(player);
    }

    static float exhaustion(ServerPlayer player) {
        var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, player.registryAccess());
        player.getFoodData().addAdditionalSaveData(output);
        return output.buildResult().getFloatOr("foodExhaustionLevel", 0);
    }

    static void effects(ServerLevel world) throws Exception {
        forceArea(world, 0);
        world.getServer().setDifficulty(Difficulty.NORMAL, true);
        var client = new CombatClient() {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                    io.netty.channel.ChannelFutureListener listener, boolean flush) {
                if (packet instanceof net.minecraft.network.protocol.game.ClientboundUpdateMobEffectPacket p)
                    dump.printf("update %s %d %d%n", p.getEffect().unwrapKey().orElseThrow().identifier(),
                        p.getEffectAmplifier(), p.getEffectDurationTicks());
                if (packet instanceof net.minecraft.network.protocol.game.ClientboundRemoveMobEffectPacket p)
                    dump.println("remove " + p.effect().unwrapKey().orElseThrow().identifier());
            }
        };
        var player = client.join(world, "Effects");
        player.setPos(5, 100, 5);
        var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8, 100, 8);
        var water = new BlockPos(5, 101, 5);
        world.setBlockAndUpdate(water, Blocks.WATER.defaultBlockState());
        player.doTick();
        for (var entry : BuiltInRegistries.MOB_EFFECT.listElements().toList()) {
            var name = entry.unwrapKey().orElseThrow().identifier();
            entry.value().createModifiers(0, (key, mod) -> dump.printf("modifier %s %s %s %s %d %s%n",
                name, key.unwrapKey().orElseThrow().identifier(), mod.id(), mod.amount(), mod.operation().ordinal(), key.value().isClientSyncable()));
            for (var target : List.<net.minecraft.world.entity.LivingEntity>of(player, pig)) {
                boolean ok = target.addEffect(new MobEffectInstance(entry, 200, 1));
                dump.printf("apply %s %s %s %s %s %s%n", name, target == player, ok, target.getMaxHealth(),
                    target.getAbsorptionAmount(), target.getAttributeValue(Attributes.MOVEMENT_SPEED));
                if (target == player && List.of(MobEffects.WATER_BREATHING, MobEffects.CONDUIT_POWER,
                        MobEffects.BREATH_OF_THE_NAUTILUS, MobEffects.DOLPHINS_GRACE).contains(entry)) {
                    player.setAirSupply(120);
                    player.doTick();
                    dump.printf("air %s %d%n", name, player.getAirSupply());
                }
                target.removeAllEffects();
                dump.printf("reset %s %s %s %s %s%n", name, target == player, target.getMaxHealth(),
                    target.getAbsorptionAmount(), target.getAttributeValue(Attributes.MOVEMENT_SPEED));
            }
        }
        world.setBlockAndUpdate(water, Blocks.AIR.defaultBlockState());
        player.setPos(5, 100, 5);
        player.doTick();
        for (var effect : List.of(MobEffects.HASTE, MobEffects.MINING_FATIGUE, MobEffects.CONDUIT_POWER,
                MobEffects.LUCK, MobEffects.UNLUCK, MobEffects.INVISIBILITY)) {
            player.addEffect(new MobEffectInstance(effect, 100, 1));
            player.doTick();
            player.tick();
            dump.printf("other %s %s %s %s%n", effect.unwrapKey().orElseThrow().identifier(),
                player.getLuck(), player.getDestroySpeed(Blocks.STONE.defaultBlockState()), player.getVisibilityPercent(world, pig));
            player.removeAllEffects();
        }
        var zombie = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
        var server = world.getServer();
        var source = server.createCommandSourceStack().withLevel(world).withEntity(player).withSuppressedOutput();
        for (String item : List.of("piglin_head", "wither_skeleton_skull", "zombie_head", "skeleton_skull",
                "creeper_head", "zombie_head[!mob_visibility]",
                "zombie_head[!equippable]",
                "stick[equippable={slot:head},mob_visibility={targeting_entity_types:'minecraft:zombie',visibility:0.25f}]",
                "iron_boots[mob_visibility={targeting_entity_types:'minecraft:zombie',visibility:0.25f}]",
                "stick[mob_visibility={targeting_entity_types:'minecraft:zombie',visibility:0.25f}]",
                "iron_helmet[mob_visibility={targeting_entity_types:['zombie'],visibility:0.25f}]",
                "iron_helmet[mob_visibility={targeting_entity_types:['piglin','creeper'],visibility:0.75f}]",
                "iron_helmet[mob_visibility={targeting_entity_types:'#skeletons',visibility:0.25f}]",
                "iron_helmet[mob_visibility={targeting_entity_types:'minecraft:zombie',visibility:0.25f}]",
                "iron_helmet[mob_visibility={targeting_entity_types:'#minecraft:skeletons',visibility:0.75f}]")) {
            server.getCommands().performPrefixedCommand(source, "item replace entity @s armor.head with " + item);
            var worn = player.getItemBySlot(EquipmentSlot.HEAD);
            if (!BuiltInRegistries.ITEM.getKey(worn.getItem()).getPath().equals(item.split("\\[")[0]))
                throw new AssertionError("Could not equip " + item + ": " + worn);
            for (var type : List.of(EntityTypes.PIGLIN, EntityTypes.PIGLIN_BRUTE, EntityTypes.WITHER_SKELETON,
                    EntityTypes.ZOMBIE, EntityTypes.HUSK, EntityTypes.CREEPER, EntityTypes.SKELETON)) {
                var observer = type.create(world, EntitySpawnReason.COMMAND);
                dump.printf("head %s %s %s%n", item, BuiltInRegistries.ENTITY_TYPE.getKey(type),
                    player.getVisibilityPercent(world, observer));
            }
        }
        server.getCommands().performPrefixedCommand(source, "item replace entity @s armor.head with zombie_head");
        for (String slot : List.of("armor.feet", "weapon.mainhand", "weapon.offhand")) {
            var stack = slot.equals("armor.feet") ? "iron_boots" : "stick";
            var patch = "[mob_visibility={targeting_entity_types:'minecraft:zombie',visibility:0.25f}]";
            server.getCommands().performPrefixedCommand(source, "item replace entity @s " + slot + " with " + stack + patch);
            dump.printf("layer %s %s %s%n", slot, stack + patch, player.getVisibilityPercent(world, zombie));
            server.getCommands().performPrefixedCommand(source, "item replace entity @s " + slot + " with air");
        }
        player.setItemSlot(EquipmentSlot.HEAD, ItemStack.EMPTY);
        var targeting = net.minecraft.world.entity.ai.targeting.TargetingConditions.forCombat().range(16).ignoreLineOfSight();
        for (boolean hidden : List.of(false, true)) {
            if (hidden) player.addEffect(new MobEffectInstance(MobEffects.INVISIBILITY, 100));
            world.tick(() -> true);
            for (int tick = 0; tick < 4; tick++) {
                player.tick();
                player.doTick();
            }
            for (int distance : List.of(1, 2, 3, 12, 17)) {
                zombie.setPos(player.getX() + distance, player.getY(), player.getZ());
                dump.printf("target %s %d %s %s %s%n", hidden, distance, targeting.test(world, zombie, player),
                    player.isInvisible(), player.getVisibilityPercent(world, zombie));
            }
        }
        player.removeAllEffects();
        player.addEffect(new MobEffectInstance(MobEffects.HEALTH_BOOST, 40));
        player.addEffect(new MobEffectInstance(MobEffects.HEALTH_BOOST, 60));
        player.addEffect(new MobEffectInstance(MobEffects.HEALTH_BOOST, 2, 2));
        player.addEffect(new MobEffectInstance(MobEffects.HEALTH_BOOST, 10, 1));
        player.setHealth(32);
        var out = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
        player.saveWithoutId(out);
        player.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), out.buildResult()));
        for (int i = 0; i <= 10; i++) {
            dump.printf("clock %d %s %s%n", i, player.getHealth(), player.getMaxHealth());
            player.doTick();
        }
        new ItemStack(Items.MILK_BUCKET).finishUsingItem(world, player);
        dump.printf("milk %s %s%n", player.getHealth(), player.getMaxHealth());
        for (int amplifier : List.of(0, 0, 1)) {
            boolean changed = pig.addEffect(new MobEffectInstance(MobEffects.ABSORPTION, 100 + pig.tickCount, amplifier));
            dump.printf("shield %d %s %s%n", amplifier, changed, pig.getAbsorptionAmount());
            pig.setAbsorptionAmount(1);
            world.tickNonPassenger(pig);
        }
        pig.removeAllEffects();
        for (var effect : List.of(MobEffects.DOLPHINS_GRACE, MobEffects.WEAVING)) {
            for (boolean enabled : List.of(false, true)) {
                var medium = effect == MobEffects.WEAVING ? Blocks.COBWEB : Blocks.WATER;
                var at = new BlockPos(12, 100, 12);
                world.setBlockAndUpdate(at, medium.defaultBlockState());
                var mover = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 12.5, 100, 12.5);
                if (enabled) mover.addEffect(new MobEffectInstance(effect, 100));
                world.tickNonPassenger(mover);
                mover.setDeltaMovement(0.1, 0.1, 0);
                world.tickNonPassenger(mover);
                dump.printf("travel %s %s %s %s %s %s%n", effect.unwrapKey().orElseThrow().identifier(), enabled,
                    mover.getX(), mover.getY(), mover.getDeltaMovement().x, mover.getDeltaMovement().y);
                mover.discard();
                world.setBlockAndUpdate(at, Blocks.AIR.defaultBlockState());
            }
        }
        for (var type : List.of(EntityTypes.SLIME, EntityTypes.SILVERFISH, EntityTypes.PIG)) {
            var mob = type.create(world, EntitySpawnReason.COMMAND);
            dump.printf("immune %s %s %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(type),
                mob.addEffect(new MobEffectInstance(MobEffects.OOZING, 100)),
                mob.addEffect(new MobEffectInstance(MobEffects.INFESTED, 100)));
        }
        var area = new net.minecraft.world.phys.AABB(3, 96, 3, 14, 105, 14);
        pig.discard();
        for (var effect : List.of(MobEffects.SPEED, MobEffects.OOZING, MobEffects.WEAVING, MobEffects.INFESTED)) {
            for (int seed = 0; seed < (effect == MobEffects.INFESTED ? 128 : 16); seed++) {
                for (var pos : BlockPos.betweenClosed(4, 99, 4, 12, 101, 12))
                    world.setBlockAndUpdate(pos, (pos.getY() == 99 ? Blocks.STONE : Blocks.AIR).defaultBlockState());
                var victim = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, 100, 8.5);
                victim.addEffect(new MobEffectInstance(effect, 100));
                victim.getRandom().setSeed(seed * 1000);
                world.getRandom().setSeed(seed * 1000);
                victim.hurtServer(world, world.damageSources().generic(), effect == MobEffects.INFESTED ? 1 : 50);
                int immediate = world.getEntitiesOfClass(Mob.class, area).size() - 1;
                for (int i = 0; i < 20 && !victim.isAlive(); i++) world.tickNonPassenger(victim);
                victim.discard();
                var children = world.getEntitiesOfClass(Mob.class, area);
                dump.printf("reaction %s %d %d %d", effect.unwrapKey().orElseThrow().identifier(), seed, immediate, children.size());
                for (var child : children) {
                    dump.printf(" %s:%s:%s", BuiltInRegistries.ENTITY_TYPE.getKey(child.getType()), child.getMaxHealth(), child.getY());
                    if (effect == MobEffects.INFESTED) dump.printf(":%s", child.getDeltaMovement());
                    child.discard();
                }
                for (var pos : BlockPos.betweenClosed(4, 100, 4, 12, 101, 12))
                    if (world.getBlockState(pos).is(Blocks.COBWEB)) dump.printf(" web:%d:%d", pos.getX(), pos.getZ());
                dump.println();
            }
        }
        for (int limit : List.of(0, 1, 2)) {
            world.getGameRules().set(GameRules.MAX_ENTITY_CRAMMING, limit, world.getServer());
            world.getGameRules().set(GameRules.MOB_GRIEFING, false, world.getServer());
            var victim = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, 100, 8.5);
            victim.addEffect(new MobEffectInstance(MobEffects.OOZING, 100));
            victim.addEffect(new MobEffectInstance(MobEffects.WEAVING, 100));
            victim.hurtServer(world, world.damageSources().generic(), 50);
            for (int tick = 0; tick < 20; tick++) world.tickNonPassenger(victim);
            var children = world.getEntitiesOfClass(Mob.class, area);
            int webs = 0;
            for (var pos : BlockPos.betweenClosed(4, 100, 4, 12, 101, 12))
                if (world.getBlockState(pos).is(Blocks.COBWEB)) webs++;
            dump.printf("limit %d %d %d%n", limit, children.size(), webs);
            children.forEach(Entity::discard);
        }
        world.getGameRules().set(GameRules.MAX_ENTITY_CRAMMING, 24, world.getServer());
        world.getGameRules().set(GameRules.MOB_GRIEFING, true, world.getServer());
        player.setPos(8.5, 100, 8.5);
        player.addEffect(new MobEffectInstance(MobEffects.OOZING, 100));
        player.addEffect(new MobEffectInstance(MobEffects.WEAVING, 100));
        player.addEffect(new MobEffectInstance(MobEffects.WIND_CHARGED, 100));
        player.hurtServer(world, world.damageSources().genericKill(), Float.MAX_VALUE);
        for (int tick = 0; tick <= 21; tick++) {
            if (tick == 0 || tick >= 19)
                dump.printf("death %d %d %d%n", tick, player.getActiveEffects().size(),
                    world.getEntitiesOfClass(Mob.class, area).size());
            player.tick();
            player.doTick();
        }
        world.getServer().getPlayerList().remove(player);
        componentLimits(world);
    }

    static void componentLimits(ServerLevel world) {
        var server = world.getServer();
        var player = new CombatClient().join(world, "Limits");
        player.setPos(5, 100, 5);
        var source = server.createCommandSourceStack().withLevel(world).withEntity(player).withSuppressedOutput();
        var targeting = net.minecraft.world.entity.ai.targeting.TargetingConditions.forCombat().range(16).ignoreLineOfSight();
        String patch = "[mob_visibility={targeting_entity_types:['zombie','shulker'],visibility:";
        for (String value : List.of("-1f", "0f", "1f", "1.5f", "10f", "10.000001f", "1000f",
                "NaNf", "Infinityf", "1e100d", "-1e100d")) {
            String item = "iron_helmet" + patch + value + "}]";
            player.setItemSlot(EquipmentSlot.HEAD, ItemStack.EMPTY);
            server.getCommands().performPrefixedCommand(source, "item replace entity @s armor.head with " + item);
            var stack = player.getItemBySlot(EquipmentSlot.HEAD);
            dump.printf("accept %s %b%n", item, !stack.isEmpty());
            if (value.equals("-1f")) {
                String boots = "iron_boots" + patch + value + "}]";
                server.getCommands().performPrefixedCommand(source, "item replace entity @s armor.feet with " + boots);
                dump.printf("accept %s %b%n", boots, !player.getItemBySlot(EquipmentSlot.FEET).isEmpty());
            }
            if (stack.isEmpty()) continue;
            if (value.equals("1f")) creativeVisibility(world, stack);
            for (var type : List.of(EntityTypes.ZOMBIE, EntityTypes.SHULKER)) {
                var observer = type.create(world, EntitySpawnReason.COMMAND);
                dump.printf("range %s %s", item, BuiltInRegistries.ENTITY_TYPE.getKey(type));
                for (int distance : List.of(1, 2, 3, 16, 17, 24, 25, 160, 161)) {
                    observer.setPos(5 + distance, 100, 5);
                    // A shulker snaps to the block centre.
                    player.setPos(observer.getX() - distance, observer.getY(), observer.getZ());
                    dump.printf(" %d:%s", distance, targeting.test(world, observer, player));
                }
                dump.println();
            }
        }
        server.getPlayerList().remove(player);
        instantActions(world);
    }

    static void creativeVisibility(ServerLevel world, ItemStack stack) {
        var codec = net.minecraft.network.protocol.game.ServerboundSetCreativeModeSlotPacket.STREAM_CODEC;
        for (float scale : new float[]{-1, 0, 1, 1.5f, 10, Math.nextUp(10f), 1000,
                Float.NaN, Float.POSITIVE_INFINITY, Float.NEGATIVE_INFINITY}) {
            var buf = new RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), world.registryAccess());
            try {
                codec.encode(buf, new net.minecraft.network.protocol.game.ServerboundSetCreativeModeSlotPacket(5, stack));
                if (buf.getFloat(buf.writerIndex() - 4) != 1f) throw new AssertionError();
                buf.setFloat(buf.writerIndex() - 4, scale);
                String bytes = io.netty.buffer.ByteBufUtil.hexDump(buf, 2, buf.writerIndex() - 2);
                boolean ok = true;
                try {
                    codec.decode(buf);
                } catch (io.netty.handler.codec.DecoderException rejected) {
                    ok = false;
                }
                dump.printf("creative %s %b%n", bytes, ok);
            } finally {
                buf.release();
            }
        }
    }

    static void instantActions(ServerLevel world) {
        var server = world.getServer();
        var source = server.createCommandSourceStack().withLevel(world).withSuppressedOutput();
        for (boolean protect : List.of(false, true)) {
            for (String effect : List.of("instant_health", "instant_damage", "saturation")) {
                var doses = protect && effect.equals("instant_damage")
                    ? List.of("", ",duration:1", ",duration:1,amplifier:2") : List.of("", ",duration:1");
                for (String dose : doses) {
                    var subject = new CombatClient().join(world, "Instant");
                    subject.setPos(5, 100, 5);
                    subject.setHealth(10);
                    var food = subject.getFoodData();
                    food.setFoodLevel(10);
                    food.setSaturation(0);
                    var key = protect ? "death_protection={death_effects" : "consumable={on_consume_effects";
                    var item = "stick[" + key + ":[{type:'apply_effects',effects:[{id:'" + effect + "'" + dose + "}]}]}]";
                    server.getCommands().performPrefixedCommand(source.withEntity(subject), "item replace entity @s weapon.mainhand with " + item);
                    if (subject.getMainHandItem().isEmpty()) throw new AssertionError(item);
                    if (protect) subject.hurtServer(world, world.damageSources().generic(), 10);
                    else subject.getMainHandItem().finishUsingItem(world, subject);
                    dump.printf("instant %s %s", protect, item);
                    for (int tick = 0; tick <= 1; tick++) {
                        if (tick > 0) subject.doTick();
                        dump.printf(" %s %d %s %d", subject.getHealth(), food.getFoodLevel(), food.getSaturationLevel(), subject.getActiveEffects().size());
                    }
                    dump.println();
                    server.getPlayerList().remove(subject);
                }
            }
        }
    }

    static void effectReactions(ServerLevel world) throws Exception {
        forceArea(world, 0);
        world.getServer().setDifficulty(Difficulty.NORMAL, true);
        var area = new net.minecraft.world.phys.AABB(-4, 90, -4, 20, 110, 20);
        for (var pos : BlockPos.betweenClosed(0, 99, 0, 16, 99, 15)) world.setBlockAndUpdate(pos, Blocks.STONE.defaultBlockState());
        world.getGameRules().set(GameRules.MAX_ENTITY_CRAMMING, 2, world.getServer());
        // Neighbours: type, dx
        String[][] cases = {{"none","0"},{"slime","1.5"},{"magma","1.5"},{"slime","2.6"},{"slime","3.2"},{"slime","4.5"},{"slime","-2.9"}};
        for (var c : cases) {
            for (var e : world.getEntitiesOfClass(Mob.class, area)) e.discard();
            Mob neighbour = null;
            if (!c[0].equals("none")) {
                var type = c[0].equals("slime") ? EntityTypes.SLIME : EntityTypes.MAGMA_CUBE;
                neighbour = placeMob(world, type.create(world, EntitySpawnReason.COMMAND), 8.5 + Double.parseDouble(c[1]), 100, 8.5);
                neighbour.setNoAi(true);
                if (neighbour instanceof net.minecraft.world.entity.monster.cubemob.Slime sl) sl.setSize(1, true); else ((net.minecraft.world.entity.monster.cubemob.MagmaCube) neighbour).setSize(1, true);
            }
            var victim = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, 100, 8.5);
            victim.addEffect(new MobEffectInstance(MobEffects.OOZING, 100));
            victim.hurtServer(world, world.damageSources().generic(), 50);
            for (int i = 0; i < 20 && !victim.isRemoved(); i++) world.tickNonPassenger(victim);
            var out = new StringBuilder();
            int n = 0;
            for (var m : world.getEntitiesOfClass(Mob.class, area)) {
                if (m == neighbour) continue;
                n++;
                out.append(String.format(" %s@%.4f,%.4f,%.4f", BuiltInRegistries.ENTITY_TYPE.getKey(m.getType()).getPath(), m.getX(), m.getY(), m.getZ()));
            }
            dump.printf("cram %s %s %d%s%n", c[0], c[1], n, out);
        }
        world.getGameRules().set(GameRules.MAX_ENTITY_CRAMMING, 24, world.getServer());
        // Short doses across death.
        for (int duration : List.of(5, 15, 19, 20, 21, 25)) {
            for (var e : world.getEntitiesOfClass(Mob.class, area)) e.discard();
            var victim = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, 100, 8.5);
            victim.addEffect(new MobEffectInstance(MobEffects.OOZING, duration));
            victim.hurtServer(world, world.damageSources().generic(), 50);
            for (int i = 0; i < 25 && !victim.isRemoved(); i++) world.tickNonPassenger(victim);
            dump.printf("shortmob %d %d%n", duration, world.getEntitiesOfClass(Mob.class, area).size());
        }
        for (int duration : List.of(5, 15, 19, 20, 21, 25)) {
            for (var e : world.getEntitiesOfClass(Mob.class, area)) e.discard();
            var player = new CombatClient().join(world, "Dose" + duration);
            player.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);
            player.setPos(8.5, 100, 8.5);
            player.addEffect(new MobEffectInstance(MobEffects.OOZING, duration));
            player.hurtServer(world, world.damageSources().genericKill(), Float.MAX_VALUE);
            for (int tick = 0; tick <= 22; tick++) { player.tick(); player.doTick(); }
            dump.printf("shortplayer %d %d %d%n", duration, player.getActiveEffects().size(), world.getEntitiesOfClass(Mob.class, area).size());
            world.getServer().getPlayerList().remove(player);
        }
        // Infested silverfish motion.
        int found = 0;
        for (int seed = 0; seed < 400 && found < 4; seed++) {
            for (var e : world.getEntitiesOfClass(Mob.class, area)) e.discard();
            var victim = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, 100, 8.5);
            victim.addEffect(new MobEffectInstance(MobEffects.INFESTED, 100));
            victim.getRandom().setSeed(seed);
            world.getRandom().setSeed(seed);
            victim.hurtServer(world, world.damageSources().generic(), 1);
            for (var m : world.getEntitiesOfClass(Mob.class, area)) {
                if (m == victim) continue;
                found++;
                dump.printf("silverfish %d %.4f %.4f %.4f %s %.3f%n", seed, m.getX(), m.getY(), m.getZ(), m.getDeltaMovement(), m.getYRot());
            }
        }
        for (boolean pit : List.of(false, true)) {
            for (int seed = 0; seed < 6; seed++) {
                for (var pos : BlockPos.betweenClosed(4, 99, 4, 12, 102, 12)) {
                    boolean centre = pos.getX() == 8 && pos.getZ() == 8;
                    boolean solid = pos.getY() == 99 || pos.getY() == 100 && centre != pit;
                    world.setBlockAndUpdate(pos, (solid ? Blocks.STONE : Blocks.AIR).defaultBlockState());
                }
                var victim = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, pit ? 100 : 101, 8.5);
                victim.addEffect(new MobEffectInstance(MobEffects.WEAVING, 100));
                victim.getRandom().setSeed(seed);
                world.getRandom().setSeed(seed);
                victim.hurtServer(world, world.damageSources().generic(), 50);
                for (int i = 0; i < 20 && !victim.isRemoved(); i++) world.tickNonPassenger(victim);
                dump.printf("%s %d", pit ? "pit" : "ledge", seed);
                for (var pos : BlockPos.betweenClosed(4, 99, 4, 12, 102, 12))
                    if (world.getBlockState(pos).is(Blocks.COBWEB)) dump.printf(" %d,%d,%d", pos.getX(), pos.getY(), pos.getZ());
                dump.println();
            }
        }
    }

    // Record command creation before random spawn bonuses or equipment modifiers.
    /** One controlled move per measurement, with no random movement goals. */
    static void tuning(ServerLevel world) throws Exception {
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, world.getServer());
        forceArea(world, 0);
        pushFloor(world, false);
        var pig = pushSpawn(world, EntityTypes.PIG, 8.5, 100, 8.5, false, false, false, false, 1, 1);
        var goals = Mob.class.getDeclaredField("goalSelector");
        goals.setAccessible(true);
        var selector = (net.minecraft.world.entity.ai.goal.GoalSelector) goals.get(pig);
        var player = new CombatClient().join(world, "Alice");
        player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.CARROT));
        // Pigs have separate goals for food and for the steering item.
        var tempt = selector.getAvailableGoals().stream().map(g -> g.getGoal())
            .filter(g -> g instanceof net.minecraft.world.entity.ai.goal.TemptGoal).toList();
        for (double range : new double[]{3, 12}) {
            pig.getAttribute(Attributes.TEMPT_RANGE).setBaseValue(range);
            for (double offset : new double[]{-0.25, 0, 0.25}) {
                player.setPos(8.5 + range + offset, 100, 8.5);
                dump.println("tempt " + range + " " + (range + offset) + " " + tempt.stream().anyMatch(g -> g.canUse()));
            }
        }
        // Use a target goal with a guaranteed check to isolate the follow
        // distance from random search delays and the pig's food goals.
        for (double range : new double[]{3, 12, 20}) {
            pig.getAttribute(Attributes.FOLLOW_RANGE).setBaseValue(range);
            var follow = new net.minecraft.world.entity.ai.goal.target.NearestAttackableTargetGoal<>(
                pig, net.minecraft.world.entity.player.Player.class, 1, false, false, null);
            for (double offset : new double[]{-0.25, 0, 0.25}) {
                player.setPos(8.5 + range + offset, 100, 8.5);
                dump.println("follow " + range + " " + (range + offset) + " " + follow.canUse());
            }
        }
        world.getServer().getPlayerList().remove(player);
        selector.removeAllGoals(g -> true);
        for (double scale : new double[]{0.25, 1.5, 2, 1}) {
            pig.getAttribute(Attributes.SCALE).setBaseValue(scale);
            pig.refreshDimensions();
            dump.println("scale " + scale + " " + pig.getBbWidth() + " " + pig.getBbHeight() + " " + pig.getEyeHeight());
        }
        for (double gravity : new double[]{0, -0.1, 0.3, 0.08}) {
            pig.getAttribute(Attributes.GRAVITY).setBaseValue(gravity);
            pig.setPos(8.5, 104, 8.5);
            pig.setOnGround(false);
            pig.setDeltaMovement(Vec3.ZERO);
            pig.travel(Vec3.ZERO);
            dump.println("gravity " + gravity + " " + pig.getDeltaMovement().y);
        }
        var jump = net.minecraft.world.entity.LivingEntity.class.getDeclaredMethod("jumpFromGround");
        jump.setAccessible(true);
        for (double strength : new double[]{0, 0.2, 0.7, 1.2}) {
            pig.getAttribute(Attributes.JUMP_STRENGTH).setBaseValue(strength);
            pig.setPos(8.5, 100, 8.5);
            pig.setOnGround(true);
            pig.setDeltaMovement(Vec3.ZERO);
            jump.invoke(pig);
            dump.println("jump " + strength + " " + pig.getDeltaMovement().y);
        }
        var edge = new BlockPos(9, 100, 8);
        world.setBlock(edge, Blocks.STONE.defaultBlockState(), Block.UPDATE_CLIENTS);
        for (double step : new double[]{0, 0.75, 1, 1.5}) {
            pig.getAttribute(Attributes.STEP_HEIGHT).setBaseValue(step);
            pig.setPos(8.5, 100, 8.5);
            pig.setOnGround(true);
            pig.setDeltaMovement(0.4, 0, 0);
            pig.travel(Vec3.ZERO);
            dump.println("step " + step + " " + pig.getX() + " " + pig.getY());
        }
        for (int x = 7; x <= 10; x++) for (int z = 7; z <= 10; z++)
            world.setBlock(new BlockPos(x, 100, z), Blocks.WATER.defaultBlockState(), Block.UPDATE_CLIENTS);
        for (boolean ground : List.of(true, false)) {
            for (double efficiency : new double[]{0, 0.5, 1}) {
                pig.getAttribute(Attributes.WATER_MOVEMENT_EFFICIENCY).setBaseValue(efficiency);
                pig.setPos(8.5, 100, 8.5);
                pig.setDeltaMovement(Vec3.ZERO);
                pig.tick();
                pig.setPos(8.5, 100, 8.5);
                pig.setOnGround(ground);
                pig.setDeltaMovement(0.25, 0, 0);
                pig.travel(Vec3.ZERO);
                double coast = pig.getDeltaMovement().x;
                pig.setPos(8.5, 100, 8.5);
                pig.setOnGround(ground);
                pig.setYRot(0);
                pig.setSpeed(0.25f);
                pig.setDeltaMovement(Vec3.ZERO);
                pig.travel(new Vec3(0, 0, 0.25));
                dump.println("water " + efficiency + " " + ground + " " + coast + " " + (pig.getZ() - 8.5));
            }
        }
    }

    static void attributes(ServerLevel world) {
        var attributes = BuiltInRegistries.ATTRIBUTE.listElements().toList();
        for (var type : BuiltInRegistries.ENTITY_TYPE) {
            if (!type.canSummon() || !(type.create(world, EntitySpawnReason.COMMAND) instanceof LivingEntity entity)) continue;
            entity.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), new net.minecraft.nbt.CompoundTag()));
            dump.print(BuiltInRegistries.ENTITY_TYPE.getKey(type));
            for (var attribute : attributes) {
                if (entity.getAttribute(attribute) != null)
                    dump.print(" " + attribute.getRegisteredName() + "=" + entity.getAttributeBaseValue(attribute));
            }
            dump.println();
        }
    }

    static void falls(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var server = world.getServer();
        var src = server.createCommandSourceStack().withSuppressedOutput();
        var player = new CombatClient().join(world, "Alice");
        player.setPos(8, 100, 4);
        for (var type : List.of(EntityTypes.IRON_GOLEM, EntityTypes.CHICKEN, EntityTypes.CAT,
                EntityTypes.VEX, EntityTypes.PIG, EntityTypes.PLAYER)) {
            var id = BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
            LivingEntity target = type == EntityTypes.PLAYER ? player
                : placeMob(world, (Mob)type.create(world, EntitySpawnReason.COMMAND), 8, 100, 6);
            for (var source : List.of("fall", "stalagmite", "ender_pearl", "generic", "landing")) {
                target.damageCooldownTime = 0;
                target.setHealth(target.getMaxHealth());
                if (source.equals("landing")) {
                    target.causeFallDamage(5., 1.f, world.damageSources().fall());
                } else {
                    server.getCommands().performPrefixedCommand(src, "damage @e[type=" + id + ",limit=1] 2 " + source);
                }
                dump.println(id + " " + source + " " + target.getHealth());
            }
            if (target != player) target.discard();
        }
        server.getCommands().performPrefixedCommand(src, "summon item 8 100 6 {Item:{id:diamond,count:1}}");
        var item = world.getEntities(player, new net.minecraft.world.phys.AABB(7, 99, 5, 9, 101, 7))
            .stream().filter(e -> e instanceof net.minecraft.world.entity.item.ItemEntity).findFirst().orElseThrow();
        server.getCommands().performPrefixedCommand(src, "damage @e[type=item,limit=1] 5 fall");
        dump.println("item fall " + item.isAlive());
        server.getPlayerList().remove(player);
    }

    static void worn(ServerLevel world) throws Exception {
        forceArea(world, 0);
        cmd(world, "time set midnight");
        cmd(world, "fill 4 79 4 14 79 14 stone");
        var player = new CombatClient().join(world, "Alice");
        player.setPos(8, 80, 5);
        for (String mode : List.of("horse", "wolf")) {
            var horse = EntityTypes.HORSE.create(world, EntitySpawnReason.COMMAND);
            var wolf = EntityTypes.WOLF.create(world, EntitySpawnReason.COMMAND);
            horse.setTamed(true);
            wolf.tame(player);
            Mob mob = mode.equals("horse") ? horse : wolf;
            placeMob(world, mob, 8.5, 80, 8.5);
            mob.setNoAi(true);
            tickN(world, 2);
            for (var item : List.of(mode.equals("horse") ? Items.DIAMOND_HORSE_ARMOR : Items.WOLF_ARMOR, Items.SHEARS)) {
                player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(item));
                player.interactOn(mob, InteractionHand.MAIN_HAND, Vec3.ZERO);
                player.stopRiding();
                dump.printf("%s %d %s ", mode, mob.getItemBySlot(EquipmentSlot.BODY).getCount(), mob.getAttributeValue(Attributes.ARMOR));
                tickN(world, 1);
                dump.println(mob.getAttributeValue(Attributes.ARMOR));
            }
            mob.discard();
        }
        var pet = placeMob(world, EntityTypes.WOLF.create(world, EntitySpawnReason.COMMAND), 8.5, 80, 8.5);
        pet.tame(player);
        var armour = new ItemStack(Items.WOLF_ARMOR);
        armour.setDamageValue(armour.getMaxDamage() - 1);
        pet.setItemSlot(EquipmentSlot.BODY, armour);
        tickN(world, 2);
        pet.hurtServer(world, world.damageSources().generic(), 2);
        dump.printf("wolf-break %d %s ", pet.getItemBySlot(EquipmentSlot.BODY).getCount(), pet.getAttributeValue(Attributes.ARMOR));
        tickN(world, 1);
        dump.println(pet.getAttributeValue(Attributes.ARMOR));
        pet.discard();
        var pos = new BlockPos(8, 80, 9);
        for (String mode : List.of("dispense", "mixed", "pickup", "break", "mixed-break", "fire", "wall", "enchants")) {
            var mob = placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 8.5, 80, 8.5);
            mob.addTag("subject");
            mob.setNoAi(!List.of("pickup", "dispense", "mixed").contains(mode));
            mob.setCanPickUpLoot(true);
            var chest = new ItemStack(Items.DIAMOND_CHESTPLATE);
            switch (mode) {
                case "dispense", "mixed" -> {
                    tickN(world, 2);
                    if (mode.equals("mixed")) cmd(world, "item replace entity @e[tag=subject,limit=1] armor.head with iron_helmet");
                    var state = Blocks.DISPENSER.defaultBlockState();
                    world.setBlockAndUpdate(pos, state);
                    ((net.minecraft.world.Container)world.getBlockEntity(pos)).setItem(0, chest);
                    state.tick(world, pos, world.getRandom());
                    world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
                }
                case "pickup" -> {
                    tickN(world, 2);
                    world.addFreshEntity(new net.minecraft.world.entity.item.ItemEntity(world, mob.getX(), mob.getY(), mob.getZ(), chest));
                    tickN(world, 1);
                }
                case "break", "mixed-break" -> {
                    mob.setDropChance(EquipmentSlot.CHEST, 2.0f);
                    chest.setDamageValue(chest.getMaxDamage() - 1);
                    mob.setItemSlot(EquipmentSlot.CHEST, chest);
                    tickN(world, 2);
                    if (mode.equals("mixed-break")) cmd(world, "item replace entity @e[tag=subject,limit=1] armor.head with iron_helmet");
                    chest.hurtAndBreak(1, mob, EquipmentSlot.CHEST);
                }
                case "fire", "wall" -> {
                    mob.setItemSlot(EquipmentSlot.CHEST, chest);
                    if (mode.equals("fire")) mob.setRemainingFireTicks(40);
                    else cmd(world, "setblock 8 81 8 stone");
                    tickN(world, 1);
                    cmd(world, "setblock 8 81 8 air");
                }
                case "enchants" -> {
                    var registry = world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT);
                    chest.enchant(registry.getOrThrow(Enchantments.FIRE_PROTECTION), 4);
                    chest.enchant(registry.getOrThrow(Enchantments.BLAST_PROTECTION), 4);
                    mob.setItemSlot(EquipmentSlot.CHEST, chest);
                    for (int i = 0; i < 2; i++) {
                        dump.print("enchants");
                        for (int ticks : new int[]{200, 21, 22, 23}) {
                            mob.setRemainingFireTicks(0);
                            mob.igniteForTicks(ticks);
                            dump.print(" " + mob.getRemainingFireTicks());
                        }
                        dump.println(" " + mob.getAttributeValue(Attributes.EXPLOSION_KNOCKBACK_RESISTANCE));
                        mob.setRemainingFireTicks(0);
                        tickN(world, 1);
                    }
                    mob.discard();
                    continue;
                }
            }
            dump.printf("%s %d %s %s ", mode, mob.getItemBySlot(EquipmentSlot.CHEST).getCount(), mob.getHealth(), mob.getAttributeValue(Attributes.ARMOR));
            tickN(world, 1);
            dump.println(mob.getAttributeValue(Attributes.ARMOR));
            mob.discard();
        }
        var coat = new ItemStack(Items.DIAMOND_CHESTPLATE);
        coat.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.FIRE_PROTECTION), 4);
        player.setItemSlot(EquipmentSlot.CHEST, coat);
        player.doTick();
        dump.print("player");
        for (int ticks : new int[]{200, 21, 22, 23}) {
            player.setRemainingFireTicks(0);
            player.igniteForTicks(ticks);
            dump.print(" " + player.getRemainingFireTicks());
        }
        dump.println();
        player.setRemainingFireTicks(0);
        for (String mode : List.of("mainhand", "offhand", "totem", "saddle")) {
            var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, 80, 8.5);
            pig.setNoAi(true);
            boolean saddle = mode.equals("saddle");
            var hand = mode.equals("mainhand") ? InteractionHand.MAIN_HAND : InteractionHand.OFF_HAND;
            String item = saddle ? "saddle" : "totem_of_undying";
            cmd(world, "item replace entity Alice weapon.mainhand with " + item
                + "[attribute_modifiers=[{id:'test:gear',type:'minecraft:armor',amount:5,operation:'add_value'}]]");
            if (!player.getMainHandItem().is(saddle ? Items.SADDLE : Items.TOTEM_OF_UNDYING)) throw new AssertionError(mode);
            if (!saddle) pig.setItemInHand(hand, player.getMainHandItem().copy());
            tickN(world, 2);
            if (saddle) player.interactOn(pig, InteractionHand.MAIN_HAND, Vec3.ZERO);
            else if (mode.equals("totem")) pig.hurtServer(world, world.damageSources().generic(), 100);
            else pig.setItemInHand(hand, ItemStack.EMPTY);
            var stack = saddle ? pig.getItemBySlot(EquipmentSlot.SADDLE) : pig.getItemInHand(hand);
            dump.printf("%s %d %s ", mode, stack.getCount(), pig.getAttributeValue(Attributes.ARMOR));
            tickN(world, 1);
            dump.println(pig.getAttributeValue(Attributes.ARMOR));
            pig.discard();
        }
        world.getServer().getPlayerList().remove(player);
    }

    static void armourTiming(ServerLevel world) throws Exception {
        forceArea(world, 0);
        cmd(world, "time set midnight");
        var clock = world.getServer().tickRateManager();
        String gear = "equipment:{chest:{id:netherite_chestplate},mainhand:{id:iron_sword}}";
        String who = "@e[tag=target,limit=1]";
        for (String mode : List.of("summon", "item", "data", "load", "remove")) {
            for (boolean frozen : List.of(false, true)) {
                for (int age = 0; age <= 2; age++) {
                    clock.setFrozen(false);
                    clock.tick();
                    boolean bare = mode.equals("item") || mode.equals("data");
                    cmd(world, "summon zombie 8 80 8 {Tags:[target],NoAI:1b,NoGravity:1b" + (bare ? "" : "," + gear) + "}");
                    var mob = only(world, EntityTypes.ZOMBIE, "target");
                    if (!mode.equals("summon")) tickN(world, 2);
                    switch (mode) {
                        case "item" -> {
                            cmd(world, "item replace entity " + who + " armor.chest with netherite_chestplate");
                            cmd(world, "item replace entity " + who + " weapon.mainhand with iron_sword");
                        }
                        case "data" -> cmd(world, "data merge entity " + who + " {" + gear + "}");
                        case "remove" -> cmd(world, "item replace entity " + who + " armor.chest with air");
                        case "load" -> {
                            var saved = saveMob(world, mob);
                            mob.discard();
                            mob = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.LOAD);
                            mob.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), saved));
                            if (!world.addFreshEntity(mob)) throw new IllegalStateException();
                        }
                    }
                    clock.setFrozen(frozen);
                    clock.tick();
                    tickN(world, age);
                    float before = mob.getHealth();
                    cmd(world, "damage " + who + " 8 minecraft:mob_attack");
                    dump.printf("%s %b %d %s %s %s %s %s%n", mode, frozen, age,
                        mob.getAttributeValue(Attributes.ARMOR), mob.getAttributeValue(Attributes.ARMOR_TOUGHNESS),
                        mob.getAttributeValue(Attributes.KNOCKBACK_RESISTANCE), mob.getAttributeValue(Attributes.ATTACK_DAMAGE),
                        before - mob.getHealth());
                    mob.discard();
                }
            }
        }
    }

    static void itemEdges(ServerLevel world) throws Exception {
        forceArea(world, 0);
        cmd(world, "time set midnight");
        cmd(world, "fill 4 79 4 14 79 14 stone");
        for (String range : List.of("{}", "{max_reach:7}", "{min_reach:3,max_reach:7}")) {
            for (double distance : List.of(1., 2.5)) {
                cmd(world, "summon chicken 8 80 8 {Tags:[prey],NoAI:1b,attributes:[{id:max_health,base:40}],Health:40f}");
                var prey = only(world, EntityTypes.CHICKEN, "prey");
                cmd(world, "summon fox " + (8 + distance) + " 80 8 {Tags:[hunter],attributes:[{id:movement_speed,base:0}],equipment:{mainhand:{id:iron_sword" +
                    (range.equals("{}") ? "" : ",components:{attack_range:" + range + "}") + "}}}");
                var fox = only(world, EntityTypes.FOX, "hunter");
                for (int i = 0; i < 200 && prey.getHealth() == 40; i++) {
                    fox.setPos(8 + distance, 80, 8);
                    fox.setDeltaMovement(Vec3.ZERO);
                    tickN(world, 1);
                }
                dump.println("fox " + range + " " + distance + " " + (40 - prey.getHealth()));
                prey.discard();
                fox.discard();
            }
        }
        var ops = world.registryAccess().createSerializationContext(net.minecraft.nbt.NbtOps.INSTANCE);
        var codec = net.minecraft.network.protocol.game.ServerboundSetCreativeModeSlotPacket.STREAM_CODEC;
        for (String spec : List.of("death_protection:{death_effects:1}", "consumable:{on_consume_effects:1}",
                "death_protection:{}", "consumable:{}", "tool:{rules:[{blocks:'#logs',speed:7.25f}],default_mining_speed:8.25f}",
                "'villager/variant':'desert'", "'villager/variant':'bogus'")) {
            var input = net.minecraft.nbt.TagParser.parseCompoundFully("{id:stick,components:{" + spec + "}}");
            var result = ItemStack.CODEC.parse(ops, input);
            dump.println("saved " + spec + " " + (result.isSuccess() ? ItemStack.CODEC.encodeStart(ops, result.getOrThrow()).getOrThrow() : "rejected"));
            if (!result.isSuccess() || !spec.contains("logs") && !spec.contains("desert")) continue;
            var buf = new RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), world.registryAccess());
            codec.encode(buf, new net.minecraft.network.protocol.game.ServerboundSetCreativeModeSlotPacket(36, result.getOrThrow()));
            String hex = io.netty.buffer.ByteBufUtil.hexDump(buf);
            buf.release();
            // The tag follows the component length, rule count and tag discriminator.
            int size = hex.indexOf("0e6d696e6563726166743a") / 2 - 3;
            String shortTag = size < 0 ? hex : hex.substring(0, size * 2) + String.format("%02x", hex.length() / 2 - size - 11) + hex.substring(size * 2 + 2).replace("0e6d696e6563726166743a", "04");
            var cases = spec.contains("logs") ? List.of(hex, shortTag,
                hex.replace("40e80000", "7fc00000"), hex.replace("41040000", "7fc00000"),
                hex.replace("40e80000", "00000001"), hex.replace("40e80000", "00000000"), hex.replace("40e80000", "bf800000"), hex.replace("40e80000", "7f800000"))
                : List.of(hex, hex.substring(0, hex.length() - 2) + "7f");
            for (String bytes : cases) {
                var packet = new RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer().writeBytes(io.netty.buffer.ByteBufUtil.decodeHexDump(bytes)), world.registryAccess());
                try {
                    var decoded = codec.decode(packet);
                    packet.clear();
                    codec.encode(packet, decoded);
                    dump.println("slot " + bytes + " " + io.netty.buffer.ByteBufUtil.hexDump(packet));
                } catch (io.netty.handler.codec.DecoderException | IllegalArgumentException rejected) {
                    dump.println("slot " + bytes + " rejected");
                } finally {
                    packet.release();
                }
            }
        }
        var client = new CombatClient() {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                    io.netty.channel.ChannelFutureListener listener, boolean flush) {
                if (packet instanceof net.minecraft.network.protocol.game.ClientboundUpdateAttributesPacket p) {
                    for (var value : p.getValues()) if (value.attribute().getRegisteredName().endsWith("_interaction_range"))
                        for (var modifier : value.modifiers())
                            dump.println("reach " + value.attribute().getRegisteredName() + " " + value.base() + " " + modifier.id() + " " + modifier.amount());
                }
                super.send(packet, listener, flush);
            }
        };
        var list = world.getServer().getPlayerList();
        var profile = new GameProfile(UUID.randomUUID(), "Reach");
        cmd(world, "defaultgamemode creative");
        dump.println("join");
        var player = new ServerPlayer(world.getServer(), world, profile, ClientInformation.createDefault());
        list.placeNewPlayer(client, player, CommonListenerCookie.createInitial(profile, false));
        dump.println("mode " + player.gameMode.getGameModeForPlayer());
        player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        for (int i = 0; i < 4; i++) {
            tickN(world, 1);
            player.doTick();
        }
        dump.println("respawn");
        player = list.respawn(player, false, Entity.RemovalReason.KILLED);
        player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        for (int i = 0; i < 4; i++) {
            tickN(world, 1);
            player.doTick();
        }
        list.remove(player);
    }

    static void damage(ServerLevel world) throws Exception {
        var server = world.getServer();
        forceArea(world, 0);
        server.setDifficulty(Difficulty.NORMAL, true);
        world.getGameRules().set(GameRules.NATURAL_HEALTH_REGENERATION, false, server);
        var attacker = new CombatClient().join(world, "Alice");
        attacker.setPos(8, 100, 4);
        var client = new CombatClient();
        var player = client.join(world, "Bob");
        var protection = world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.PROTECTION);
        for (var type : world.registryAccess().lookupOrThrow(Registries.DAMAGE_TYPE).listElements().toList()) {
            var source = new net.minecraft.world.damagesource.DamageSource(type, attacker);
            var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8, 100, 6);
            for (var target : List.<net.minecraft.world.entity.LivingEntity>of(player, pig)) {
                var chest = new ItemStack(Items.IRON_CHESTPLATE);
                chest.enchant(protection, 3);
                target.setItemSlot(EquipmentSlot.CHEST, chest);
                target.setItemSlot(EquipmentSlot.HEAD, new ItemStack(Items.IRON_HELMET));
                target.setNoGravity(true);
                for (int i = 0; i < 25; i++) {
                    target.setPos(8, 100, 6);
                    target.tick();
                    if (target == player) player.doTick();
                }
                target.setPos(8, 100, 6);
                target.setDeltaMovement(Vec3.ZERO);
                target.setOnGround(true);
                target.setHealth(target.getMaxHealth());
                var initial = stackBytes(world, chest);
                float before = exhaustion(player);
                target.hurtServer(world, source, 8);
                dump.printf("hit %s %s %s %d %d %.4f %s %s%n", type.key().identifier(),
                    target == player ? "player" : "pig", target.getHealth(), chest.getDamageValue(),
                    target.getItemBySlot(EquipmentSlot.HEAD).getDamageValue(),
                    exhaustion(player) - before, vector(target.getDeltaMovement()), initial);
            }
            pig.discard();
            world.getGameRules().set(GameRules.FALL_DAMAGE, false, server);
            world.getGameRules().set(GameRules.DROWNING_DAMAGE, false, server);
            world.getGameRules().set(GameRules.FIRE_DAMAGE, false, server);
            player.damageCooldownTime = 0;
            dump.printf("rules %s %s%n", type.key().identifier(), player.hurtServer(world, source, 1));
            world.getGameRules().set(GameRules.FALL_DAMAGE, true, server);
            world.getGameRules().set(GameRules.DROWNING_DAMAGE, true, server);
            world.getGameRules().set(GameRules.FIRE_DAMAGE, true, server);
        }
        server.getPlayerList().remove(player);
        for (var scenario : List.of("cactus", "fall", "out_of_world", "generic_kill", "assist", "creeper", "hidden", "keep")) {
            boolean creeper = scenario.equals("creeper");
            boolean assist = creeper || scenario.equals("assist");
            boolean keep = scenario.equals("keep");
            boolean hidden = scenario.equals("hidden");
            var kind = assist ? "fall" : keep || hidden ? "cactus" : scenario;
            world.getGameRules().set(GameRules.KEEP_INVENTORY, keep, server);
            world.getGameRules().set(GameRules.SHOW_DEATH_MESSAGES, !hidden, server);
            client = new CombatClient();
            player = client.join(world, "Bob");
            player.setNoGravity(true);
            player.getInventory().clearContent();
            for (int i = 0; i < 25; i++) {
                player.setPos(8, 100, 6);
                player.tick();
                player.doTick();
            }
            if (creeper) {
                var mob = placeMob(world, EntityTypes.CREEPER.create(world, EntitySpawnReason.COMMAND), 8, 100, 4);
                player.hurtServer(world, world.damageSources().explosion(mob, mob), 1);
                mob.discard();
                player.fallDistance = 30;
            } else if (assist) {
                player.hurtServer(world, world.damageSources().playerAttack(attacker), 1);
                player.fallDistance = 30;
            }
            if (!assist && !keep && !hidden) player.setItemSlot(kind.equals("fall") ? EquipmentSlot.MAINHAND : EquipmentSlot.OFFHAND,
                new ItemStack(Items.TOTEM_OF_UNDYING));
            player.setItemSlot(EquipmentSlot.CHEST, new ItemStack(Items.IRON_CHESTPLATE));
            var boots = new ItemStack(Items.IRON_BOOTS);
            boots.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.VANISHING_CURSE), 1);
            player.setItemSlot(EquipmentSlot.FEET, boots);
            var initialBoots = stackBytes(world, boots);
            player.setExperienceLevels(5);
            client.drain();
            var source = world.registryAccess().lookupOrThrow(Registries.DAMAGE_TYPE).get(Identifier.parse(kind)).orElseThrow();
            player.hurtServer(world, new net.minecraft.world.damagesource.DamageSource(source), 100);
            dump.printf("fatal %s %s %s %s %s", scenario, player.getHealth(), client.deathKey, client.drain(), initialBoots);
            for (var effect : player.getActiveEffects()) dump.printf(" %s:%d:%d", effect.getEffect().unwrapKey().orElseThrow().identifier(),
                effect.getAmplifier(), effect.getDuration());
            int xp = 0;
            for (var entity : world.getEntities(player, player.getBoundingBox().inflate(5))) {
                if (entity instanceof net.minecraft.world.entity.ExperienceOrb orb) {
                    var saved = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                    orb.saveWithoutId(saved);
                    xp += orb.getValue() * saved.buildResult().getIntOr("Count", 1);
                } else if (entity instanceof net.minecraft.world.entity.item.ItemEntity item) dump.printf(" %s", item.getItem().getItem());
                else continue;
                entity.discard();
            }
            dump.printf(" xp=%d%n", xp);
            server.getPlayerList().remove(player);
        }
        server.getPlayerList().remove(attacker);
    }

    static void weapons(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        server.setDifficulty(Difficulty.NORMAL, true);
        forceArea(world, 0);
        // Zombies would catch fire by day.
        cmd(world, "time set midnight");
        var client = new CombatClient();
        var player = client.join(world, "Target");
        player.getAttribute(Attributes.MAX_HEALTH).setBaseValue(100);
        player.setNoGravity(true);
        var enchants = world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT);
        for (var pair : List.of("zombie iron_sword", "fox iron_sword", "vindicator iron_axe",
                "piglin golden_sword", "drowned trident", "zombie mace", "zombie smash", "ravager air", "skeleton bow", "pillager crossbow",
                "drowned throw", "player iron_sword")) {
            var names = pair.split(" ");
            var weapon = names[1];
            boolean ranged = List.of("throw", "bow", "crossbow").contains(weapon);
            var trials = switch (weapon) {
                case "mace" -> "breach:4 density:5 wind_burst:3";
                case "smash" -> "breach:4";
                case "air" -> "none:0";
                case "throw" -> "impaling:5 loyalty:3";
                case "bow" -> "power:5 punch:2 flame:1";
                case "crossbow" -> "piercing:4 multishot:1 power:5 punch:2 flame:1";
                default -> "sharpness:5 smite:5 bane_of_arthropods:5 impaling:5 knockback:2 fire_aspect:2 sweeping_edge:3";
            };
            for (var trial : trials.split(" ")) {
                String enchant = trial.split(":")[0];
                int max = Integer.parseInt(trial.split(":")[1]);
                for (var kind : List.of("player", "pig", "armor_stand", "zombie", "spider", "squid", "kill")) {
                    if (kind.equals("kill") && !enchant.equals("fire_aspect")) continue;
                    if (names[0].equals("player") && !kind.equals("kill")) continue;
                    if (kind.equals("zombie") && !enchant.equals("smite")) continue;
                    if (kind.equals("spider") && !enchant.equals("bane_of_arthropods")) continue;
                    if (kind.equals("squid") && !enchant.equals("impaling")) continue;
                    for (int level : max == 0 ? new int[]{0} : max == 1 ? new int[]{0,1} : new int[]{0,1,max}) {
                        var hand = new ItemStack(BuiltInRegistries.ITEM.getValue(
                            Identifier.parse(switch (weapon) {
                                case "throw" -> "trident";
                                case "smash" -> "mace";
                                default -> weapon;
                            })));
                        if (level > 0) hand.enchant(enchants.getOrThrow(ResourceKey.create(
                            Registries.ENCHANTMENT, Identifier.parse(enchant))), level);
                        var target = kind.equals("player") ? player : (net.minecraft.world.entity.LivingEntity)
                            BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(kind.equals("kill") ? "pig" : kind))
                                .create(world, EntitySpawnReason.COMMAND);
                        target.setPos(8, 100, 8);
                        target.setNoGravity(true);
                        if (target instanceof Mob mob) mob.setNoAi(true);
                        if (target != player) world.addFreshEntity(target);
                        target.setItemSlot(EquipmentSlot.CHEST, enchant.equals("breach")
                            ? new ItemStack(Items.DIAMOND_CHESTPLATE) : ItemStack.EMPTY);
                        target.clearFire();
                        if (target == player) {
                            for (int i = 0; i < 25; i++) {
                                player.tick();
                                player.doTick();
                            }
                        } else {
                            player.setPos(2, 100, 2);
                            if (target instanceof Mob) target.getAttribute(Attributes.MAX_HEALTH).setBaseValue(100);
                            target.tick();
                        }
                        target.setPos(8, 100, 8);
                        target.setOnGround(true);
                        target.setDeltaMovement(Vec3.ZERO);
                        target.setInvulnerableTime(0);
                        target.setHealth(kind.equals("kill") ? 1 : target.getMaxHealth());
                        float before = target.getHealth();
                        var attacker = names[0].equals("player") ? player : placeMob(world,
                            (Mob) BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(names[0]))
                                .create(world, EntitySpawnReason.COMMAND), 8, 100, 5);
                        if (attacker instanceof Mob mob) mob.setNoAi(true);
                        attacker.setItemSlot(EquipmentSlot.MAINHAND, hand);
                        attacker.tick();
                        if (attacker == player) for (int i = 0; i < 25; i++) player.doTick();
                        attacker.setPos(8, 100, 5);
                        attacker.setYRot(90);
                        attacker.fallDistance = weapon.equals("smash") || weapon.equals("mace") && !enchant.equals("breach") ? 5 : 0;
                        attacker.setDeltaMovement(0.25, 0, 0);
                        client.drain();
                        int count = 0, pierce = 0;
                        double base = 0;
                        if (ranged) {
                            if (weapon.equals("crossbow")) {
                                attacker.startUsingItem(InteractionHand.MAIN_HAND);
                                for (int i = 0; i < 30; i++) attacker.tick();
                                attacker.releaseUsingItem();
                            }
                            switch (attacker) {
                                case net.minecraft.world.entity.monster.skeleton.Skeleton s -> s.performRangedAttack(target, 1f);
                                case net.minecraft.world.entity.monster.illager.Pillager p -> p.performRangedAttack(target, 1f);
                                case net.minecraft.world.entity.monster.zombie.Drowned d -> d.performRangedAttack(target, 1f);
                                default -> throw new AssertionError(pair);
                            }
                            var shots = world.getEntities(attacker, attacker.getBoundingBox().inflate(5),
                                e -> e instanceof net.minecraft.world.entity.projectile.Projectile);
                            count = shots.size();
                            if (count == 0) throw new AssertionError(pair);
                            var shot = shots.getFirst();
                            var saved = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                            shot.saveWithoutId(saved);
                            // Skeletons roll a fresh damage value for each arrow.
                            base = saved.buildResult().getDoubleOr("damage", 0);
                            pierce = saved.buildResult().getByteOr("PierceLevel", (byte)0);
                            // Fix the impact speed and angle independently of the shooter's aim.
                            shot.setPos(8, 100.35, 7);
                            shot.setDeltaMovement(0, 0, 1.5);
                            shot.tick();
                            shots.forEach(Entity::discard);
                        } else if (attacker instanceof Mob mob) mob.doHurtTarget(world, target);
                        else player.attack(target);
                        var slow = target.getEffect(MobEffects.SLOWNESS);
                        dump.printf("%s %s %s %d %s %s %s %s %d %d %d %s %d %s %d%n", pair, kind, enchant, level,
                            before, target.getHealth(), vector(target.getDeltaMovement()), vector(attacker.getDeltaMovement()),
                            Math.max(0, target.getRemainingFireTicks()), slow == null ? -1 : slow.getAmplifier(),
                            slow == null ? 0 : slow.getDuration(), target.isRemoved(), count, base, pierce);
                        if (attacker != player) attacker.discard();
                        if (target != player) target.discard();
                    }
                }
            }
        }
        server.getPlayerList().remove(player);
    }

    // Who a mob goes for, then who its anger is at: A or B for a player, z for
    // another mob, U for anger at nobody in particular.
    static String grudge(ServerLevel world, Mob mob, ServerPlayer... players) {
        var saved = saveMob(world, mob);
        var at = saved.getIntArray("angry_at");
        String target = mob.getTarget() == null ? "-" : "z";
        String anger = at.isPresent() ? "z" : saved.getLongOr("anger_end_time", -1) > world.getGameTime() ? "U" : "-";
        for (int i = 0; i < players.length; i++) {
            var name = String.valueOf((char) ('A' + i));
            if (mob.getTarget() == players[i]) target = name;
            if (at.isPresent() && java.util.Arrays.equals(at.get(), net.minecraft.core.UUIDUtil.uuidToIntArray(players[i].getUUID()))) anger = name;
        }
        return target + anger + (saved.getBooleanOr("Sitting", false) ? "s" : "");
    }

    // Turns are driven one mob at a time, the mate before whoever is hit.
    static void grudges(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        server.setDifficulty(Difficulty.NORMAL, true);
        forceArea(world, 0);
        cmd(world, "fill 0 80 0 15 80 15 stone");
        var a = anchor(world, 1, 6.5, 81, 4.5, false);
        // Bees could pick anyone near the hive, so the others join later.
        var hive = new BlockPos(8, 81, 4);
        for (boolean universal : new boolean[]{false, true}) for (boolean smoked : new boolean[]{false, true}) {
            cmd(world, "gamerule universal_anger " + universal);
            a.setGameMode(GameType.SURVIVAL);
            world.setBlockAndUpdate(hive.below(), (smoked ? Blocks.CAMPFIRE : Blocks.STONE).defaultBlockState());
            cmd(world, NEST.replace("601", "0"));
            var outside = placeMob(world, EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND), 10, 82, 5);
            a.gameMode.destroyBlock(hive);
            for (var bee : world.getEntitiesOfClass(Mob.class, PLOT)) {
                dump.printf("hive %s %s %s %s", universal, smoked, bee == outside ? "outside" : "inside", grudge(world, bee, a));
                world.tickNonPassenger(bee);
                dump.println(" " + grudge(world, bee, a));
                bee.discard();
            }
            world.setBlockAndUpdate(hive.below(), Blocks.STONE.defaultBlockState());
        }
        cmd(world, "gamerule universal_anger false");
        for (int wait = 0; wait < 2; wait++) {
            var zombie = placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 14, 81, 4);
            zombie.setNoAi(true);
            var golem = placeMob(world, EntityTypes.IRON_GOLEM.create(world, EntitySpawnReason.COMMAND), 8, 81, 4);
            for (int t = 0; t < 400 && golem.getTarget() == null; t++) world.tickNonPassenger(golem);
            for (int t = 0; t < wait; t++) world.tickNonPassenger(golem);
            golem.setPos(8, 81, 4);
            golem.setInvulnerableTime(0);
            golem.hurtServer(world, world.damageSources().playerAttack(a), 1);
            dump.print("golem " + wait + " " + grudge(world, golem, a));
            for (int t = 0; t < 6; t++) {
                world.tickNonPassenger(golem);
                dump.print(" " + grudge(world, golem, a));
            }
            dump.println();
            golem.discard();
            zombie.discard();
        }
        var b = anchor(world, 2, 11.5, 81, 7.5, false);
        var owner = anchor(world, 3, 14.5, 81, 4.5, false);
        b.setGameMode(GameType.SURVIVAL);
        for (var test : List.of("sitting", "creative", "double", "universal")) {
            boolean universal = test.equals("universal"), pets = test.equals("sitting") || test.equals("creative");
            cmd(world, "gamerule universal_anger " + universal);
            a.setGameMode(test.equals("creative") ? GameType.CREATIVE : GameType.SURVIVAL);
            for (var name : pets ? List.of("wolf") : List.of("wolf", "bee", "zombified_piglin")) for (int run = 0; run < (universal ? 384 : 4); run++) {
                var type = BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(name));
                var mate = placeMob(world, (Mob) type.create(world, EntitySpawnReason.COMMAND), 8.5, 81, 7.5);
                var hit = placeMob(world, (Mob) type.create(world, EntitySpawnReason.COMMAND), 8.5, 81, 4.5);
                if (pets) for (var pet : List.of(mate, hit)) {
                    var wolf = (net.minecraft.world.entity.TamableAnimal) pet;
                    wolf.tame(owner);
                    wolf.setOrderedToSit(true);
                    wolf.setInSittingPose(true);
                }
                mate.getRandom().setSeed(7919L * run + 11);
                hit.getRandom().setSeed(7919L * run + 13);
                for (int t = 0; t < 8 + run % 2; t++) for (var mob : List.of(mate, hit)) world.tickNonPassenger(mob);
                a.setHealth(20);
                b.setHealth(20);
                hit.hurtServer(world, world.damageSources().playerAttack(a), 1);
                if (test.equals("double")) mate.hurtServer(world, world.damageSources().playerAttack(b), 1);
                dump.print(test + " " + name + " " + run);
                for (int t = 0; t <= 6; t++) {
                    if (t > 0) for (var mob : List.of(mate, hit)) world.tickNonPassenger(mob);
                    dump.print(" " + grudge(world, mate, a, b) + "/" + grudge(world, hit, a, b));
                }
                dump.println();
                mate.discard();
                hit.discard();
            }
        }
    }

    static void tools(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var player = new CombatClient().join(world, "Miner");
        player.setPos(8, 100, 8);
        player.setOnGround(true);
        for (String spec : List.of(
                "stick,components:{tool:{rules:[{blocks:'minecraft:stone',speed:7},{blocks:'#minecraft:mineable/pickaxe',correct_for_drops:true}],default_mining_speed:2}}",
                "iron_pickaxe,components:{tool:{rules:[{blocks:['minecraft:stone','minecraft:dirt'],speed:3,correct_for_drops:false}],damage_per_block:3}}",
                "iron_pickaxe,components:{'!tool':{}}")) {
            var stack = ItemStack.CODEC.parse(world.registryAccess().createSerializationContext(net.minecraft.nbt.NbtOps.INSTANCE),
                net.minecraft.nbt.TagParser.parseCompoundFully("{id:" + spec + "}")).getOrThrow();
            player.setItemSlot(EquipmentSlot.MAINHAND, stack);
            for (var block : List.of(Blocks.STONE, Blocks.DIRT, Blocks.IRON_ORE)) {
                var state = block.defaultBlockState();
                dump.printf("%s %s %s %s%n", stackBytes(world, stack), BuiltInRegistries.BLOCK.getKey(block),
                    state.getDestroyProgress(player, world, new BlockPos(8, 100, 9)), player.hasCorrectToolForDrops(state));
            }
        }
        world.getServer().getPlayerList().remove(player);
    }

    static boolean flames(Entity body) {
        var data = body.getEntityData().getNonDefaultValues();
        return data != null && data.stream().anyMatch(v -> v.id() == 0 && ((byte)v.value() & 1) != 0);
    }

    static void burnEdges(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var list = world.getServer().getPlayerList();
        var watch = new CombatClient();
        var spectator = watch.join(world, "Bob");
        spectator.setGameMode(GameType.SPECTATOR);
        spectator.setPos(9, 100, 8);
        spectator.tick(); spectator.doTick();
        dump.println("idle " + spectator.getRemainingFireTicks());
        var p = new CombatClient().join(world, "Alice");
        var at = new BlockPos(8, 100, 8);
        world.setBlock(at.below(), Blocks.SOUL_SOIL.defaultBlockState(), 2);
        world.setBlock(at, Blocks.FIRE.defaultBlockState(), 2);
        for (String trial : List.of("join", "splash", "death", "respawn", "spectator")) {
            if (trial.equals("respawn")) {
                p = list.respawn(p, false, Entity.RemovalReason.KILLED);
                p.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
            }
            p.setGameMode(trial.equals("spectator") ? GameType.SPECTATOR : GameType.SURVIVAL);
            p.setPos(8.5, 100, 8.5);
            p.setNoGravity(true);
            if (trial.equals("splash")) {
                p.setRemainingFireTicks(100);
                var hit = net.minecraft.world.entity.projectile.throwableitemprojectile.AbstractThrownPotion.class
                    .getDeclaredMethod("onHit", net.minecraft.world.phys.HitResult.class);
                hit.setAccessible(true);
                var stack = PotionContents.createItemStack(Items.SPLASH_POTION, Potions.WATER);
                var bottle = new net.minecraft.world.entity.projectile.throwableitemprojectile.ThrownSplashPotion(world, 11, 100, 8, stack);
                hit.invoke(bottle, new net.minecraft.world.phys.BlockHitResult(new Vec3(11, 100, 8),
                    net.minecraft.core.Direction.UP, at.east(3).below(), false));
            }
            if (trial.equals("death")) {
                p.setRemainingFireTicks(100);
                p.setHealth(1);
                p.setInvulnerableTime(0);
                world.setBlock(at, Blocks.LAVA.defaultBlockState(), 2);
            }
            dump.print(trial + " " + p.getRemainingFireTicks());
            p.tick(); p.doTick();
            dump.println(" " + p.getRemainingFireTicks() + " " + flames(p) + " " + p.getHealth());
            if (trial.equals("death")) {
                watch.drain();
                world.setBlock(at, Blocks.WATER.defaultBlockState(), 2);
                p.tick(); p.doTick();
                dump.println("corpse " + watch.events.stream().anyMatch(e -> e.contains("splash")));
                world.setBlock(at, Blocks.FIRE.defaultBlockState(), 2);
            }
        }
        world.setBlock(at, Blocks.AIR.defaultBlockState(), 2);
        list.remove(p);
        var mixed = new CombatClient().join(world, "Mixed");
        mixed.setGameMode(GameType.SURVIVAL);
        mixed.setNoGravity(true);
        mixed.setPos(8.99, 100, 8.5);
        mixed.setHealth(1);
        world.setBlock(at, Blocks.FIRE.defaultBlockState(), 2);
        world.setBlock(at.east(), Blocks.LAVA.defaultBlockState(), 2);
        mixed.tick(); mixed.doTick();
        dump.println("mixed " + mixed.getRemainingFireTicks() + " " + mixed.getHealth());
        list.remove(mixed);
        p = spectator;
        p.setGameMode(GameType.CREATIVE);
        p.setNoGravity(true);
        var sword = new ItemStack(Items.DIAMOND_SWORD);
        sword.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.FIRE_ASPECT), 2);
        p.setItemSlot(EquipmentSlot.MAINHAND, sword);
        for (int i = 0; i < 30; i++) { p.tick(); p.doTick(); }
        p.setPos(8, 100, 4);
        p.setOnGround(true);
        p.setKnownMovement(Vec3.ZERO);
        var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8, 100, 6);
        var stand = EntityTypes.ARMOR_STAND.create(world, EntitySpawnReason.COMMAND);
        stand.setPos(9, 100, 6);
        world.addFreshEntity(stand);
        p.connection.handleAttack(new ServerboundAttackPacket(pig.getId()));
        dump.println("stand " + stand.isRemoved() + " " + stand.getRemainingFireTicks() + " " + pig.getRemainingFireTicks());
        list.remove(p);
    }

    static void localRain(ServerLevel world) throws Exception {
        forceArea(world, 1);
        var client = new CombatClient();
        var player = client.join(world, "Weather");
        player.setGameMode(GameType.SURVIVAL);
        player.setNoGravity(true);
        var trident = new ItemStack(Items.TRIDENT);
        trident.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.RIPTIDE), 1);
        var select = ServerLevel.class.getDeclaredMethod("findLightningTargetAround", BlockPos.class);
        select.setAccessible(true);
        world.getServer().setDifficulty(net.minecraft.world.Difficulty.NORMAL, true);
        int floor = 99;
        for (String plot : List.of("desert", "snow", "plains", "taiga", "high", "edge", "vertical", "snowline", "leaves", "glass", "fade")) {
            for (int x = 4; x <= 11; x++) {
                world.setBlockAndUpdate(new BlockPos(x, floor, 8), Blocks.AIR.defaultBlockState());
                world.setBlockAndUpdate(new BlockPos(x, floor + 6, 8), Blocks.AIR.defaultBlockState());
            }
            int y = plot.equals("high") ? 250 : plot.equals("taiga") ? 20 : 100;
            String biome = switch (plot) {
                case "desert" -> "desert";
                case "snow" -> "snowy_plains";
                case "high", "taiga", "snowline" -> "taiga";
                default -> "plains";
            };
            if (plot.equals("vertical")) y = 99;
            if (plot.equals("snowline")) {
                cmd(world, "fillbiome 0 12 0 15 64 15 taiga");
                world.setRainLevel(1);
                awaitRoofLight(world);
                y = 20;
                while (y < 60 && world.isRainingAt(new BlockPos(8, y, 8))) y++;
                if (y == 20 || y == 60) throw new IllegalStateException("No snow line");
            }
            floor = y - 1;
            cmd(world, "fillbiome 0 " + (y - 8) + " 0 15 " + (y + 8) + " 15 " + biome);
            if (plot.equals("edge")) cmd(world, "fillbiome 0 92 0 7 108 15 desert");
            if (plot.equals("vertical")) cmd(world, "fillbiome 0 88 0 15 99 15 desert");
            for (int x = 4; x <= 11; x++) {
                var p = new BlockPos(x, y, 8);
                world.setBlockAndUpdate(p.below(), Blocks.STONE.defaultBlockState());
                world.setBlockAndUpdate(p.above(5), (switch (plot) {
                    case "leaves" -> Blocks.OAK_LEAVES;
                    case "glass" -> Blocks.GLASS;
                    default -> Blocks.AIR;
                }).defaultBlockState());
            }
            awaitRoofLight(world);
            for (float level : plot.equals("fade") ? new float[]{0, 0.01f, 0.1f, 0.19f, 0.2f, 0.21f, 1, 0.21f, 0.2f, 0.19f, 0.1f, 0.01f, 0} : new float[]{1}) {
                world.setRainLevel(level);
                for (int x = plot.equals("edge") ? 4 : 8; x <= (plot.equals("edge") ? 11 : 8); x++) {
                    var p = new BlockPos(x, y, 8);
                    var feet = Vec3.atBottomCenterOf(p);
                    player.setPos(feet);
                    player.setDeltaMovement(Vec3.ZERO);
                    player.setRemainingFireTicks(99);
                    player.doTick();
                    player.setItemInHand(InteractionHand.MAIN_HAND, trident);
                    player.gameMode.useItem(player, world, trident, InteractionHand.MAIN_HAND);
                    boolean spin = player.isUsingItem();
                    player.stopUsingItem();
                    var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), x + 0.5, y, 8.5);
                    pig.setRemainingFireTicks(99);
                    pig.tick();
                    var bolt = (BlockPos) select.invoke(world, p);
                    pig.discard();
                    var arrow = new net.minecraft.world.entity.projectile.arrow.Arrow(world, x + 0.5, y + 0.2, 8.5, new ItemStack(Items.ARROW), null);
                    arrow.setRemainingFireTicks(99);
                    arrow.tick();
                    var ender = EntityTypes.ENDERMAN.create(world, EntitySpawnReason.COMMAND);
                    ender.setPos(feet);
                    ender.tick();
                    var dolphin = EntityTypes.DOLPHIN.create(world, EntitySpawnReason.COMMAND);
                    dolphin.setPos(feet);
                    dolphin.tick();
                    var wolf = EntityTypes.WOLF.create(world, EntitySpawnReason.COMMAND);
                    wolf.setPos(feet);
                    wolf.setOnGround(true);
                    wolf.tick();
                    world.setRainLevel(0);
                    wolf.setOnGround(true);
                    wolf.tick();
                    world.setRainLevel(level);
                    world.setBlockAndUpdate(p.below(), Blocks.FARMLAND.defaultBlockState());
                    var soil = world.getBlockState(p.below());
                    soil.randomTick(world, p.below(), world.getRandom());
                    int moisture = world.getBlockState(p.below()).getOptionalValue(net.minecraft.world.level.block.state.properties.BlockStateProperties.MOISTURE).orElse(0);
                    world.setBlockAndUpdate(p.below(), Blocks.CAULDRON.defaultBlockState());
                    world.getRandom().setSeed(42);
                    for (int i = 0; i < 256; i++) world.tickPrecipitation(p);
                    var basin = world.getBlockState(p.below()).getBlock();
                    world.setBlockAndUpdate(p.below(), Blocks.STONE.defaultBlockState());
                    world.setBlockAndUpdate(p.below(), Blocks.WATER.defaultBlockState());
                    player.setPos(feet.add(0, 0, -3));
                    var rod = new ItemStack(Items.FISHING_ROD);
                    player.setItemInHand(InteractionHand.MAIN_HAND, rod);
                    player.gameMode.useItem(player, world, rod, InteractionHand.MAIN_HAND);
                    var hook = player.fishing;
                    hook.setPos(feet.add(0, -0.2, 0));
                    hook.setDeltaMovement(Vec3.ZERO);
                    hook.setUUID(new UUID(0, world.getGameTime() ^ 42));
                    hook.getRandom().setSeed(42);
                    int bite = 0;
                    for (int t = 1; t <= 2400; t++) {
                        world.tickNonPassenger(hook);
                        var changes = hook.getEntityData().getNonDefaultValues();
                        if (changes != null && changes.stream().anyMatch(e -> e.id() == 9 && e.value().equals(true))) {
                            bite = t;
                            break;
                        }
                    }
                    hook.discard();
                    world.setBlockAndUpdate(p.below(), Blocks.STONE.defaultBlockState());
                    dump.printf("%s %d %d %s %s %s %b %b %b %b %b %b %s %s %d %s %s %b %s %d %d%n",
                        plot, x, y, level, world.getBiome(p).getRegisteredName(), world.getBiome(p.above()).getRegisteredName(),
                        world.isRainingAt(p), world.isRainingAt(p.above()), player.isOnFire(), pig.isOnFire(), arrow.isOnFire(), spin,
                        ender.getHealth(), saveMob(world, dolphin).get("Moistness"), moisture, BuiltInRegistries.BLOCK.getKey(basin),
                        bolt.toShortString().replace(" ", ""), world.isRainingAt(bolt), wolf.getWetShade(1), bite, world.getSeaLevel());
                }
            }
        }
        world.getServer().getPlayerList().remove(player);
    }

    static void burning(ServerLevel world) throws Exception {
        forceArea(world, 0);
        cmd(world, "fillbiome 0 92 0 15 108 15 plains");
        var p = new CombatClient().join(world, "Alice");
        p.setNoGravity(true);
        p.getAttribute(Attributes.MAX_HEALTH).setBaseValue(100);
        world.getGameRules().set(GameRules.NATURAL_HEALTH_REGENERATION, false, world.getServer());
        var at = new BlockPos(8, 100, 8);
        for (var block : List.of(Blocks.LAVA, Blocks.FIRE, Blocks.SOUL_FIRE)) {
            for (var mode : List.of("plain", "resist", "creative", "armour", "water", "rain", "snow", "active")) {
                p.setGameMode(mode.equals("creative") ? GameType.CREATIVE : GameType.SURVIVAL);
                var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 12.5, 100, 8.5);
                pig.setNoAi(!mode.equals("active"));
                pig.setNoGravity(true);
                pig.getAttribute(Attributes.MAX_HEALTH).setBaseValue(100);
                for (var body : List.of(p, pig)) {
                    body.clearFire();
                    body.setHealth(100);
                    body.removeAllEffects();
                    if (mode.equals("resist")) body.addEffect(new MobEffectInstance(MobEffects.FIRE_RESISTANCE, 200));
                    var armour = new ItemStack(Items.IRON_HELMET);
                    armour.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.FIRE_PROTECTION), 4);
                    body.setItemSlot(EquipmentSlot.HEAD, mode.equals("armour") ? armour : ItemStack.EMPTY);
                }
                for (int t = -21; t <= 104; t++) {
                    if (t == -21 || t == 1 || t == 81) {
                        var cell = t == 1 ? block : t != 81 ? Blocks.AIR : switch (mode) {
                            case "water" -> Blocks.WATER;
                            case "snow" -> Blocks.POWDER_SNOW;
                            default -> Blocks.AIR;
                        };
                        world.setRainLevel(t == 81 && mode.equals("rain") ? 1 : 0);
                        for (var pos : List.of(at, at.east(4))) {
                            world.setBlock(pos.below(), Blocks.SOUL_SOIL.defaultBlockState(), 2);
                            world.setBlock(pos, cell.defaultBlockState(), 2);
                        }
                    }
                    if (t == 85) p.removeEffect(MobEffects.FIRE_RESISTANCE);
                    if (t == 81 && mode.equals("rain") && !world.isRainingAt(at)) throw new IllegalStateException("dry plot");
                    pig.setDeltaMovement(Vec3.ZERO);
                    p.setPos(8.5, 100, 8.5);
                    pig.setPos(12.5, 100, 8.5);
                    p.tick();
                    p.doTick();
                    world.tickNonPassenger(pig);
                    if (t >= 0) dump.printf("%s %s %d %d %b %s %d %b %s%n",
                        BuiltInRegistries.BLOCK.getKey(block).getPath(), mode, t,
                        p.getRemainingFireTicks(), flames(p), p.getHealth(),
                        pig.getRemainingFireTicks(), flames(pig), pig.getHealth());
                }
                pig.discard();
            }
        }
        world.getServer().getPlayerList().remove(p);
    }

    static String exact(Vec3 v) {
        return v.x + "," + v.y + "," + v.z;
    }

    record HitViewer(List<String> seen, boolean watching) implements ServerEntity.Synchronizer {
        public void sendToTrackingPlayers(Packet<? super ClientGamePacketListener> packet) {
            if (watching && packet instanceof ClientboundSetEntityMotionPacket p) seen.add("peer:" + exact(p.movement()));
        }

        public void sendToTrackingPlayersAndSelf(Packet<? super ClientGamePacketListener> packet) {
            if (packet instanceof ClientboundSetEntityMotionPacket p) seen.add("both:" + exact(p.movement()));
        }

        public void sendToTrackingPlayersFiltered(Packet<? super ClientGamePacketListener> packet,
                java.util.function.Predicate<ServerPlayer> filter) {
            sendToTrackingPlayers(packet);
        }
    }

    static void arrowHit(ServerLevel world, ServerPlayer a, ServerPlayer b) {
        var arrow = EntityTypes.ARROW.create(world, EntitySpawnReason.COMMAND);
        arrow.setPos(9, 101, 5);
        arrow.setDeltaMovement(0, 0, 1);
        arrow.setOwner(a);
        b.hurtServer(world, world.damageSources().arrow(arrow, a), 6);
    }

    static void blastWall(ServerLevel world, net.minecraft.world.level.block.Block block) {
        for (int x = 8; x <= 9; x++) for (int y = 100; y <= 102; y++)
            world.setBlock(new BlockPos(x, y, 5), block.defaultBlockState(), 2);
    }

    static void hitMotion(ServerLevel world, boolean tracking) throws Exception {
        forceArea(world, 0);
        pushFloor(world, false);
        var attacker = new CombatClient();
        var defender = new CombatClient();
        var a = attacker.join(world, "Alice");
        var b = defender.join(world, "Bob");
        for (var p : List.of(a, b)) {
            p.setGameMode(GameType.SURVIVAL);
            p.getAttribute(Attributes.MAX_HEALTH).setBaseValue(100);
        }
        var spikes = new ItemStack(Items.IRON_CHESTPLATE);
        spikes.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.THORNS), 10);
        attacker.preciseMotion = defender.preciseMotion = tracking;
        if (tracking && defender.correction != null) {
            var packet = defender.correction;
            var pos = packet.change().position();
            b.connection.handleAcceptTeleportPacket(new ServerboundAcceptTeleportationPacket(
                packet.id(), pos.x, pos.y, pos.z, 0, 0));
        }
        var cases = new ArrayList<>(List.of("direct", "sweep", "smash", "arrow", "blast", "thorns"));
        if (tracking) cases.addAll(List.of("sprint", "enchanted", "partial", "immune", "axe", "weaker",
            "stronger", "again", "zombie", "ravager", "trident", "snowball", "wind", "jab", "charge", "move", "drift", "ride",
            "arrowFirst", "swordFirst", "blastShield", "blastCreative", "blastWall", "blastResistance",
            "teleport", "dimension"));
        for (String hit : cases) {
            var poses = switch (hit) {
                case "arrowFirst", "swordFirst" -> List.of("watched", "alone");
                case "teleport", "dimension", "blastShield", "blastCreative", "blastWall", "blastResistance" -> List.of("running");
                case "arrow", "zombie", "sweep", "thorns" -> tracking
                    ? List.of("still", "running", "air", "resistant") : List.of("still", "running", "air");
                case "move" -> List.of("walk", "sprint", "jump", "fall", "sprintJump");
                case "drift" -> List.of("tiny", "diagonal", "mixed", "edge", "below");
                default -> List.of("still", "running", "air");
            };
            for (String pose : poses) {
                boolean thorns = hit.equals("thorns"), smash = hit.equals("smash");
                var victim = thorns ? a : b;
                var client = thorns ? attacker : defender;
                boolean shield = hit.equals("axe") || hit.equals("blastShield");
                b.setGameMode(hit.equals("blastCreative") ? GameType.CREATIVE : GameType.SURVIVAL);
                b.getAbilities().flying = false;
                b.removeEffect(MobEffects.RESISTANCE);
                if (hit.equals("blastResistance")) b.addEffect(new MobEffectInstance(MobEffects.RESISTANCE, 200, 4));
                a.stopUsingItem();
                b.stopUsingItem();
                var weapon = new ItemStack(switch (hit) {
                    case "smash" -> Items.MACE;
                    case "axe" -> Items.DIAMOND_AXE;
                    case "jab", "charge" -> Items.IRON_SPEAR;
                    default -> Items.DIAMOND_SWORD;
                });
                if (hit.equals("enchanted")) weapon.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT)
                    .getOrThrow(Enchantments.KNOCKBACK), 2);
                a.setItemSlot(EquipmentSlot.MAINHAND, weapon);
                b.setItemSlot(EquipmentSlot.FEET, hit.equals("partial") ? new ItemStack(Items.NETHERITE_BOOTS) : ItemStack.EMPTY);
                for (var p : List.of(a, b)) p.getAttribute(Attributes.KNOCKBACK_RESISTANCE)
                    .setBaseValue(p == victim && (hit.equals("immune") || pose.equals("resistant")) ? 1 : 0);
                b.setItemSlot(EquipmentSlot.OFFHAND, shield ? new ItemStack(Items.SHIELD) : ItemStack.EMPTY);
                b.setItemSlot(EquipmentSlot.CHEST, thorns ? spikes.copy() : ItemStack.EMPTY);
                for (int i = 0; i < (shield ? 120 : 40); i++) {
                    a.setPos(8, 100, 4);
                    b.setPos(9, 100, 6);
                    if (shield) b.setYRot(180);
                    if (shield && i == 110) b.startUsingItem(InteractionHand.OFF_HAND);
                    a.tick(); a.doTick(); b.tick(); b.doTick();
                }
                for (var p : List.of(a, b)) {
                    p.setHealth(100);
                    p.setOnGround(true);
                    p.setDeltaMovement(Vec3.ZERO);
                    p.setKnownMovement(Vec3.ZERO);
                    p.setSprinting(false);
                    p.setYRot(0);
                    p.setXRot(0);
                    p.fallDistance = 0;
                }
                if (smash) { a.setOnGround(false); a.fallDistance = 5; }
                if (pose.equals("air")) { victim.setOnGround(false); victim.setPos(victim.position().add(0, 0.5, 0)); }
                victim.setSprinting(pose.equals("running"));
                var speed = switch (pose) {
                    case "tiny" -> new Vec3(0.001, 0, 0);
                    case "diagonal" -> new Vec3(0.0025, 0, 0.0025);
                    case "mixed" -> new Vec3(0.001, 0, 0.004);
                    case "edge" -> new Vec3(0.003, 0, 0);
                    case "below" -> new Vec3(0.00299, 0, 0);
                    case "running", "watched", "alone", "resistant" -> new Vec3(0.28, 0, 0);
                    case "air" -> new Vec3(0.1, -0.2, 0);
                    default -> Vec3.ZERO;
                };
                victim.setKnownMovement(speed);
                victim.setDeltaMovement(speed);
                if (hit.equals("drift")) {
                    b.tick(); b.doTick();
                    b.setPos(9, 100, 6);
                }
                if (hit.equals("move")) {
                    b.setSprinting(pose.startsWith("sprint"));
                    b.setOldPosAndRot();
                    double[] heights = {0, 0, 0.42, 0.7532, 1.00134, 1.16611, 1.24919, 1.2522, 1.17676, 1.02442};
                    int end = switch (pose) { case "fall" -> 9; case "jump", "sprintJump" -> 2; default -> 1; };
                    for (int i = 0; i <= end; i++) {
                        b.tick();
                        b.connection.tick();
                        double x = 9 + (i - end) * (b.isSprinting() ? 0.28 : 0.21);
                        b.connection.handleMovePlayer(new ServerboundMovePlayerPacket.Pos(x, 100 + heights[i], 6, i < 2, false));
                        b.connection.handleClientTickEnd(ServerboundClientTickEndPacket.INSTANCE);
                        if (b.getX() != x || b.getY() != 100 + heights[i]) throw new IllegalStateException("move rejected " + pose + i + " " + b.position() + " " + x);
                    }
                }
                if (hit.equals("sprint")) a.setSprinting(true);
                if (shield) { b.setYRot(180); b.setYHeadRot(180); }
                if (hit.equals("jab") || hit.equals("charge")) b.setPos(8, b.getY(), 7);
                var mount = hit.equals("ride") ? placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 9, 100, 6) : null;
                if (mount != null) {
                    if (!b.startRiding(mount, true, false)) throw new IllegalStateException("ride");
                    b.setDeltaMovement(speed);
                }
                var seen = new ArrayList<String>();
                var tracker = new ServerEntity(world, victim, net.minecraft.world.entity.UpdateInterval.periodic(2),
                    victim.getType().trackDeltas(), new HitViewer(seen, !pose.equals("alone")));
                if (tracking) {
                    tracker.sendChanges();
                    if (shield && !b.isBlocking()) throw new IllegalStateException("shield " + pose);
                }
                if (List.of("weaker", "stronger", "again").contains(hit)) {
                    b.hurtServer(world, world.damageSources().playerAttack(a), hit.equals("stronger") ? 2 : 9);
                    tracker.sendChanges();
                    for (int k = 0; k < (hit.equals("again") ? 11 : 1); k++) {
                        b.tick(); b.doTick();
                        b.setPos(9, b.getY(), 6);
                    }
                }
                seen.clear();
                client.drain();
                for (int t = -1; t <= (tracking ? 0 : 4); t++) {
                    if (t == 0) switch (hit) {
                        case "blastCreative", "blastShield", "blastWall", "blastResistance" -> {
                            if (hit.equals("blastWall")) blastWall(world, Blocks.STONE);
                            world.explode(hit.equals("blastShield") ? new PrimedTnt(world, 9, 101, 4, null) : null, 9, 101, 4, 2, net.minecraft.world.level.Level.ExplosionInteraction.NONE);
                            if (hit.equals("blastWall")) blastWall(world, Blocks.AIR);
                        }
                        case "arrowFirst", "swordFirst", "teleport", "dimension" -> {
                            a.setSprinting(true);
                            if (hit.equals("swordFirst")) a.connection.handleAttack(new ServerboundAttackPacket(b.getId()));
                            arrowHit(world, a, b);
                            if (hit.equals("arrowFirst")) a.connection.handleAttack(new ServerboundAttackPacket(b.getId()));
                            boolean cross = hit.equals("dimension");
                            if (cross || hit.equals("teleport")) {
                                var server = world.getServer();
                                String prefix = cross ? "execute in minecraft:the_nether run " : "";
                                server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), prefix + "tp Bob 11.0 100 6.0");
                                if (b.getX() != 11 || (b.level() != world) != cross) throw new IllegalStateException(hit);
                                if (cross) tracker = new ServerEntity(b.level(), b, net.minecraft.world.entity.UpdateInterval.periodic(2),
                                    b.getType().trackDeltas(), new HitViewer(seen, false));
                            }
                        }
                        case "jab" -> a.connection.handlePlayerAction(new ServerboundPlayerActionPacket(
                            ServerboundPlayerActionPacket.Action.STAB, BlockPos.ZERO, net.minecraft.core.Direction.DOWN));
                        case "charge" -> {
                            a.startUsingItem(InteractionHand.MAIN_HAND);
                            for (int i = 0; i < 20 && b.getHealth() == 100; i++) {
                                a.setPos(8, 100, 4);
                                a.setKnownMovement(new Vec3(0, 0, 0.6));
                                a.tick(); a.doTick();
                            }
                        }
                        case "zombie", "ravager" -> {
                            var mob = hit.equals("zombie") ? EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND)
                                : EntityTypes.RAVAGER.create(world, EntitySpawnReason.COMMAND);
                            mob.setPos(8, 100, 4);
                            mob.setYRot(0);
                            mob.doHurtTarget(world, b);
                            mob.discard();
                        }
                        case "trident", "snowball", "wind" -> {
                            var shot = switch (hit) {
                                case "trident" -> EntityTypes.TRIDENT.create(world, EntitySpawnReason.COMMAND);
                                case "snowball" -> EntityTypes.SNOWBALL.create(world, EntitySpawnReason.COMMAND);
                                default -> EntityTypes.WIND_CHARGE.create(world, EntitySpawnReason.COMMAND);
                            };
                            shot.setOwner(a);
                            shot.setPos(9, 101, 5);
                            shot.setDeltaMovement(0, 0, 1);
                            world.addFreshEntity(shot);
                            shot.tick();
                            shot.discard();
                        }
                        case "blast" -> world.explode(null, 9, 101, 4, 2, net.minecraft.world.level.Level.ExplosionInteraction.NONE);
                        case "arrow" -> arrowHit(world, a, b);
                        case "sweep" -> {
                            var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8, 100, 6);
                            a.connection.handleAttack(new ServerboundAttackPacket(pig.getId()));
                            pig.discard();
                        }
                        default -> a.connection.handleAttack(new ServerboundAttackPacket(b.getId()));
                    }
                    if (t > 0) { victim.tick(); victim.doTick(); }
                    var events = client.drain();
                    if (tracking && t >= 0) {
                        tracker.sendChanges();
                        var spawn = (ClientboundAddEntityPacket) victim.getAddEntityPacket(tracker);
                        seen.add("spawn:" + exact(spawn.getMovement()));
                    }
                    dump.printf("%s %s %d %s %s %s%s%n", hit, pose, t, victim.getHealth(),
                        tracking ? exact(victim.getDeltaMovement()) : vector(victim.getDeltaMovement()),
                        events, tracking ? " " + (seen.isEmpty() ? "-" : String.join("/", seen)) : "");
                    seen.clear();
                }
                if (mount != null) { b.stopRiding(); mount.discard(); }
            }
        }
        world.getServer().getPlayerList().remove(a);
        world.getServer().getPlayerList().remove(b);
    }

    static void sweeps(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var a = new CombatClient().join(world, "Alice");
        var observer = new CombatClient();
        var b = observer.join(world, "Bob");
        var registry = world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT);
        var spikes = new ItemStack(Items.IRON_CHESTPLATE);
        spikes.enchant(registry.getOrThrow(Enchantments.THORNS), 10);
        for (var player : List.of(a, b)) {
            player.setGameMode(GameType.SURVIVAL);
            player.setNoGravity(true);
            player.getAttribute(Attributes.MAX_HEALTH).setBaseValue(100);
        }
        for (var test : List.of("sharp", "smite", "bane", "impaling", "edge", "all", "partial", "weak", "critical", "effects", "thorns", "player")) {
            var sword = new ItemStack(Items.DIAMOND_SWORD);
            boolean all = !List.of("sharp", "smite", "bane", "impaling", "edge", "effects", "thorns").contains(test);
            if (all || test.equals("sharp")) sword.enchant(registry.getOrThrow(Enchantments.SHARPNESS), 5);
            if (all || test.equals("smite")) sword.enchant(registry.getOrThrow(Enchantments.SMITE), 5);
            if (all || test.equals("bane")) sword.enchant(registry.getOrThrow(Enchantments.BANE_OF_ARTHROPODS), 5);
            if (all || test.equals("impaling")) sword.enchant(registry.getOrThrow(Enchantments.IMPALING), 5);
            if (all || test.equals("edge")) sword.enchant(registry.getOrThrow(Enchantments.SWEEPING_EDGE), 3);
            if (test.equals("effects")) {
                sword.enchant(registry.getOrThrow(Enchantments.KNOCKBACK), 2);
                sword.enchant(registry.getOrThrow(Enchantments.FIRE_ASPECT), 2);
            }
            a.setItemSlot(EquipmentSlot.MAINHAND, sword);
            b.clearFire();
            int ticks = test.equals("partial") ? 11 : test.equals("weak") ? 9 : 20;
            for (int i = 0; i < 30; i++) {
                a.setPos(8, 100, 4);
                b.setPos(9, 100, 6);
                a.setDeltaMovement(Vec3.ZERO);
                b.setDeltaMovement(Vec3.ZERO);
                a.tick(); a.doTick(); b.tick(); b.doTick();
                if (i == 29 - ticks) a.resetAttackStrengthTicker();
            }
            var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8, 100, 6);
            var skeleton = placeMob(world, EntityTypes.SKELETON.create(world, EntitySpawnReason.COMMAND), 7, 100, 6);
            var spider = placeMob(world, EntityTypes.SPIDER.create(world, EntitySpawnReason.COMMAND), 8, 100, 6.8);
            var fish = placeMob(world, EntityTypes.COD.create(world, EntitySpawnReason.COMMAND), 8, 100, 5.2);
            var targets = List.of(pig, skeleton, spider, fish, b);
            for (var target : targets) {
                target.getAttribute(Attributes.MAX_HEALTH).setBaseValue(100);
                target.setHealth(100);
                target.setDeltaMovement(Vec3.ZERO);
                target.setOnGround(true);
                target.clearFire();
            }
            if (test.equals("thorns")) skeleton.setItemSlot(EquipmentSlot.CHEST, spikes.copy());
            a.setPos(8, 100, 4);
            b.setPos(9, 100, 6);
            a.setHealth(100);
            a.setOnGround(!test.equals("critical"));
            a.fallDistance = test.equals("critical") ? 1 : 0;
            a.setKnownMovement(Vec3.ZERO);
            a.setYRot(0);
            a.setXRot(0);
            observer.drain();
            a.connection.handleAttack(new ServerboundAttackPacket((test.equals("player") ? b : pig).getId()));
            dump.printf("%s %d %s %b", test, ticks, stackBytes(world, sword), a.getHealth() < 100);
            for (var target : targets) dump.printf(" %s %s %s", target.getHealth(), target.getRemainingFireTicks(), vector(target.getDeltaMovement()));
            // A direct hit can send a velocity then restore the server's old one.
            var sent = observer.events.stream().filter(event -> event.startsWith("motion:")).toList();
            dump.println(" " + (sent.isEmpty() ? "-" : String.join("/", sent)));
            for (var mob : List.of(pig, skeleton, spider, fish)) mob.discard();
        }
        world.getServer().getPlayerList().remove(a);
        world.getServer().getPlayerList().remove(b);
    }

    static void playerFields(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var p = new CombatClient().join(world, "Alice");
        p.setGameMode(GameType.SURVIVAL);
        p.setPos(8, 100, 8);
        p.tick();
        p.doTick();
        for (var state : List.of("rest", "glide", "sleep", "ride", "burn")) {
            switch (state) {
                case "glide" -> {
                    p.setItemSlot(EquipmentSlot.CHEST, new ItemStack(Items.ELYTRA));
                    p.startFallFlying();
                }
                case "sleep" -> {
                    p.stopFallFlying();
                    p.setItemSlot(EquipmentSlot.CHEST, ItemStack.EMPTY);
                    var pos = new BlockPos(8, 100, 8);
                    cmd(world, "time set midnight");
                    cmd(world, "setblock 8 100 8 red_bed[facing=south,part=head] strict");
                    cmd(world, "setblock 8 100 7 red_bed[facing=south,part=foot] strict");
                    p.startSleeping(pos);
                    if (!p.isSleeping()) throw new IllegalStateException("awake");
                }
                case "ride" -> {
                    p.stopSleeping();
                    var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8, 100, 8);
                    if (!p.startRiding(pig, true, false)) throw new IllegalStateException("ride");
                }
                case "burn" -> {
                    p.stopRiding();
                    p.setRemainingFireTicks(80);
                    p.setPortalCooldown(17);
                }
            }
            var out = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
            p.saveWithoutId(out);
            dump.println(state + " " + out.buildResult());
        }
        world.getServer().getPlayerList().remove(p);
    }

    static void combat(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.NATURAL_HEALTH_REGENERATION, false, server);
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 0);
        var left = new CombatClient();
        var right = new CombatClient();
        var a = left.join(world, "Alice");
        var b = right.join(world, "Bob");
        a.setNoGravity(true);
        b.setNoGravity(true);
        b.getAttribute(Attributes.MAX_HEALTH).setBaseValue(100);
        server.setDifficulty(Difficulty.NORMAL, true);
        var enchantments = world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT);
        var team = world.getScoreboard().addPlayerTeam("test");
        for (String name : List.of(
                "sword", "moving", "sweep", "sprintSweep", "breach", "unarmouredBreach", "density", "densityShort", "sword9", "sword10", "sword11", "sword12", "weak", "repeat",
                "sprint", "sprintWeak", "crit", "mob", "near", "far", "arrow", "arrowBlock", "arrowPvp",
                "pvp", "friends", "team", "early", "front", "back", "side", "main", "broken", "axe",
                "axeWeak", "fist", "armour", "armourSwap", "swap", "shieldAgain",
                "customAxe", "customSide", "customPartial", "customQuarter", "customPartialAxe",
                "jab", "jabPvp", "jabNear", "jabFar", "jabEdge", "jabClose", "jabWeak", "stabBlock", "spearMob",
                "charge", "slow", "ride", "towards", "away", "glance", "fast", "rider", "barely", "lateral",
                "chargeBlock", "chargePvp", "chargeLate", "charge14", "charge148", "charge149",
                "charge238", "charge239", "chargeSlow", "chargeExact", "chargeHigh", "chargeMiddle",
                "smash", "short", "mace5", "mace6", "heavy", "long", "air", "smashWeak", "smashBlock",
                "wind1", "wind2", "wind3", "windLow", "windShort", "windBlock", "tnt", "tntBack",
                "jabReady", "jabEarly", "gate95", "gate96", "magicArmour", "magicKill", "zombieMagic", "jabStick", "jabStickWeak", "jabRemoved",
                "ordinarySpear", "jabNoRange", "jabNoType", "jabNoMinimumWeak", "chargeRemoved",
                "chargeStick", "chargeStill", "chargeHalf", "chargeOff", "jabOff", "jabShort", "jabLong", "jabCreativeShort",
                "jabCreativeLong", "rangeShort", "rangeLong", "rangeCreativeLong",
                "jabFull", "rangeEdge", "rangeOver", "chargeSpearOff", "jabNoPush", "chargeEmpty", "chargeMagic",
                "namedMagic", "namedCactus", "namedBed", "typedArrow", "magicThorns", "mobThorns", "cactusBlock",
                "chargeBreachOff", "chargeBothOff", "chargeKillOff", "chargeKillBothOff",
                "zombie", "zombieAxe", "named", "namedFall", "kill")) {
            if (b.isDeadOrDying()) {
                server.getPlayerList().remove(b);
                right = new CombatClient();
                b = right.join(world, "Bob");
                b.setNoGravity(true);
                b.getAttribute(Attributes.MAX_HEALTH).setBaseValue(100);
            }
            boolean zombie = name.startsWith("zombie");
            boolean tnt = name.startsWith("tnt");
            boolean wind = name.startsWith("wind");
            boolean spear = name.equals("spearMob") || name.startsWith("jab") || name.equals("stabBlock");
            boolean kinetic = name.startsWith("charge") || List.of("slow", "ride", "towards", "away",
                "glance", "fast", "rider", "barely", "lateral").contains(name);
            boolean mace = wind || name.startsWith("density") || name.endsWith("Breach") || name.equals("breach") || name.startsWith("mace") || name.startsWith("smash") ||
                List.of("short", "heavy", "long", "air").contains(name);
            boolean block = name.startsWith("custom") || tnt || zombie || name.endsWith("Block") || List.of("early", "front", "back", "side", "main",
                "broken", "axe", "fist", "swap", "axeWeak", "shieldAgain").contains(name);
            int recharge = name.matches("sword[0-9]+") ? Integer.parseInt(name.substring(5)) :
                name.equals("weak") || name.endsWith("Weak") ? 0 : 80;
            boolean allies = name.equals("friends") || name.equals("team");
            world.getGameRules().set(GameRules.PVP, !name.equals("pvp") && !name.endsWith("Pvp"), server);
            if (allies) {
                team.setAllowFriendlyFire(name.equals("team"));
                world.getScoreboard().addPlayerToTeam("Alice", team);
                world.getScoreboard().addPlayerToTeam("Bob", team);
            } else if (world.getScoreboard().getPlayersTeam("Alice") != null) {
                world.getScoreboard().removePlayerFromTeam("Alice", team);
                world.getScoreboard().removePlayerFromTeam("Bob", team);
            }
            double distance = switch (name) {
                case "tnt", "tntBack" -> 11.5;
                case "near" -> 6.29;
                case "far" -> 6.31;
                case "jabNear" -> 1.5;
                case "jabFar" -> 5.0;
                case "jabEdge" -> 4.8;
                case "jabClose" -> 2.0;
                default -> spear || kinetic ? 3.0 : 2.0;
            };
            boolean axe = name.startsWith("axe") || name.startsWith("custom") && name.endsWith("Axe");
            var item = spear || kinetic ? Items.IRON_SPEAR : mace ? Items.MACE :
                axe ? Items.IRON_AXE : name.equals("fist") ? Items.AIR : Items.IRON_SWORD;
            String spec = switch (name) {
                case "namedCactus" -> "iron_sword,components:{damage_type:cactus}";
                case "namedBed" -> "iron_sword,components:{damage_type:bad_respawn_point}";
                case "typedArrow" -> "iron_sword,components:{damage_type:arrow,enchantments:{breach:4}}";
                case "cactusBlock" -> "iron_axe,components:{damage_type:cactus}";
                case "chargeBreachOff", "chargeBothOff", "chargeKillOff", "chargeKillBothOff" ->
                    "iron_spear,components:{custom_name:'Lance',enchantments:{breach:4,looting:50}}";
                case "namedMagic", "magicThorns", "mobThorns", "magicArmour", "magicKill", "zombieMagic" -> "iron_sword,components:{damage_type:'minecraft:magic'}";
                case "jabStick", "jabStickWeak", "jabOff" -> "stick,components:{piercing_weapon:{}}";
                case "chargeStick", "chargeStill", "chargeHalf", "chargeOff" -> "stick,components:{kinetic_weapon:{delay_ticks:1,damage_conditions:{max_duration_ticks:20}}}";
                case "jabRemoved", "ordinarySpear" -> "iron_spear,components:{'!piercing_weapon':{}}";
                case "chargeRemoved" -> "iron_spear,components:{'!kinetic_weapon':{}}";
                case "jabNoRange" -> "iron_spear,components:{'!attack_range':{}}";
                case "jabNoType" -> "iron_spear,components:{'!damage_type':{}}";
                case "jabNoMinimumWeak" -> "iron_spear,components:{'!minimum_attack_charge':{}}";
                case "jabShort", "jabLong", "jabCreativeShort", "jabCreativeLong" ->
                    "iron_spear,components:{attack_range:{min_reach:3,max_reach:7,min_creative_reach:4,max_creative_reach:9}}";
                case "rangeShort", "rangeLong", "rangeCreativeLong" ->
                    "iron_sword,components:{attack_range:{min_reach:3,max_reach:7,min_creative_reach:4,max_creative_reach:9}}";
                case "rangeEdge", "rangeOver" -> "iron_sword,components:{attack_range:{max_reach:7}}";
                case "jabFull" -> "stick,components:{piercing_weapon:{},minimum_attack_charge:1.0}";
                case "jabNoPush" -> "stick,components:{piercing_weapon:{deals_knockback:false}}";
                case "chargeEmpty" -> "stick,components:{kinetic_weapon:{}}";
                case "chargeMagic" -> "stick,components:{kinetic_weapon:{damage_conditions:{max_duration_ticks:20}},damage_type:magic}";
                case "gate95", "gate96" -> "iron_sword,components:{minimum_attack_charge:0." + name.substring(4) + "}";
                default -> null;
            };
            var weapon = spec == null ? new ItemStack(item) : ItemStack.CODEC.parse(
                world.registryAccess().createSerializationContext(net.minecraft.nbt.NbtOps.INSTANCE),
                net.minecraft.nbt.TagParser.parseCompoundFully("{id:" + spec + "}")).getOrThrow();
            boolean off = name.endsWith("Off");
            a.setGameMode(name.contains("Creative") ? GameType.CREATIVE : GameType.SURVIVAL);
            if (name.startsWith("gate")) recharge = 7;
            if (name.equals("jabEarly")) recharge = 13;
            if (name.equals("jabReady")) recharge = 14;
            if (name.equals("jabFull")) recharge = 0;
            if (name.equals("rangeEdge")) distance = 10.59;
            if (name.equals("rangeOver")) distance = 10.61;
            if (name.endsWith("Short") && spear) distance = name.contains("Creative") ? 3 : 2;
            if (name.endsWith("Long")) distance = name.contains("Creative") ? 8.5 : 6.8;
            if (name.equals("jabNoRange")) distance = 1.5;
            if (name.equals("sweep") || name.equals("sprintSweep")) weapon.enchant(enchantments.getOrThrow(Enchantments.SWEEPING_EDGE), 3);
            if (name.equals("breach") || name.equals("unarmouredBreach")) weapon.enchant(enchantments.getOrThrow(Enchantments.BREACH), 4);
            if (name.startsWith("density")) weapon.enchant(enchantments.getOrThrow(Enchantments.DENSITY), 3);
            if (wind) weapon.enchant(enchantments.getOrThrow(Enchantments.WIND_BURST),
                name.equals("wind2") ? 2 : name.equals("wind3") ? 3 : 1);
            if (name.startsWith("named")) weapon.set(DataComponents.CUSTOM_NAME, Component.literal("Excalibur"));
            a.setItemSlot(EquipmentSlot.MAINHAND, off ? ItemStack.EMPTY : weapon);
            a.setItemSlot(EquipmentSlot.OFFHAND, off ? weapon : ItemStack.EMPTY);
            if (name.endsWith("BothOff")) {
                var other = new ItemStack(Items.IRON_SWORD);
                other.set(DataComponents.CUSTOM_NAME, Component.literal("Other"));
                other.enchant(enchantments.getOrThrow(Enchantments.LOOTING), 10);
                a.setItemSlot(EquipmentSlot.MAINHAND, other);
            }
            if (name.endsWith("Thorns")) a.addEffect(new MobEffectInstance(MobEffects.RESISTANCE, 200, 4));
            else a.removeEffect(MobEffects.RESISTANCE);
            b.getCooldowns().removeCooldown(Identifier.parse("shield"));
            b.getCooldowns().removeCooldown(Identifier.parse("iron_sword"));
            b.setItemSlot(EquipmentSlot.MAINHAND, ItemStack.EMPTY);
            b.setItemSlot(EquipmentSlot.OFFHAND, ItemStack.EMPTY);
            b.setItemSlot(EquipmentSlot.CHEST, ItemStack.EMPTY);
            var shield = new ItemStack(Items.SHIELD);
            if (name.startsWith("custom")) {
                var key = DataComponents.BLOCKS_ATTACKS;
                var config = shield.get(key);
                var reduction = new BlocksAttacks.DamageReduction(
                    45, Optional.empty(), 0, name.startsWith("customPartial") ? 0.5f : name.equals("customQuarter") ? 0.25f : 1);
                shield = new ItemStack(Items.IRON_SWORD);
                shield.set(key, new BlocksAttacks(config.blockDelaySeconds(),
                    0.5f, List.of(reduction), config.itemDamage(), config.bypassedBy(), config.blockSound(), config.disableSound()));
            }
            if (name.equals("broken")) shield.setDamageValue(335);
            boolean main = name.equals("main");
            if (block) b.setItemSlot(main ? EquipmentSlot.MAINHAND : EquipmentSlot.OFFHAND, shield);
            boolean armoured = List.of("armour", "magicArmour", "breach", "typedArrow", "magicThorns", "chargeBreachOff", "chargeBothOff").contains(name);
            var spikes = new ItemStack(Items.IRON_CHESTPLATE);
            spikes.enchant(enchantments.getOrThrow(Enchantments.THORNS), 10);
            if (name.equals("magicThorns")) b.setItemSlot(EquipmentSlot.CHEST, spikes);
            else if (armoured) b.setItemSlot(EquipmentSlot.CHEST, new ItemStack(Items.IRON_CHESTPLATE));
            b.setHealth(name.startsWith("chargeKill") || List.of("namedMagic", "namedCactus", "namedBed").contains(name) || name.equals("magicKill") || name.equals("kill") || name.equals("named") ? 1 : mace || kinetic || tnt ? 100 : 20);
            a.setHealth(20);
            a.setOnGround(true);
            b.setOnGround(true);
            a.setSprinting(false);
            a.setKnownMovement(Vec3.ZERO);
            b.setKnownMovement(Vec3.ZERO);
            for (int i = 0; i < 80; ++i) {
                a.setPos(8, 100, 4);
                a.setDeltaMovement(Vec3.ZERO);
                b.setDeltaMovement(Vec3.ZERO);
                b.setPos(8, 100, 4 + distance);
                a.setYRot(0);
                a.setXRot(0);
                b.setYRot(switch (name) {
                    case "back", "tntBack" -> 0;
                    case "side" -> 90;
                    case "customSide" -> 120;
                    default -> 180;
                });
                a.tick();
                b.tick();
                a.doTick();
                b.doTick();
                if (block && i == (name.equals("early") ? 75 : 74)) b.startUsingItem(main ? InteractionHand.MAIN_HAND : InteractionHand.OFF_HAND);
                if (79 - i == recharge) a.resetAttackStrengthTicker();
            }
            if (name.equals("armourSwap")) b.setItemSlot(EquipmentSlot.CHEST, new ItemStack(Items.IRON_CHESTPLATE));
            if (name.equals("swap")) b.setItemSlot(EquipmentSlot.OFFHAND, ItemStack.EMPTY);
            if (name.startsWith("sprint")) a.setSprinting(true);
            if (name.equals("moving")) a.setKnownMovement(new Vec3(0, 0, 0.3));
            Mob mob = zombie
                ? placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 8, 100, 5)
                : placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 9, 100, tnt ? 4 : 6);
            if (zombie) {
                mob.setNoAi(true);
                if (name.equals("zombieMagic")) mob.setItemSlot(EquipmentSlot.MAINHAND, weapon.copy());
                if (name.equals("zombieAxe")) mob.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.IRON_AXE));
                mob.tick(); // Apply equipment attributes before the attack.
                mob.setDeltaMovement(Vec3.ZERO);
            }
            if (name.equals("mobThorns")) mob.setItemSlot(EquipmentSlot.CHEST, spikes);
            if (name.equals("mob") || name.equals("mobThorns")) b.setPos(8, 100, 12);
            if (name.equals("spearMob")) mob.setPos(8, 101, 8);
            mob.setOnGround(true);
            a.setDeltaMovement(Vec3.ZERO);
            b.setDeltaMovement(Vec3.ZERO);
            a.fallDistance = switch (name) {
                case "mace5" -> 5;
                case "mace6" -> 6;
                case "windLow" -> 1.49;
                case "short", "windShort", "densityShort" -> 1.5;
                case "crit" -> 1;
                case "heavy" -> 8;
                case "long" -> 13;
                default -> mace ? 2 : 0;
            };
            a.setOnGround(a.fallDistance == 0);
            b.setOnGround(!name.equals("air"));
            // No entity tracker runs between cases to consume pending impulses.
            a.syncVelocity = false;
            b.syncVelocity = false;
            left.drain();
            right.drain();
            if (name.equals("ride")) {
                mob.setPos(8, 99, 4);
                a.startRiding(mob, true, false);
                mob.setDeltaMovement(0, 0, 0.6);
                mob.setYRot(0);
                mob.setYBodyRot(0);
            }
            if (name.equals("rider")) {
                mob.setPos(8, 99, 7);
                b.startRiding(mob, true, false);
            }
            dump.printf("setup %s %s %s %s %s %s %s %s %s %s %s %s %s %s %s %s %s %s %s %s %s %s%n",
                name, stackBytes(world, weapon), b.getZ(), b.getYRot(), b.getHealth(),
                vector(mob.position()), a.fallDistance, vector(a.getKnownMovement()), a.isSprinting(),
                b.onGround(), b.isUsingItem() ? b.getTicksUsingItem() : -1, main, stackBytes(world, shield),
                armoured, name.equals("armourSwap"), name.equals("swap"),
                world.getGameRules().get(GameRules.PVP), allies, team.isAllowFriendlyFire(), recharge, a.isPassenger(), b.isPassenger());
            if (name.equals("zombieMagic")) {
                var ranged = ItemStack.CODEC.parse(world.registryAccess().createSerializationContext(net.minecraft.nbt.NbtOps.INSTANCE),
                    net.minecraft.nbt.TagParser.parseCompoundFully("{id:stick,components:{attack_range:{min_reach:3,max_reach:7,mob_factor:0.5,hitbox_margin:0.2}}}")).getOrThrow();
                for (var test : List.of(new ItemStack(Items.IRON_SPEAR), ranged)) {
                    mob.setItemSlot(EquipmentSlot.MAINHAND, test);
                    for (double gap : new double[] {1.59, 1.61, 2.09, 2.11, 2.84, 2.86, 4.09, 4.11}) {
                        mob.setPos(9, 100, b.getZ() - gap);
                        dump.printf("reach %s %s %s%n", stackBytes(world, test), vector(mob.position()), mob.isWithinMeleeAttackRange(b));
                    }
                }
                mob.setPos(8, 100, 5);
                mob.setItemSlot(EquipmentSlot.MAINHAND, weapon.copy());
            }
            if (name.endsWith("BothOff")) dump.println("other " + stackBytes(world, a.getMainHandItem()));
            if (name.endsWith("Thorns")) dump.println("spikes " + stackBytes(world, spikes));
            if (kinetic && (spec != null || off)) weapon.use(world, a, off ? InteractionHand.OFF_HAND : InteractionHand.MAIN_HAND);
            else if (kinetic) a.startUsingItem(InteractionHand.MAIN_HAND);
            boolean repeat = name.equals("repeat") || name.equals("shieldAgain");
            // The numbered cases bring Bob into reach for the first time
            // on this tick. In chargeLate he stays in reach as Alice speeds up.
            int begin = name.matches("charge[0-9]+") ? Integer.parseInt(name.substring(6)) : 0;
            int end = name.equals("customAxe") ? 51 : begin > 0 ? begin + 1 : kinetic ? 28 : repeat ? 13 : name.equals("broken") ? 3 : 1;
            if (name.startsWith("chargeKill")) end = 13;
            for (int tick = 0; tick <= end; ++tick) {
                float charge = a.getAttackStrengthScale(0.5f);
                String action = "start";
                Vec3 forward = Vec3.ZERO;
                Vec3 target = Vec3.ZERO;
                if (zombie && tick == 0) {
                    action = "zombie";
                    mob.doHurtTarget(world, b);
                } else if (tnt && tick == 0) {
                    action = "tnt";
                    var primed = new PrimedTnt(world, 8, 100, 12.5, null);
                    primed.setDeltaMovement(Vec3.ZERO);
                    primed.setFuse(1);
                    world.addFreshEntity(primed);
                    primed.tick();
                } else if (name.equals("namedFall") && tick == 1) {
                    action = "fall";
                    b.fallDistance = 10;
                    b.hurtServer(world, world.damageSources().fall(), 200);
                } else if (name.startsWith("arrow") && tick == 0) {
                    action = "arrow";
                    var arrow = EntityTypes.ARROW.create(world, EntitySpawnReason.COMMAND);
                    arrow.setPos(8, 101, 5);
                    arrow.setDeltaMovement(0, 0, 1);
                    arrow.setOwner(a);
                    b.hurtServer(world, world.damageSources().arrow(arrow, a), 6);
                } else if (spear && tick == 0) {
                    action = "jab";
                    a.connection.handlePlayerAction(new ServerboundPlayerActionPacket(
                        ServerboundPlayerActionPacket.Action.STAB, BlockPos.ZERO, net.minecraft.core.Direction.DOWN));
                } else if (!kinetic && (tick == 0 || repeat && (tick == 1 || tick == 12))) {
                    action = name.equals("mob") || name.equals("mobThorns") ? "mob" : "hit";
                    a.connection.handleAttack(new ServerboundAttackPacket((action.equals("mob") ? mob : b).getId()));
                } else if (tick > 0) {
                    action = "tick";
                    double speed = switch (name) {
                        case "chargeStill" -> 0;
                        case "chargeHalf" -> 0.5;
                        case "slow" -> 0.2;
                        case "chargeExact" -> 0.23;
                        case "chargeHigh" -> 1.0;
                        case "chargeMiddle" -> 0.33;
                        case "chargeSlow" -> 0.4;
                        case "glance" -> 0.24;
                        case "barely" -> 0.26;
                        case "ride", "rider" -> 0.6;
                        case "fast" -> 0.55;
                        case "lateral", "towards" -> 0;
                        case "chargeLate" -> tick < 14 ? 0 : 0.3;
                        default -> 0.3;
                    };
                    if (kinetic) a.setKnownMovement(new Vec3(name.equals("lateral") ? 0.5 : 0, 0, speed));
                    b.setKnownMovement(new Vec3(0, 0, name.equals("towards") ? -0.3 : name.equals("away") ? 0.2 : 0));
                    if (kinetic) {
                        a.setYRot(0);
                        a.setXRot(0);
                        forward = KineticWeapon.getMotion(a);
                        target = KineticWeapon.getMotion(b);
                        // Move the hit box independently of the reported velocity.
                        b.setPos(8, 100, tick < begin ? 13 : 7);
                        b.setDeltaMovement(Vec3.ZERO);
                        b.setOnGround(!b.isPassenger());
                        a.setPos(8, 100, 4);
                    }

                    server.getWorldData().overworldData().setGameTime(world.getGameTime() + 1);
                    a.tick();
                    b.tick();
                    a.doTick();
                    b.doTick();
                }
                dump.printf("%s %d %s %s %s %s %s %s %d %d %d %d %s %s %s %s %s %s %s %s %s %s %s %s %s %s%n",
                    name, tick, charge, a.getAttackStrengthScale(0.5f), a.getHealth(), b.getHealth(),
                    mob.getHealth(), a.fallDistance, a.getItemBySlot(off ? EquipmentSlot.OFFHAND : EquipmentSlot.MAINHAND).getDamageValue(),
                    b.getItemBySlot(main ? EquipmentSlot.MAINHAND : EquipmentSlot.OFFHAND).getDamageValue(),
                    b.getItemBySlot(EquipmentSlot.CHEST).getDamageValue(), b.damageCooldownTime, b.isUsingItem(),
                    b.getCooldowns().isOnCooldown(shield), a.isSprinting(), vector(a.getDeltaMovement()),
                    vector(b.getDeltaMovement()), vector(mob.getDeltaMovement()), left.drain(), right.drain(), a.isPassenger(), b.isPassenger(),
                    action, vector(forward), vector(target), b.getZ());
            }
            if (name.startsWith("chargeKill")) {
                var pigs = new ArrayList<Mob>();
                for (int i = 0; i < 48; ++i) {
                    var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8, 101, 7);
                    pig.setHealth(1);
                    pigs.add(pig);
                }
                for (int i = 0; i < 12; i++) {
                    a.setKnownMovement(new Vec3(0, 0, 0.3));
                    a.setPos(8, 100, 4);
                    a.setYRot(0);
                    a.setXRot(0);
                    server.getWorldData().overworldData().setGameTime(world.getGameTime() + 1);
                    a.tick();
                    a.doTick();
                }
                int max = 0;
                for (var drop : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, a.getBoundingBox().inflate(8))) {
                    if (!drop.getItem().is(Items.PORKCHOP)) continue;
                    max = Math.max(max, drop.getItem().getCount());
                    drop.discard();
                }
                System.out.println(name + " max pork " + max);
                dump.printf("loot %d %d %d%n", pigs.size(), pigs.stream().filter(Entity::isAlive).count(), max > 13 ? 50 : max > 3 ? 10 : 0);
                pigs.forEach(Entity::discard);
            }
            if (wind || name.equals("smash")) {
                a.setPos(8, name.equals("wind3") ? 94 : 100, 4);
                a.causeFallDamage(12, 1, world.damageSources().fall());
                dump.printf("landing %s %s%n", a.getY(), a.getHealth());
            }
            b.stopRiding();
            a.stopRiding();
            a.stopUsingItem();
            b.stopUsingItem();
            mob.discard();
        }
        server.getPlayerList().remove(a);
        server.getPlayerList().remove(b);
    }

    static CompoundTag saveMob(ServerLevel world, Mob mob) {
        var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
        mob.save(output);
        return output.buildResult();
    }

    static void forceArea(ServerLevel world, int radius) throws Exception {
        forceArea(world, radius, 0, 0);
    }

    static void forceArea(ServerLevel world, int radius, int cx, int cz) throws Exception {
        var chunks = new ArrayList<ChunkPos>();
        for (int x = -radius; x <= radius; x++) for (int z = -radius; z <= radius; z++) {
            world.setChunkForced(cx + x, cz + z, true);
            chunks.add(new ChunkPos(cx + x, cz + z));
        }
        var tasks = GameTestServer.class.getDeclaredMethod("waitUntilNextTick");
        tasks.setAccessible(true);
        var clock = net.minecraft.server.MinecraftServer.class.getDeclaredField("tickCount");
        clock.setAccessible(true);
        var poll = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        long deadline = System.nanoTime() + 90_000_000_000L;
        while (!chunks.stream().allMatch(world::areEntitiesActuallyLoadedAndTicking)) {
            tasks.invoke(world.getServer());
            clock.setInt(world.getServer(), clock.getInt(world.getServer()) + 1);
            for (int i = 0; i < 256 && (boolean)poll.invoke(world.getServer()); i++) {}
            for (int task = 0; task < 64 && world.getChunkSource().pollTask(); task++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Fixture chunk never started ticking");
        }
    }

    static final String NEST = "setblock 8 81 4 bee_nest[facing=south,honey_level=5]{bees:[{entity_data:{id:'minecraft:bee',HasNectar:1b},ticks_in_hive:601,min_ticks_in_hive:600}]}";
    static final net.minecraft.world.phys.AABB PLOT = new net.minecraft.world.phys.AABB(-30, 0, -30, 40, 120, 40);

    static void nestSpawns(ServerLevel world) throws Exception {
        placements(new String[]{"placements", "bee"});
        int packs = 0;
        var attribute = net.minecraft.world.attribute.EnvironmentAttributes.NATURAL_MOB_SPAWNS;
        for (var biome : world.registryAccess().lookupOrThrow(Registries.BIOME).listElements().toList()) {
            var entry = biome.value().getAttributes().get(attribute);
            if (entry == null) continue;
            for (var row : entry.applyModifier(net.minecraft.world.level.biome.MobSpawnSettings.EMPTY)
                    .getMobsToSpawn(MobCategory.CREATURE).unwrap())
                if (row.value().type() == EntityTypes.BEE) packs++;
        }
        dump.println("packs " + packs);
        var server = world.getServer();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        world.getGameRules().set(GameRules.ADVANCE_TIME, false, server);
        forceArea(world, 0);
        var h = new BlockPos(8,81,4);
        for (String scenario : List.of("day", "blocked", "night", "rain")) {
            server.getCommands().performPrefixedCommand(source, "time set " + (scenario.equals("night") ? "midnight" : "noon"));
            world.setRainLevel(scenario.equals("rain") ? 1 : 0);
            world.setBlockAndUpdate(h.south(), (scenario.equals("blocked") ? Blocks.GLASS : Blocks.AIR).defaultBlockState());
            world.setBlockAndUpdate(h, Blocks.AIR.defaultBlockState());
            server.getCommands().performPrefixedCommand(source, NEST.replace("honey_level=5","honey_level=4").replace("601","598"));
            for (int t = 1; t <= 10; t++) {
                if (t == 7) {
                    world.setBlockAndUpdate(h.south(), Blocks.AIR.defaultBlockState());
                    world.setRainLevel(0);
                    server.getCommands().performPrefixedCommand(source, "time set noon");
                }
                world.tick(() -> true);
                var occupants = world.getBlockEntity(h).saveWithoutMetadata(world.registryAccess()).getListOrEmpty("bees");
                var outside = world.getEntitiesOfClass(Mob.class, PLOT);
                dump.printf("exit %s %d %d %d %d", scenario,t,
                    occupants.isEmpty() ? -1 : occupants.getCompoundOrEmpty(0).getIntOr("ticks_in_hive", -1),
                    outside.size(),world.getBlockState(h).getValue(BlockStateProperties.LEVEL_HONEY));
                for (var bee : outside) dump.printf(" %.5f %.5f %.5f",bee.getX(),bee.getY(),bee.getZ());
                dump.println();
                if (!outside.isEmpty()) { outside.forEach(Entity::discard); break; }
            }
        }
        for (int hour : new int[]{11999,12000,12541,12542,12543,13000,23000,23459,23460,23461,23999}) {
            server.getCommands().performPrefixedCommand(source, "time set " + hour);
            world.setBlockAndUpdate(h, Blocks.AIR.defaultBlockState());
            server.getCommands().performPrefixedCommand(source, NEST);
            world.tick(() -> true);
            var outside = world.getEntitiesOfClass(Mob.class, PLOT);
            dump.printf("daylight %d %d%n", hour, outside.size());
            outside.forEach(Entity::discard);
        }
        server.getCommands().performPrefixedCommand(source, "time set noon");
        var player = anchor(world,0,8.5,81,7.5,false);
        player.setGameMode(GameType.SURVIVAL);
        for (var cover : List.of(Blocks.AIR, Blocks.STONE, Blocks.GLASS)) {
            for (int depth = 0; depth <= 6; depth++) {
                for (int y = 1; y <= 6; ++y) world.setBlockAndUpdate(h.below(y), Blocks.AIR.defaultBlockState());
                if (depth > 0) world.setBlockAndUpdate(h.below(depth), Blocks.CAMPFIRE.defaultBlockState());
                if (depth >= 2) world.setBlockAndUpdate(h.below(), cover.defaultBlockState());
                world.setBlockAndUpdate(h, Blocks.AIR.defaultBlockState());
                server.getCommands().performPrefixedCommand(source, NEST);
                var held = new ItemStack(Items.GLASS_BOTTLE);
                player.setItemInHand(InteractionHand.MAIN_HAND,held);
                world.getBlockState(h).useItemOn(held,world,player,InteractionHand.MAIN_HAND,
                    new net.minecraft.world.phys.BlockHitResult(Vec3.atCenterOf(h),net.minecraft.core.Direction.SOUTH,h,false));
                var outside = world.getEntitiesOfClass(Mob.class, PLOT);
                dump.printf("harvest %s %d %s %d %s %d %b%n", BuiltInRegistries.BLOCK.getKey(cover).getPath(), depth,
                    net.minecraft.world.level.block.CampfireBlock.isSmokeyPos(world, h), outside.size(),
                    player.getMainHandItem().getItem(), world.getBlockState(h).getValue(BlockStateProperties.LEVEL_HONEY),
                    outside.stream().anyMatch(bee -> bee.getTarget() == player));
                outside.forEach(Entity::discard);
            }
        }
        for (String block : List.of("bee_nest", "beehive")) {
            for (String method : List.of("plain", "smoke", "silk", "shears", "glass_bottle")) {
                world.setBlockAndUpdate(h, Blocks.AIR.defaultBlockState());
                world.setBlockAndUpdate(h.below(), (method.equals("smoke") ? Blocks.CAMPFIRE : Blocks.AIR).defaultBlockState());
                server.getCommands().performPrefixedCommand(source, NEST.replace("bee_nest", block).replace("601", "0"));
                if (method.equals("shears") || method.equals("glass_bottle")) {
                    server.getCommands().performPrefixedCommand(source, "setblock 7 81 4 dispenser[facing=east]{Items:[{Slot:0b,id:'minecraft:" + method + "',count:1}]}");
                    world.setBlockAndUpdate(h.west(2), Blocks.REDSTONE_BLOCK.defaultBlockState());
                    for (int tick = 1; tick <= 5; ++tick) {
                        world.tick(() -> true);
                        var residents = world.getBlockEntity(h).saveWithoutMetadata(world.registryAccess()).getListOrEmpty("bees");
                        dump.printf("dispense %s %s %d %d %d %d%n", block, method, tick,
                            residents.size(), world.getEntitiesOfClass(Mob.class, PLOT).size(),
                            residents.isEmpty() ? -1 : residents.getCompoundOrEmpty(0).getIntOr("ticks_in_hive", -1));
                    }
                    world.setBlockAndUpdate(h.west(2), Blocks.AIR.defaultBlockState());
                } else {
                    var axe = new ItemStack(Items.DIAMOND_AXE);
                    if (method.equals("silk")) axe.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT)
                        .getOrThrow(net.minecraft.world.item.enchantment.Enchantments.SILK_TOUCH), 1);
                    player.setItemInHand(InteractionHand.MAIN_HAND, axe);
                    player.gameMode.destroyBlock(h);
                }
                var outside = world.getEntitiesOfClass(Mob.class, PLOT);
                dump.printf("remove %s %s %d %b %d %d", block, method, outside.size(),
                    outside.stream().anyMatch(bee -> bee.getTarget() == player),
                    outside.isEmpty() ? -1 : saveMob(world, outside.getFirst()).getIntOr("CannotEnterHiveTicks", 0),
                    world.getBlockState(h).getOptionalValue(BlockStateProperties.LEVEL_HONEY).orElse(-1));
                for (var drop : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, PLOT)) {
                    dump.printf(" %s %d", drop.getItem().getItem(), drop.getItem().getCount());
                    drop.discard();
                }
                dump.println();
                outside.forEach(Entity::discard);
                world.setBlockAndUpdate(h.west(), Blocks.AIR.defaultBlockState());
                world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, PLOT).forEach(Entity::discard);
            }
        }
        // Leave a gap before the honey to distinguish merging from taking
        // the first free slot. Retry only when the dispenser picked honey.
        for (int slot : new int[]{1, 2}) for (int count : new int[]{1, 15, 16}) {
            for (int attempt = 0; ; attempt++) {
                if (attempt == 32) throw new IllegalStateException("No glass bottle selected");
                world.setBlockAndUpdate(h.west(), Blocks.AIR.defaultBlockState());
                server.getCommands().performPrefixedCommand(source, "setblock 8 81 4 beehive[honey_level=5]");
                server.getCommands().performPrefixedCommand(source, "setblock 7 81 4 dispenser[facing=east]{Items:["
                    + "{Slot:0b,id:'minecraft:glass_bottle',count:64},{Slot:" + slot + "b,id:'minecraft:honey_bottle',count:" + count + "}]}");
                world.setBlockAndUpdate(h.west(2), Blocks.REDSTONE_BLOCK.defaultBlockState());
                for (int tick = 0; tick < 5; tick++) world.tick(() -> true);
                world.setBlockAndUpdate(h.west(2), Blocks.AIR.defaultBlockState());
                var items = (net.minecraft.world.Container) world.getBlockEntity(h.west());
                if (items.getItem(0).getCount() == 63) {
                    dump.printf("bottles %d %d %d %d%n", slot, count, items.getItem(1).getCount(), items.getItem(2).getCount());
                    break;
                }
            }
        }
        world.setBlockAndUpdate(h.west(), Blocks.AIR.defaultBlockState());
        world.setBlockAndUpdate(new BlockPos(8, 79, 8), Blocks.DIRT.defaultBlockState());
        for (int seed = 0; seed < 64; ++seed) {
            server.getCommands().performPrefixedCommand(source, "fill 4 80 4 12 103 12 air");
            world.getRandom().setSeed(seed);
            server.getCommands().performPrefixedCommand(source, "place feature minecraft:super_birch_bees 8 80 8");
            for (var at : BlockPos.betweenClosed(7, 80, 7, 9, 99, 9)) {
                if (!world.getBlockState(at).is(Blocks.BEE_NEST)) continue;
                var occupants = world.getBlockEntity(at).saveWithoutMetadata(world.registryAccess()).getListOrEmpty("bees");
                dump.printf("tree %d %s %d", seed, world.getBlockState(at).getValue(BlockStateProperties.HORIZONTAL_FACING), occupants.size());
                for (int i = 0; i < occupants.size(); ++i) {
                    var bee = occupants.getCompoundOrEmpty(i);
                    dump.printf(" %d %d", bee.getIntOr("ticks_in_hive", -1), bee.getIntOr("min_ticks_in_hive", -1));
                }
                dump.println();
            }
        }
    }

    static void wither(ServerLevel world) throws Exception {
        flatGround(world);
        var server = world.getServer();
        var src = server.createCommandSourceStack().withSuppressedOutput();
        java.util.function.Consumer<String> run = command -> server.getCommands().performPrefixedCommand(src, command);
        var area = new net.minecraft.world.phys.AABB(4, 78, 4, 14, 85, 14);
        var player = anchor(world, 54, 8.5, 80, 11.5, false);
        player.setGameMode(GameType.SURVIVAL);
        for (var plot : List.of("peaceful", "blocked", "missing", "wall", "flat", "flat_z", "inverted", "vertical", "vertical_x", "z", "x")) {
            run.accept("difficulty " + (plot.equals("peaceful") ? "peaceful" : "normal"));
            run.accept("fill 6 80 6 10 82 10 air");
            var centre = new BlockPos(8, 81, 8);
            var up = switch (plot) {
                case "flat", "vertical" -> net.minecraft.core.Direction.SOUTH;
                case "inverted" -> net.minecraft.core.Direction.DOWN;
                case "vertical_x", "flat_z" -> net.minecraft.core.Direction.EAST;
                default -> net.minecraft.core.Direction.UP;
            };
            var across = switch (plot) {
                case "z", "flat_z" -> net.minecraft.core.Direction.SOUTH;
                case "vertical", "vertical_x" -> net.minecraft.core.Direction.UP;
                default -> net.minecraft.core.Direction.EAST;
            };
            world.setBlockAndUpdate(centre.relative(up.getOpposite()), Blocks.SOUL_SOIL.defaultBlockState());
            if (plot.equals("blocked")) run.accept("setblock 7 80 8 stone");
            for (int i = -1; i <= 1; i++) {
                var arm = centre.relative(across, i);
                world.setBlockAndUpdate(arm, Blocks.SOUL_SAND.defaultBlockState());
                var head = arm.relative(up);
                if (i == 1) {
                    var support = head.below();
                    if (world.isEmptyBlock(support)) world.setBlockAndUpdate(support, Blocks.STONE.defaultBlockState());
                    player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.WITHER_SKELETON_SKULL));
                    var hit = new net.minecraft.world.phys.BlockHitResult(Vec3.atCenterOf(support), net.minecraft.core.Direction.UP, support, false);
                    player.getMainHandItem().useOn(new net.minecraft.world.item.context.UseOnContext(player, InteractionHand.MAIN_HAND, hit));
                } else if (i != 0 || !plot.equals("missing")) {
                    world.setBlockAndUpdate(head, (plot.equals("wall") ? Blocks.WITHER_SKELETON_WALL_SKULL : Blocks.WITHER_SKELETON_SKULL).defaultBlockState());
                }
            }
            var mobs = world.getEntitiesOfClass(Mob.class, area);
            dump.printf("build %s %d%n", plot, mobs.size());
            for (var mob : mobs) {
                dump.printf("spawn %.2f %.2f %.2f %.1f %.1f%n", mob.getX(), mob.getY(), mob.getZ(), mob.getYRot(), mob.getHealth());
                if (plot.equals("x")) {
                    player.setPos(8.5, 80, 24.5);
                    for (int i = 0; i <= 320; i++) {
                        if (i <= 220) dump.printf("charge %d %d %.1f %.3f%n", i, saveMob(world, mob).getIntOr("Invul", -1), mob.getHealth(), mob.getY());
                        if (i == 240) mob.setHealth(149);
                        if (i >= 240) dump.printf("phase %d %.1f%n", i, mob.getHealth());
                        for (var shot : world.getEntities(mob, area.inflate(24), e -> e.getType() == EntityTypes.WITHER_SKULL)) {
                            dump.printf("shot %d %.2f %.2f %.2f %.3f%n", i, shot.getX() - mob.getX(), shot.getY() - mob.getY(),
                                shot.getZ() - mob.getZ(), shot.getDeltaMovement().length());
                            shot.discard();
                        }
                        world.tickNonPassenger(mob);
                    }
                    mob.hurtServer(world, world.damageSources().genericKill(), 1000);
                    for (var item : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, area.inflate(24))) {
                        if (item.getItem().is(Items.NETHER_STAR)) {
                            var out = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                            item.save(out);
                            dump.printf("star %d %d%n", item.getItem().getCount(), out.buildResult().getShortOr("Age", (short)0));
                        }
                    }
                }
                mob.discard();
            }
        }
        for (var difficulty : List.of("easy", "normal", "hard")) {
            run.accept("difficulty " + difficulty);
            player.setGameMode(GameType.CREATIVE);
            var idle = EntityTypes.WITHER.create(world, EntitySpawnReason.COMMAND);
            idle.setPos(8.5, 200, 8.5);
            world.addFreshEntity(idle);
            int blue = 0, black = 0;
            for (int t = 0; t < 4000; t++) {
                world.tickNonPassenger(idle);
                for (var entity : world.getEntities(idle, idle.getBoundingBox().inflate(5),
                        e -> e.getType() == EntityTypes.WITHER_SKULL)) {
                    if (((net.minecraft.world.entity.projectile.hurtingprojectile.WitherSkull) entity).isDangerous()) blue++;
                    else black++;
                    entity.discard();
                }
            }
            dump.printf("idle %s %d %d%n", difficulty, black, blue);
            idle.discard();
            player.setGameMode(GameType.SURVIVAL);
            var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
            pig.setPos(8.5, 100, 8.5);
            world.addFreshEntity(pig);
            var owner = EntityTypes.WITHER.create(world, EntitySpawnReason.COMMAND);
            owner.setPos(4.5, 100, 8.5);
            world.addFreshEntity(owner);
            var shot = EntityTypes.WITHER_SKULL.create(world, EntitySpawnReason.COMMAND);
            shot.setOwner(owner);
            shot.setPos(7.5, 100.4, 8.5);
            shot.setDeltaMovement(1, 0, 0);
            world.addFreshEntity(shot);
            world.tickNonPassenger(shot);
            var effect = pig.getEffect(MobEffects.WITHER);
            dump.printf("hit %s %.1f %d %d%n", difficulty, pig.getHealth(), effect == null ? 0 : effect.getDuration(),
                effect == null ? 0 : effect.getAmplifier() + 1);
            for (int hp : new int[]{150, 151}) {
                owner.setHealth(hp);
                var arrow = EntityTypes.ARROW.create(world, EntitySpawnReason.COMMAND);
                dump.printf("arrow %d %s%n", hp, owner.hurtServer(world, world.damageSources().arrow(arrow, player), 8));
            }
            shot.discard();
            pig.discard();
            owner.discard();
        }
    }

    // Separate direct reach from arrival at the last waypoint. Sample both
    // sides of each boundary, including approaches on a block edge.
    static void copperReach(ServerLevel world) throws Exception {
        var server = world.getServer();
        var src = server.createCommandSourceStack().withSuppressedOutput();
        java.util.function.Consumer<String> run = command -> server.getCommands().performPrefixedCommand(src, command);
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        world.getGameRules().set(GameRules.RANDOM_TICK_SPEED, 0, server);
        forceArea(world, 0);
        run.accept("fill 0 79 0 15 79 15 stone");
        run.accept("setblock 8 80 13 chest");
        anchor(world, 54, 8.5, 80, 12.5, false).setGameMode(GameType.SURVIVAL);
        var area = new net.minecraft.world.phys.AABB(4, 78, 4, 13, 86, 13);
        double[] xs = {-1.3, -0.504, -0.5, 0, 0.49, 0.5, 0.9, 1.1, 1.1825, 1.18251, 1.3, 1.45, 1.5, 1.504, 1.505, 1.55};
        double[] zs = {-1.3, -0.504, 0, 0.5, 0.504, 0.505, 0.9, 1, 1.1825, 1.2, 1.5};
        for (double dy : new double[]{-3, -2, -1.5, -1, -0.5, 0, 0.5, 1, 1.5, 2, 3}) {
            int cy = 80 + (int)Math.ceil(Math.max(0, -dy));
            double gy = cy + dy;
            run.accept("fill 5 80 5 11 83 11 air");
            if (gy == 80.5) run.accept("fill 5 80 5 11 80 11 stone_slab");
            for (int y = 80; y < cy; y++) run.accept("setblock 8 " + y + " 8 stone");
            run.accept("setblock 8 " + cy + " 8 copper_chest{Items:[{Slot:0b,id:'stone',count:45}]}");
            for (double dx : xs) for (double dz : zs) {
                double gx = 8.5 + dx, gz = 8.5 + dz;
                int bx = (int)Math.floor(gx), bz = (int)Math.floor(gz);
                // Keep the body clear of the chest and its support. A higher
                // golem needs its own column alongside the chest.
                if (dy < 1 ? Math.max(Math.abs(dx), Math.abs(dz)) < 0.75 : bx == 8 && bz == 8) continue;
                if (dy >= 1) for (int y = 80; y < gy; y++) {
                    run.accept("setblock " + bx + " " + y + " " + bz + (gy - y == 0.5 ? " stone_slab" : " stone"));
                }
                for (long seed : new long[]{42, 7}) {
                    run.accept("summon copper_golem " + gx + " " + gy + " " + gz
                        + " {OnGround:1b,attributes:[{id:'minecraft:movement_speed',base:0.0d}]}");
                    var mob = world.getEntitiesOfClass(Mob.class, area).getFirst();
                    mob.getRandom().setSeed(seed);
                    String action = "IDLE";
                    for (int tick = 0; tick < 280 && action.equals("IDLE"); tick++) {
                        world.tick(() -> true);
                        if (mob.getX() != gx || mob.getY() != gy || mob.getZ() != gz || mob.isRemoved()) {
                            throw new IllegalStateException("Golem moved from " + gx + " " + gy + " " + gz + " to " + mob.position());
                        }
                        action = copperAction(mob);
                    }
                    dump.printf("reach %d %s %s %s %s%n", seed, dx, dy, dz, action);
                    mob.discard();
                }
                if (dy >= 1) run.accept("fill " + bx + " 80 " + bz + " " + bx + " 82 " + bz + " air");
            }
            dump.flush();
        }
    }

    static void copper(ServerLevel world) throws Exception {
        flatGround(world);
        var server = world.getServer();
        var src = server.createCommandSourceStack().withSuppressedOutput();
        java.util.function.Consumer<String> run = command -> server.getCommands().performPrefixedCommand(src, command);
        var player = anchor(world, 54, 8.5, 80, 12.5, false);
        player.setGameMode(GameType.SURVIVAL);
        var area = new net.minecraft.world.phys.AABB(4, 78, 4, 14, 85, 14);
        var pos = new BlockPos(8, 80, 8);
        var hand = InteractionHand.MAIN_HAND;
        var hit = new net.minecraft.world.phys.BlockHitResult(Vec3.atCenterOf(pos), net.minecraft.core.Direction.UP, pos, false);

        for (var base : List.of("copper_block", "waxed_weathered_copper", "oxidized_copper")) {
            run.accept("setblock 8 80 8 " + base);
            run.accept("setblock 8 81 8 carved_pumpkin[facing=east]");
            var mob = world.getEntitiesOfClass(Mob.class, area).getFirst();
            var tag = saveMob(world, mob);
            dump.printf("built %s %s %s %s %d %.2f%n", base, world.getBlockState(pos), world.getBlockState(pos.above()),
                tag.getStringOr("weather_state", ""), tag.getLongOr("next_weather_age", 0), mob.getY());
            for (var item : List.of(Items.HONEYCOMB, Items.IRON_AXE, Items.IRON_AXE)) {
                player.setItemInHand(hand, new ItemStack(item));
                mob.interact(player, hand, Vec3.ZERO);
                tag = saveMob(world, mob);
                dump.printf("tool %s %s %d %d %d%n", item, tag.getStringOr("weather_state", ""),
                    tag.getLongOr("next_weather_age", 0), player.getMainHandItem().getCount(), player.getMainHandItem().getDamageValue());
            }
            mob.discard();
        }
        run.accept("setblock 8 80 8 air");
        for (int seed = 0; seed < 32; seed++) {
            run.accept("summon copper_golem 8.5 80 8.5 {NoAI:1b,OnGround:1b}");
            var mob = world.getEntitiesOfClass(Mob.class, area).getFirst();
            world.getRandom().setSeed(seed);
            mob.tick();
            dump.printf("clock %d %d%n", seed, saveMob(world, mob).getLongOr("next_weather_age", 0) - world.getGameTime());
            mob.discard();
        }

        for (var stage : List.of("unaffected", "exposed", "weathered", "oxidized")) {
            for (int offset : new int[]{-10, 0, 1}) {
                long due = stage.equals("oxidized") ? -2 : world.getGameTime() + offset;
                run.accept("summon copper_golem 8.5 80 8.5 {NoAI:1b,OnGround:1b,weather_state:'" + stage + "',next_weather_age:" + due + "L}");
                var mob = world.getEntitiesOfClass(Mob.class, area).getFirst();
                world.getRandom().setSeed(43);
                mob.tick();
                var tag = saveMob(world, mob);
                long next = tag.getLongOr("next_weather_age", -1);
                dump.printf("age %s %d %s %d%n", stage, offset, tag.getStringOr("weather_state", ""), next > 0 ? next - world.getGameTime() : next);
                mob.discard();
            }
        }

        run.accept("summon copper_golem 8.5 80 8.5 {NoAI:1b,OnGround:1b,CustomName:'Pat',Rotation:[90f,0f],"
            + "weather_state:'oxidized',next_weather_age:0L,equipment:{mainhand:{id:'minecraft:stone',count:12}},drop_chances:{mainhand:2f}}");
        var statue = world.getEntitiesOfClass(Mob.class, area).getFirst();
        statue.getRandom().setSeed(42);
        world.getRandom().setSeed(43);
        int ticks = 0;
        while (!statue.isRemoved() && ticks < 500) {
            statue.tick();
            ticks++;
        }
        var drop = world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, area).getFirst().getItem();
        dump.printf("statue %d %s %d %s%n", ticks, world.getBlockState(pos), drop.getCount(), drop.getItem());
        for (var item : List.of(Items.AIR, Items.AIR, Items.AIR, Items.AIR, Items.HONEYCOMB,
                Items.IRON_AXE, Items.IRON_AXE, Items.IRON_AXE, Items.IRON_AXE, Items.IRON_AXE)) {
            player.setItemInHand(hand, new ItemStack(item));
            player.gameMode.useItemOn(player, world, player.getMainHandItem(), hand, hit);
            var state = world.getBlockState(pos);
            dump.printf("pose %s %s %d %d%n", item, state, player.getMainHandItem().getDamageValue(),
                state.getAnalogOutputSignal(world, pos, net.minecraft.core.Direction.NORTH));
        }
        var back = world.getEntitiesOfClass(Mob.class, area).getFirst();
        dump.printf("back %s %s%n", back.getName().getString(), saveMob(world, back).getStringOr("weather_state", ""));
        back.discard();

        // Movement speed zero keeps the distance to each chest fixed. Align on
        // the first open because the initial search has a random delay.
        for (var plot : List.of("chest", "trapped_chest", "barrel", "shulker_box", "hopper", "wrong",
                "merge", "remove", "interrupt", "blocked", "locked", "empty", "edge", "outside")) {
            run.accept("fill 6 80 6 12 81 10 air");
            String lock = plot.equals("locked") ? "lock:{items:'stick'}," : "";
            run.accept("setblock 8 80 8 copper_chest" + (plot.equals("empty") ? "" :
                "{" + lock + "Items:[{Slot:4b,id:'stone',count:45}]}"));
            if (plot.equals("blocked")) run.accept("setblock 8 81 8 stone");
            String target = switch (plot) {
                case "wrong" -> "chest{Items:[{Slot:3b,id:'diamond',count:12}]}";
                case "merge" -> "chest{Items:[{Slot:3b,id:'stone',count:62}]}";
                case "remove", "interrupt", "blocked", "locked", "empty", "edge", "outside" -> "chest";
                default -> plot;
            };
            run.accept("setblock 10 80 8 " + target);
            double x = switch (plot) {
                case "edge" -> 7.0;
                case "outside" -> 6.99;
                default -> 9.5;
            };
            run.accept("summon copper_golem " + x + " 80 8.5 {attributes:[{id:'minecraft:movement_speed',base:0.0d}]}");
            var mob = world.getEntitiesOfClass(Mob.class, area).getFirst();
            mob.getRandom().setSeed(42);
            int start = -1;
            for (int i = 1; i <= 400; i++) {
                if (start > 0 && i - start == 75) {
                    if (plot.equals("remove")) run.accept("setblock 10 80 8 air");
                    if (plot.equals("interrupt")) {
                        player.setItemInHand(hand, ItemStack.EMPTY);
                        mob.interact(player, hand, Vec3.ZERO);
                    }
                }
                world.tick(() -> true);
                String action = copperAction(mob);
                if (start < 0 && (!action.equals("IDLE") || i == 280)) start = i;
                if (start < 0) continue;
                var from = (net.minecraft.world.Container)world.getBlockEntity(pos);
                var dest = (net.minecraft.world.Container)world.getBlockEntity(pos.east(2));
                dump.printf("sort %s %d %s %d %d %d%n", plot, i - start, action, mob.getMainHandItem().getCount(),
                    from.getItem(4).getCount(), dest == null ? -1 : dest.getItem(0).getCount());
                if (i - start == 120) break;
            }
            mob.discard();
        }

        run.accept("fill 6 80 6 12 81 10 air");
        run.accept("setblock 8 80 10 chest");
        for (int[] delta : new int[][]{{32,0,0}, {33,0,0}, {32,0,32}, {0,0,-33},
                {10,8,0}, {10,9,0}, {10,-8,0}, {10,-9,0}}) {
            int dx = delta[0], dy = delta[1], dz = delta[2];
            // Both sides of the height limit need reachable stairs.
            if (dy != 0) {
                for (int x = 1; x <= dx + 1; x++) {
                    int height = Math.clamp(dy, -x, x);
                    for (int y = -10; y <= 9; y++) {
                        world.setBlockAndUpdate(pos.offset(x, y, 0), (y < height ? Blocks.STONE : Blocks.AIR).defaultBlockState());
                    }
                }
            }
            var chest = pos.offset(dx, dy, dz);
            run.accept("setblock " + (8 + dx) + " " + (80 + dy) + " " + (8 + dz) + " copper_chest{Items:[{Slot:0b,id:'stone',count:45}]}");
            run.accept("summon copper_golem 8.5 80 8.5 {OnGround:1b}");
            var mob = world.getEntitiesOfClass(Mob.class, area).getFirst();
            mob.getRandom().setSeed(42);
            // Hold the origin fixed until the search has selected a target.
            double speed = mob.getAttributeValue(Attributes.MOVEMENT_SPEED);
            mob.getAttribute(Attributes.MOVEMENT_SPEED).setBaseValue(0);
            boolean found = false;
            for (int i = 0; i < 400 && !found; i++) {
                world.tick(() -> true);
                var path = mob.getNavigation().getPath();
                found = path != null && path.getTarget().equals(chest);
            }
            dump.printf("range %d %d %d %s%n", dx, dy, dz, found);
            if (found) {
                mob.getAttribute(Attributes.MOVEMENT_SPEED).setBaseValue(speed);
                var from = (net.minecraft.world.Container)world.getBlockEntity(chest);
                var dest = (net.minecraft.world.Container)world.getBlockEntity(pos.south(2));
                String last = "IDLE";
                int start = 0;
                for (int tick = 1; tick <= 1400; tick++) {
                    world.tick(() -> true);
                    String action = copperAction(mob);
                    if (action.equals(last)) continue;
                    dump.printf("walk %d %s %d %d %d%n", tick - start, action, mob.getMainHandItem().getCount(),
                        from.getItem(0).getCount(), dest.getItem(0).getCount());
                    start = tick;
                    last = action;
                    if (!dest.getItem(0).isEmpty()) break;
                }
                dest.clearContent();
            }
            mob.discard();
            world.setBlockAndUpdate(chest, Blocks.AIR.defaultBlockState());
        }

        run.accept("fill 6 80 6 12 81 10 air");
        for (var stage : List.of("unaffected", "exposed", "weathered", "oxidized")) {
            for (long next : new long[]{-1, -2, 1234567}) {
                run.accept("summon copper_golem 8.5 80 8.5 {NoAI:1b,OnGround:1b,weather_state:'" + stage + "',next_weather_age:" + next + "L}");
                var mob = world.getEntitiesOfClass(Mob.class, area).getFirst();
                var before = saveMob(world, mob);
                var bolt = new net.minecraft.world.entity.LightningBolt(EntityTypes.LIGHTNING_BOLT, world);
                bolt.setPos(mob.position());
                world.addFreshEntity(bolt);
                // A bolt can strike the same mob on consecutive ticks.
                bolt.tick();
                bolt.tick();
                var after = saveMob(world, mob);
                dump.printf("bolt %s %d %s %d %.1f%n", before.getStringOr("weather_state", ""), before.getLongOr("next_weather_age", 0),
                    after.getStringOr("weather_state", ""), after.getLongOr("next_weather_age", 0), mob.getHealth());
                bolt.discard();
                mob.discard();
                run.accept("setblock 8 80 8 air");
            }
        }
    }

    static String copperAction(Mob mob) {
        var data = mob.getEntityData().getNonDefaultValues();
        if (data != null) for (var v : data) if (v.id() == 17) return v.value().toString();
        return "IDLE";
    }

    static void firstBees(ServerLevel world) throws Exception {
        flatGround(world);
        var player = new CombatClient().join(world, "Hitter");
        player.setGameMode(GameType.SURVIVAL);
        for (int seed = 0; seed < 8; seed++) {
            var bee = EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND);
            bee.setPos(10.5, 83, 8.5);
            world.addFreshEntity(bee);
            bee.getRandom().setSeed(seed);
            boolean flew = false;
            for (int t = 1; t <= 200; t++) {
                world.tick(() -> true);
                boolean flying = !bee.getNavigation().isDone();
                if (flew && !flying && bee.getY() > 80.1) {
                    dump.printf("idle %d %d %b %s %s%n", seed, t, bee.isNoGravity(), vec12(bee.position()), vec12(bee.getDeltaMovement()));
                }
                flew |= flying;
            }
            bee.discard();
        }
        for (String plot : List.of("fall", "fresh", "awake")) {
            for (int seed = 0; seed < 64; seed++) {
                clearArenaEntities(world, player);
                player.teleportTo(8.5, 80, 8.5);
                player.setDeltaMovement(Vec3.ZERO);
                player.removeAllEffects();
                player.setHealth(player.getMaxHealth());
                for (int t = 0; t < 20; t++) player.doTick();
                var bee = EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND);
                boolean fall = plot.equals("fall");
                bee.setPos(10.5, fall ? 83 : 80, 8.5);
                if (!world.addFreshEntity(bee)) throw new IllegalStateException("Could not add bee");
                bee.getRandom().setSeed(seed);
                if (plot.equals("awake")) world.tick(() -> true);
                if (!fall) player.attack(bee);
                float hp = bee.getHealth();
                int target = -1, sting = -1;
                for (int t = 1; t <= (fall ? 12 : 250); t++) {
                    world.tick(() -> true);
                    player.doTick();
                    if (fall) {
                        if (!bee.getNavigation().isDone()) break;
                        dump.printf(java.util.Locale.ROOT, "fall %d %d %.12f %.12f%n",
                            seed, t, bee.getY(), bee.getDeltaMovement().y);
                    }
                    if (target < 0 && bee.getTarget() == player) target = t;
                    if (saveMob(world, bee).getBooleanOr("HasStung", false)) {
                        sting = t;
                        break;
                    }
                }
                if (!fall) dump.printf("%s %d %.1f %d %d%n", plot, seed, hp, target, sting);
                bee.discard();
            }
        }
        world.getServer().getPlayerList().remove(player);
    }

    static void wolfHunts(ServerLevel world) throws Exception {
        flatGround(world);
        var server = world.getServer();
        server.setDifficulty(Difficulty.NORMAL, true);
        cmd(world, "time set midnight");
        var player = new CombatClient().join(world, "Keeper");
        for (String mode : List.of("near", "missing", "leash", "leadclose", "spectator",
                "chase", "wall", "edge", "far", "hidden", "dead")) {
            int runs = mode.equals("near") ? 128 : 1;
            for (int seed = 0; seed < runs; seed++) {
                player.teleportTo(4.5, 80, 9.5);
                player.setGameMode(mode.equals("spectator") ? GameType.SPECTATOR : GameType.CREATIVE);
                String owner = mode.equals("missing") ? "Owner:[I;1,2,3,4]" : ownerNbt(player);
                cmd(world, "summon wolf 4.5 80 4.5 {" + owner + ",Tags:[\"w\"]}");
                cmd(world, "summon skeleton 9.5 80 4.5 {NoAI:1b,Tags:[\"s\"]}");
                var wolf = only(world, EntityTypes.WOLF, "w");
                var prey = only(world, EntityTypes.SKELETON, "s");
                if (mode.equals("leash") || mode.equals("leadclose")) wolf.setLeashedTo(player, false);
                if (mode.equals("hidden")) cmd(world, "fill 7 80 -8 7 83 18 stone");
                if (mode.equals("dead")) player.setHealth(0);
                wolf.getRandom().setSeed(seed);
                int first = -1;
                for (int t = 1; t <= 240; t++) {
                    wolf.setPos(4.5, 80, 4.5);
                    wolf.setDeltaMovement(Vec3.ZERO);
                    // Keep the movement plots on the floor. A vertical reset
                    // alone can delay the first route as if the wolf fell.
                    if (!mode.equals("near")) wolf.setOnGround(true);
                    world.tick(() -> true);
                    if (wolf.getTarget() == prey) {
                        first = t;
                        break;
                    }
                }
                int lost = -1;
                double furthest = wolf.getX();
                int hit = -1;
                if (mode.equals("wall")) cmd(world, "fill 7 80 -8 7 83 18 stone");
                if (mode.equals("leadclose")) prey.setPos(4.5, 80, 7.5);
                if (mode.equals("edge")) prey.setPos(20.5, 80, 4.5);
                if (mode.equals("far")) prey.setPos(20.6, 80, 4.5);
                int duration = switch (mode) {
                    case "near", "hidden" -> 0;
                    case "wall" -> 800;
                    case "chase" -> 110;
                    default -> 40;
                };
                for (int t = 1; t <= duration; t++) {
                    if (mode.equals("chase")) prey.setPos(wolf.getX() + 5, 80, 4.5);
                    if (mode.equals("edge") || mode.equals("far")) {
                        wolf.setPos(4.5, 80, 4.5);
                        wolf.setDeltaMovement(Vec3.ZERO);
                    }
                    world.tick(() -> true);
                    furthest = Math.max(furthest, wolf.getX());
                    if (prey.getHealth() < 20 && hit < 0) hit = t;
                    if (wolf.getTarget() != prey) {
                        lost = t;
                        break;
                    }
                }
                dump.printf("hunt %s %d %d %d %d %.2f %d%n", mode, seed, wolf.getId() & 1, first, lost, furthest, hit);
                wolf.discard();
                prey.discard();
                if (mode.equals("wall") || mode.equals("hidden")) cmd(world, "fill 7 80 -8 7 83 18 air");
            }
        }
        server.getPlayerList().remove(player);
    }

    static void beeRoutes(ServerLevel world) throws Exception {
        flatGround(world);
        var server = world.getServer();
        server.setDifficulty(Difficulty.NORMAL, true);
        var player = new CombatClient().join(world, "Hitter");
        player.setGameMode(GameType.SURVIVAL);
        for (String surface : List.of("air", "white_carpet", "stone_slab", "moss_carpet", "pale_moss_carpet")) {
            cmd(world, "setblock 8 80 8 " + surface);
            double top = switch (surface) {
                case "white_carpet", "moss_carpet", "pale_moss_carpet" -> 80.0625;
                case "stone_slab" -> 80.5;
                default -> 80;
            };
            player.teleportTo(8.5, top, 8.5);
            for (double x : new double[]{10.5, 14.5}) for (double height : new double[]{80, 80.49, 80.51, 81.5, 83.25}) {
                player.teleportTo(8.5, top, 8.5);
                player.setDeltaMovement(Vec3.ZERO);
                player.removeAllEffects();
                player.setHealth(player.getMaxHealth());
                for (int i = 0; i < 20; i++) player.doTick();
                var bee = placeMob(world, EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND), x, height, 8.5);
                bee.getRandom().setSeed(7);
                world.tick(() -> true);
                player.attack(bee);
                for (int t = 1; t <= 40; t++) {
                    bee.setPos(x, height, 8.5);
                    bee.setOnGround(height == 80);
                    bee.setDeltaMovement(Vec3.ZERO);
                    world.tick(() -> true);
                    var path = bee.getNavigation().getPath();
                    if (path == null || bee.getMoveControl().getSpeedModifier() < 1.3) continue;
                    dump.printf("path %s %s %s %b", surface, x, height, path.canReach());
                    for (int i = 0; i < path.getNodeCount(); i++) {
                        dump.print(" " + path.getNodePos(i).toShortString().replace(" ", ""));
                    }
                    dump.println();
                    dump.printf("push %s %s %s %.9f %.9f%n", surface, x, height, bee.getY() - height,
                        Math.hypot(bee.getX() - x, bee.getZ() - 8.5));
                    break;
                }
                bee.discard();
            }
            for (int seed = 0; seed < 40; seed++) {
                player.teleportTo(8.5, top, 8.5);
                player.setDeltaMovement(Vec3.ZERO);
                player.removeAllEffects();
                player.setHealth(player.getMaxHealth());
                for (int t = 0; t < 20; t++) player.doTick();
                var bee = EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND);
                bee.setPos(14.5, 80, 8.5);
                world.addFreshEntity(bee);
                bee.getRandom().setSeed(seed);
                world.tick(() -> true);
                player.attack(bee);
                int sting = -1;
                for (int t = 1; t <= 250; t++) {
                    world.tick(() -> true);
                    player.doTick();
                    if (saveMob(world, bee).getBooleanOr("HasStung", false)) {
                        sting = t;
                        break;
                    }
                }
                dump.printf("sting %s %d %d%n", surface, seed, sting);
                bee.discard();
            }
        }
        server.getPlayerList().remove(player);
    }

    // A player hits a bee and the probe follows it tick by tick until its
    // sting lands. The bee is held in the air (`fly`) or on the grass
    // (`rest`) until it has had a wander route for `seed % 20` ticks. The
    // player stands still or strafes south at 0.1 blocks a tick. Each case
    // runs with 40 seeds on the bee's random.
    static void beeStings(ServerLevel world) throws Exception {
        flatGround(world);
        var server = world.getServer();
        server.setDifficulty(Difficulty.NORMAL, true);
        var player = new CombatClient().join(world, "Hitter");
        player.setGameMode(GameType.SURVIVAL);
        var area = new net.minecraft.world.phys.AABB(-48, -64, -48, 64, 320, 64);
        // How soon a fresh bee held in place starts its first wander route.
        for (int seed = 0; seed < 64; seed++) {
            var bee = EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND);
            bee.setPos(14.5, 81.5, 8.5);
            if (!world.addFreshEntity(bee)) throw new IllegalStateException("Could not add bee");
            bee.getRandom().setSeed(seed);
            int first = -1;
            for (int t = 1; t <= 200 && first < 0; t++) {
                bee.setPos(14.5, 81.5, 8.5);
                bee.setDeltaMovement(Vec3.ZERO);
                world.tick(() -> true);
                if (bee.getNavigation().getPath() != null && !bee.getNavigation().isDone()) first = t;
            }
            dump.printf("bwander %d %d%n", seed, first);
            bee.discard();
        }
        for (String start : List.of("fly", "rest")) for (String walk : List.of("still", "strafe"))
        for (int d = 1; d <= 6; d++) for (int seed = 0; seed < 40; seed++) {
            for (var e : world.getEntitiesOfClass(Entity.class, area)) if (!(e instanceof ServerPlayer)) e.discard();
            player.removeAllEffects();
            player.setHealth(player.getMaxHealth());
            player.teleportTo(8.5, 80, 8.5);
            player.setDeltaMovement(Vec3.ZERO);
            // A full attack charge.
            for (int i = 0; i < 20; i++) player.doTick();
            double y = start.equals("rest") ? 80 : 81.5;
            var bee = EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND);
            bee.setPos(8.5 + d, y, 8.5);
            bee.setYRot(90);
            bee.setYHeadRot(90);
            // A held bee's head turns back to its body, which sets the way it wanders.
            bee.setYBodyRot(90);
            if (!world.addFreshEntity(bee)) throw new IllegalStateException("Could not add bee");
            bee.getRandom().setSeed(seed * 31L + d);
            int held = 0;
            // Each seed waits a different number of ticks after the route
            // appears, which spreads the hit over the bee's 20 tick cycle.
            for (int extra = seed % 20; held < 200 && extra >= 0; held++) {
                if (bee.getNavigation().getPath() != null && !bee.getNavigation().isDone()) extra--;
                bee.setPos(8.5 + d, y, 8.5);
                bee.setDeltaMovement(Vec3.ZERO);
                world.tick(() -> true);
            }
            dump.printf(java.util.Locale.ROOT, "bstart %s %s %d %d %d %b %.5f %.5f %.5f %.3f%n", start, walk, d, seed, held,
                bee.getNavigation().getPath() != null && !bee.getNavigation().isDone(),
                bee.getX(), bee.getY(), bee.getZ(), player.getAttackStrengthScale(0.5f));
            player.attack(bee);
            int stung = -1;
            for (int t = 0; t <= 300 && stung < 0; t++) {
                if (t > 0) {
                    if (walk.equals("strafe")) player.teleportTo(player.getX(), 80, player.getZ() + 0.1);
                    world.tick(() -> true);
                    player.doTick();
                }
                var saved = saveMob(world, bee);
                var target = bee.getTarget();
                var v = bee.getDeltaMovement();
                var control = bee.getMoveControl();
                dump.printf(java.util.Locale.ROOT,
                    "btick %s %s %d %d %d %.5f %.5f %.5f %.5f %.5f %.5f %s %b %b %.5f %.3f %s %.5f %.5f %.5f %.4f%n",
                    start, walk, d, seed, t, bee.getX(), bee.getY(), bee.getZ(), v.x, v.y, v.z,
                    target == null ? "-" : target == player ? "player" : "other",
                    bee.onGround(), saved.getBooleanOr("HasStung", false), player.getZ(), bee.getYRot(),
                    bee.getNavigation().getTargetPos() == null ? "-" : bee.getNavigation().getTargetPos().toShortString().replace(" ", ""),
                    control.getWantedX(), control.getWantedY(), control.getWantedZ(), control.getSpeedModifier());
                if (saved.getBooleanOr("HasStung", false)) stung = t;
            }
            dump.printf(java.util.Locale.ROOT, "bsting %s %s %d %d %d%n", start, walk, d, seed, stung);
        }
        server.getPlayerList().remove(player);
    }

    static void flatGround(ServerLevel world) throws Exception {
        var server = world.getServer();
        var rules = world.getGameRules();
        rules.set(GameRules.SPAWN_MOBS, false, server);
        rules.set(GameRules.RANDOM_TICK_SPEED, 0, server);
        rules.set(GameRules.ADVANCE_WEATHER, false, server);
        rules.set(GameRules.ADVANCE_TIME, false, server);
        var source = server.createCommandSourceStack().withSuppressedOutput();
        java.util.function.Consumer<String> run = command -> server.getCommands().performPrefixedCommand(source, command);
        run.accept("time set noon");
        forceArea(world, 3);
        run.accept("fill -48 78 -48 63 78 63 dirt");
        run.accept("fill -48 79 -48 63 79 63 grass_block");
    }

    // Record the actual blocks once so that even the tree canopy is identical
    // on replay. Each worker starts five ticks behind the next.
    static void beeFarms(ServerLevel world) throws Exception {
        flatGround(world);
        var server = world.getServer();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        java.util.function.Consumer<String> run = command -> server.getCommands().performPrefixedCommand(source, command);
        for (String farm : List.of("open", "box", "hole", "wall", "tree")) {
            for (int y = 80; y <= 110; y++) run.accept("fill -8 " + y + " -8 23 " + y + " 23 air");
            run.accept("fill -8 79 -8 23 79 23 grass_block");
            int[][] flowers = switch (farm) {
                case "open" -> new int[][] {{5,8}, {11,8}, {8,10}};
                case "box" -> {
                    run.accept("fill 2 79 2 14 85 14 glass hollow");
                    run.accept("fill 3 79 3 13 79 13 grass_block");
                    yield new int[][] {{5,10}, {11,10}, {8,12}};
                }
                case "hole" -> {
                    run.accept("fill 5 79 1 11 84 7 glass hollow");
                    run.accept("setblock 8 81 7 air");
                    yield new int[][] {{6,10}, {10,10}, {8,11}};
                }
                case "wall" -> {
                    run.accept("fill 0 80 7 15 86 7 glass");
                    run.accept("setblock 8 81 7 air");
                    yield new int[][] {{6,11}, {10,11}, {8,12}};
                }
                case "tree" -> {
                    run.accept("setblock 8 79 8 dirt");
                    world.getRandom().setSeed(1);
                    run.accept("place feature minecraft:super_birch_bees 8 80 8");
                    yield new int[][] {{3,3}, {13,3}, {3,13}, {13,13}, {8,2}, {8,14}, {2,8}, {14,8}};
                }
                default -> throw new IllegalArgumentException(farm);
            };
            if (!farm.equals("tree")) {
                int z = farm.equals("hole") || farm.equals("wall") ? 3 : 4;
                run.accept("setblock 8 80 " + z + " beehive[facing=south]");
            }
            for (var p : flowers) run.accept("setblock " + p[0] + " 80 " + p[1] + " poppy keep");
            BlockPos hive = null;
            dump.println("plot " + farm);
            for (var at : BlockPos.betweenClosed(-8, 79, -8, 23, 110, 23)) {
                var state = world.getBlockState(at);
                if (state.isAir()) continue;
                if (state.is(Blocks.BEE_NEST) || state.is(Blocks.BEEHIVE)) hive = at.immutable();
                dump.printf("block %d %d %d %d%n", at.getX(), at.getY(), at.getZ(),
                    net.minecraft.world.level.block.Block.getId(state));
            }
            if (hive == null) throw new IllegalStateException("Missing hive in " + farm);
            var hiveState = world.getBlockState(hive);
            var door = new net.minecraft.world.phys.AABB(hive).inflate(2);
            // Trips round a wall vary most, so 12 trials can miss their usual length.
            int trials = farm.equals("wall") ? 60 : 12;
            for (int trial = 0; trial < trials; trial++) {
                var outside = new ArrayList<Mob>();
                // Clear the previous trial's flower memory along with its workers.
                world.setBlock(hive, Blocks.AIR.defaultBlockState(), 2);
                world.setBlock(hive, hiveState, 2);
                run.accept("data merge block " + hive.getX() + " " + hive.getY() + " " + hive.getZ()
                    + " {bees:[{entity_data:{id:'minecraft:bee'},ticks_in_hive:590,min_ticks_in_hive:600},"
                    + "{entity_data:{id:'minecraft:bee'},ticks_in_hive:595,min_ticks_in_hive:600},"
                    + "{entity_data:{id:'minecraft:bee'},ticks_in_hive:600,min_ticks_in_hive:600}]}");
                int deliveries = 0, returns = 0;
                double farthest = 0;
                for (int tick = 1; tick <= 12000; tick++) {
                    world.tick(() -> true);
                    var state = world.getBlockState(hive);
                    int honey = state.getValue(BlockStateProperties.LEVEL_HONEY);
                    if (honey > 0) {
                        deliveries += honey;
                        world.setBlock(hive, state.setValue(BlockStateProperties.LEVEL_HONEY, 0), 2);
                    }
                    // Each release creates a new entity. Track individual trips
                    // even if another worker overtakes it or leaves on the same tick.
                    for (var bee : world.getEntitiesOfClass(Mob.class, door)) {
                        if (bee.tickCount == 0) outside.add(bee);
                    }
                    for (var it = outside.iterator(); it.hasNext();) {
                        var bee = it.next();
                        farthest = Math.max(farthest, bee.position().distanceTo(Vec3.atCenterOf(hive)));
                        if (bee.isRemoved()) {
                            dump.printf("trip %d %d%n", tick, bee.tickCount);
                            returns++;
                            it.remove();
                        }
                    }
                }
                outside.forEach(Entity::discard);
                dump.printf("farm %s %d %d %d %.2f%n", farm, trial, deliveries, returns, farthest);
                dump.flush();
            }
        }
    }

    static void bees(ServerLevel world) throws Exception {
        flatGround(world);
        var server = world.getServer();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        var area = new net.minecraft.world.phys.AABB(-48, -64, -48, 64, 320, 64);
        var h = new BlockPos(8, 81, 4);
        for (int x = 4; x <= 12; ++x) for (int z = 3; z <= 14; ++z) {
            world.setBlockAndUpdate(new BlockPos(x,79,z), Blocks.FARMLAND.defaultBlockState());
            world.setBlockAndUpdate(new BlockPos(x,80,z), Blocks.WHEAT.defaultBlockState());
        }
        world.setBlockAndUpdate(new BlockPos(8,79,9), Blocks.DIRT.defaultBlockState());
        world.setBlockAndUpdate(new BlockPos(8,80,9), Blocks.POPPY.defaultBlockState());
        world.getRandom().setSeed(42);
        server.getCommands().performPrefixedCommand(source,
            "setblock 8 81 4 bee_nest[facing=south]{bees:[{entity_data:{id:'minecraft:bee'},ticks_in_hive:598,min_ticks_in_hive:600}]}");
        int last = 0;
        for (int t = 0; t <= 12000; t++) {
            if (t > 0) world.tick(() -> true);
            var outside = world.getEntitiesOfClass(Mob.class, area);
            var data = world.getBlockEntity(h).saveWithoutMetadata(world.registryAccess());
            var bees = data.getListOrEmpty("bees");
            var first = bees.getCompoundOrEmpty(0);
            dump.printf("hive %d %d %d %d %d %d%n", t, bees.size(), outside.size(),
                first.getIntOr("ticks_in_hive", -1), first.getIntOr("min_ticks_in_hive", -1),
                world.getBlockState(h).getValue(BlockStateProperties.LEVEL_HONEY));
            for (var bee : outside) {
                if (last == 0) bee.getRandom().setSeed(42);
                var saved = saveMob(world, bee);
                dump.printf("flight %d %.5f %.5f %.5f %b %b %d%n", t, bee.getX(), bee.getY(), bee.getZ(),
                    saved.contains("flower_pos"), saved.getBooleanOr("HasNectar",false), saved.getIntOr("CropsGrownSincePollination",0));
            }
            last = outside.size();
            if (world.getBlockState(h).getValue(BlockStateProperties.LEVEL_HONEY) > 0) break;
        }
        world.getEntitiesOfClass(Mob.class, area).forEach(Entity::discard);
        if (world.getBlockState(h).getValue(BlockStateProperties.LEVEL_HONEY) == 0)
            throw new IllegalStateException("No nectar delivered in 12000 ticks");
        for (var difficulty : Difficulty.values()) {
            server.setDifficulty(difficulty, true);
            var attacker = placeMob(world, EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND), 2.5, 80, 2.5);
            var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 3.5, 80, 2.5);
            attacker.doHurtTarget(world, pig);
            var poison = pig.getEffect(MobEffects.POISON);
            dump.printf("sting %s %.1f %d %b%n", difficulty, pig.getHealth(), poison == null ? 0 : poison.getDuration(),
                saveMob(world, attacker).getBooleanOr("HasStung", false));
            attacker.discard();
            pig.discard();
        }
        for (int seed = 0; seed < 128; ++seed) {
            var attacker = placeMob(world, EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND), 2.5, 80, 2.5);
            var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 3.5, 80, 2.5);
            attacker.doHurtTarget(world, pig);
            pig.discard();
            attacker.getRandom().setSeed(seed);
            int elapsed = 0;
            while (attacker.isAlive() && elapsed < 1500) {
                attacker.setPos(2.5, 80, 2.5);
                attacker.setDeltaMovement(Vec3.ZERO);
                world.tickNonPassenger(attacker);
                elapsed++;
            }
            dump.printf("lifespan %d %d%n", seed, elapsed);
            attacker.discard();
        }
        var crop = new BlockPos(8,80,8);
        // The growables tag also contains pitcher crops. Measure them separately.
        for (var plant : List.of(Blocks.WHEAT, Blocks.PITCHER_CROP)) {
            boolean wheat = plant == Blocks.WHEAT;
            for (int seed = 0; seed < (wheat ? 128 : 64); seed++) {
                world.setBlockAndUpdate(crop, plant.defaultBlockState());
                var worker = EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND);
                var tag = new CompoundTag();
                tag.putBoolean("HasNectar", true);
                tag.putIntArray("hive_pos", new int[]{8,81,4});
                worker.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), tag));
                placeMob(world, worker, 8.5, 81, 8.5);
                worker.getRandom().setSeed(seed);
                int count = 0;
                for (int tick = 1; tick <= (wheat ? 240 : 600); tick++) {
                    worker.setPos(8.5, 81, 8.5);
                    worker.setDeltaMovement(Vec3.ZERO);
                    world.tickNonPassenger(worker);
                    var state = world.getBlockState(crop);
                    if (wheat && state != plant.defaultBlockState()) {
                        dump.printf("crop %d %d %d%n", seed, tick, state.getValue(BlockStateProperties.AGE_7));
                        count++;
                        world.setBlockAndUpdate(crop, plant.defaultBlockState());
                    }
                }
                if (wheat) {
                    dump.printf("visits %d %d %d%n", seed, count, saveMob(world, worker).getIntOr("CropsGrownSincePollination", 0));
                } else {
                    dump.printf("pitcher %d %d%n", seed, world.getBlockState(crop).getValue(BlockStateProperties.AGE_4));
                }
                worker.discard();
            }
        }
        // Hold the worker still to measure flower discovery separately from flight.
        for (int[] offset : new int[][] {{5,5,5}, {0,5,5}, {6,0,0}, {0,6,0}, {0,0,6}}) {
            double x = 8.5 - offset[0], y = 80.25 + offset[1], z = 9.5 - offset[2];
            var worker = placeMob(world, EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND), x, y, z);
            worker.getRandom().setSeed(42);
            boolean found = false;
            for (int t = 0; t < 200 && !found; t++) {
                worker.setPos(x, y, z);
                worker.setDeltaMovement(Vec3.ZERO);
                world.tickNonPassenger(worker);
                found = saveMob(world, worker).contains("flower_pos");
            }
            dump.printf("find %d %d %d %b%n", offset[0], offset[1], offset[2], found);
            worker.discard();
        }
        // The diagonals are closer in a straight line. A step back puts
        // the central flower out of range, leaving a tie on either side.
        for (int x : new int[]{6, 10}) {
            world.setBlockAndUpdate(new BlockPos(x,79,8), Blocks.DIRT.defaultBlockState());
            world.setBlockAndUpdate(new BlockPos(x,80,8), Blocks.POPPY.defaultBlockState());
        }
        for (int z : new int[]{4, 3}) {
            var worker = placeMob(world, EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND), 8.5, 82.25, z + 0.5);
            int[] choice = null;
            for (int t = 0; t < 200 && choice == null; t++) {
                worker.setPos(8.5, 82.25, z + 0.5);
                worker.setDeltaMovement(Vec3.ZERO);
                world.tickNonPassenger(worker);
                choice = saveMob(world, worker).getIntArray("flower_pos").orElse(null);
            }
            if (choice == null) throw new IllegalStateException("No flower found at z=" + z);
            dump.printf("choice %d %d %d%n", z, choice[0], choice[2]);
            worker.discard();
        }
        for (int x : new int[]{6, 10}) world.setBlockAndUpdate(new BlockPos(x,80,8), Blocks.AIR.defaultBlockState());
        // Keep the same flower behind glass and change only the opening.
        // Record the search clock as soon as the worker picks the flower.
        world.setBlockAndUpdate(new BlockPos(8,80,9), Blocks.AIR.defaultBlockState());
        world.setBlockAndUpdate(new BlockPos(6,79,11), Blocks.DIRT.defaultBlockState());
        world.setBlockAndUpdate(new BlockPos(6,80,11), Blocks.POPPY.defaultBlockState());
        server.getCommands().performPrefixedCommand(source, "fill 0 80 7 15 86 7 glass");
        for (boolean gap : new boolean[]{false, true}) {
            if (gap) world.setBlockAndUpdate(new BlockPos(8,81,7), Blocks.AIR.defaultBlockState());
            var worker = placeMob(world, EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND), 6.5, 80.6, 6.725);
            int clock = -1;
            for (int t = 0; t < 200 && clock == -1; t++) {
                worker.setPos(6.5, 80.6, 6.725);
                worker.setDeltaMovement(Vec3.ZERO);
                world.tickNonPassenger(worker);
                var saved = saveMob(world, worker);
                if (saved.contains("flower_pos")) clock = saved.getIntOr("TicksSincePollination", -1);
            }
            dump.printf("route %b %d%n", gap, clock);
            worker.discard();
        }
        server.getCommands().performPrefixedCommand(source, "fill 0 80 7 15 86 7 air");
        world.setBlockAndUpdate(new BlockPos(6,80,11), Blocks.AIR.defaultBlockState());
        world.setBlockAndUpdate(new BlockPos(8,80,9), Blocks.POPPY.defaultBlockState());
        // Start on the flower to compare hover durations without aligning path choices.
        for (int seed = 0; seed < 66; ++seed) {
            // The last two workers straddle the edge of the pollination area.
            double offset = seed == 64 ? 0.999 : seed == 65 ? 1 : 0;
            var visitor = EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND);
            var tag = new CompoundTag();
            tag.putIntArray("flower_pos", new int[]{8, 80, 9});
            visitor.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), tag));
            placeMob(world, visitor, 8.5, 80.6, 9.5);
            visitor.getRandom().setSeed(seed);
            for (int tick = 1; tick <= 1200; ++tick) {
                visitor.setPos(8.5 + offset, 80.6, 9.5);
                visitor.setDeltaMovement(Vec3.ZERO);
                world.tickNonPassenger(visitor);
                if (visitor.hasNectar() || tick == 1200) {
                    if (offset == 0) dump.printf("hover %d %d%n", seed, tick);
                    else dump.printf("radius %s %b%n", offset, visitor.hasNectar());
                    break;
                }
            }
            visitor.discard();
        }
        // Four bees compete for one nest. Night keeps the early arrivals inside.
        server.getCommands().performPrefixedCommand(source, "time set midnight");
        world.setBlockAndUpdate(h, Blocks.AIR.defaultBlockState());
        server.getCommands().performPrefixedCommand(source,"setblock 8 81 4 bee_nest[facing=south]");
        for (int i=0; i<4; i++) server.getCommands().performPrefixedCommand(source,
            "summon bee 8.5 81.25 5.5 {hive_pos:[I;8,81,4]}");
        for (int t=1;t<=20;t++) {
            world.tick(() -> true);
            var bees = world.getBlockEntity(h).saveWithoutMetadata(world.registryAccess()).getListOrEmpty("bees");
            dump.printf("capacity %d %d %d %d%n", t, bees.size(), world.getEntitiesOfClass(Mob.class, PLOT).size(),
                bees.getCompoundOrEmpty(0).getIntOr("min_ticks_in_hive",-1));
        }

        world.getEntitiesOfClass(Mob.class, area).forEach(Entity::discard);
        world.setBlockAndUpdate(h, Blocks.AIR.defaultBlockState());
        // Approach an elevated hive from underneath, behind and beside it.
        // Reset the occupants for each distance.
        var home = new CompoundTag();
        home.putIntArray("hive_pos", new int[]{8, 84, 3});
        home.putBoolean("HasNectar", true);
        for (double[] offset : new double[][] {{0,-1.75,0}, {0,-2,0}, {0,-1.75,1}, {0,0,-1.5}, {1.95,0,0}, {2,0,0}}) {
            server.getCommands().performPrefixedCommand(source, "setblock 8 84 3 beehive[facing=south]");
            var worker = EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND);
            worker.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), home));
            placeMob(world, worker, 8.5 + offset[0], 84.5 + offset[1], 3.5 + offset[2]);
            world.tickNonPassenger(worker);
            dump.printf("entry %.2f %.2f %.2f %b%n", offset[0], offset[1], offset[2], worker.isRemoved());
            worker.discard();
            world.setBlockAndUpdate(new BlockPos(8, 84, 3), Blocks.AIR.defaultBlockState());
        }

        // Hold a returning worker below a solid floor. Remove the floor after
        // the first attempt to separate its search delay from the flight time.
        // Consecutive workers update their goals on alternate ticks.
        for (int i = 0; i < 2; i++) blockedHive(world, home);
        linkedBees(world);
    }

    // Keep both ends within entry range. Tick the whole level so a bee
    // riding another mob gets a passenger tick, just as it would in play.
    static void linkedBees(ServerLevel world) {
        var hive = new BlockPos(8, 100, 3);
        var tag = new CompoundTag();
        tag.putIntArray("hive_pos", new int[]{8, 100, 3});
        tag.putBoolean("HasNectar", true);
        var fence = new BlockPos(11, 100, 3);
        world.setBlockAndUpdate(fence, Blocks.OAK_FENCE.defaultBlockState());
        for (String role : List.of("free", "leashed", "fence", "passenger", "vehicle")) {
            world.setBlockAndUpdate(hive, Blocks.BEEHIVE.defaultBlockState());
            var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, 100, 4.5);
            pig.setNoAi(true);
            var worker = EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND);
            worker.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), tag));
            placeMob(world, worker, 8.5, 100.5, 4.5);
            switch (role) {
                case "leashed" -> worker.setLeashedTo(pig, true);
                case "fence" -> worker.setLeashedTo(
                    net.minecraft.world.entity.decoration.LeashFenceKnotEntity.getOrCreateKnot(world, fence), true);
                case "passenger" -> {
                    if (!worker.startRiding(pig, true, false)) throw new IllegalStateException(role);
                }
                case "vehicle" -> {
                    if (!pig.startRiding(worker, true, false)) throw new IllegalStateException(role);
                }
            }
            world.tick(() -> true);
            var bees = world.getBlockEntity(hive).saveWithoutMetadata(world.registryAccess()).getListOrEmpty("bees");
            dump.printf("linked %s %d %b %b %b %b %d%n", role, bees.size(), worker.isRemoved(),
                worker.isLeashed(), worker.isPassenger(), pig.isPassenger(), droppedLeads(world));
            worker.discard();
            pig.discard();
            world.setBlockAndUpdate(hive, Blocks.AIR.defaultBlockState());
        }
    }

    static void blockedHive(ServerLevel world, CompoundTag home) {
        var server = world.getServer();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        server.getCommands().performPrefixedCommand(source, "fill -8 83 -12 24 83 20 glass");
        server.getCommands().performPrefixedCommand(source, "setblock 8 84 3 beehive[facing=south]");
        var carrier = EntityTypes.BEE.create(world, EntitySpawnReason.COMMAND);
        carrier.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), home));
        placeMob(world, carrier, 8.5, 82.25, 4.5);
        int forgot = 0;
        for (int t = 1; t <= 600; t++) {
            carrier.setPos(8.5, 82.25, 4.5);
            carrier.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(carrier);
            if (!saveMob(world, carrier).contains("hive_pos")) {
                if (forgot == 0) {
                    forgot = t;
                    server.getCommands().performPrefixedCommand(source, "fill -8 83 -12 24 83 20 air");
                }
            } else if (forgot != 0) {
                dump.printf("blocked %d %d %d%n", forgot, t, carrier.getId() & 1);
                carrier.discard();
                return;
            }
        }
        throw new IllegalStateException("No hive retry after losing it at tick " + forgot);
    }

    static Villager villager(ServerLevel world, String job, int level, CompoundTag nbt) {
        return villager(world, job, level, nbt, repeatMaps ? "savanna" : mapsEnabled ? "desert" : "plains");
    }

    static Villager villager(ServerLevel world, String job, int level, CompoundTag nbt, String type) {
        var data = new CompoundTag();
        data.putString("type", "minecraft:" + type);
        data.putString("profession", "minecraft:" + job);
        data.putInt("level", level);
        nbt.put("VillagerData", data);
        var mob = EntityTypes.VILLAGER.create(world, EntitySpawnReason.COMMAND);
        mob.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), nbt));
        mob.setPos(8.5, -60, 8.5);
        return mob;
    }

    static void trades(ServerLevel world, boolean maps) throws Exception {
        world.getChunk(0, 0);
        for (var job : List.of("armorer", "butcher", "cartographer", "cleric", "farmer", "fisherman",
                               "fletcher", "leatherworker", "librarian", "mason", "shepherd", "toolsmith", "weaponsmith")) {
            if (maps && !job.equals("cartographer")) continue;
            for (int level = 1; level <= 5; level++) {
                if (repeatMaps && level != 2) continue;
                var name = Identifier.parse("trade_set/" + job + "/level_" + level);
                int draws = repeatMaps ? 5 : maps ? 2 : rebalance && (job.equals("armorer") || job.equals("librarian")) ? 56 : 8;
                for (int draw = 0; draw < draws; draw++) {
                    var type = List.of("plains", "desert", "jungle", "savanna", "snow", "swamp", "taiga").get(draw / 8);
                    var trader = rebalance ? villager(world, job, level, new CompoundTag(), type)
                                           : villager(world, job, level, new CompoundTag());
                    var offers = trader.getOffers();
                    var saved = saveMob(world, trader).getCompoundOrEmpty("Offers").getListOrEmpty("Recipes");
                    dump.printf("offers %s %d %d %d %s%n", job, level, draw, offers.size(), saveMob(world, trader).getCompoundOrEmpty("VillagerData").getStringOr("type", ""));
                    for (var offer : saved) dump.println(offer);
                    if (maps) for (var offer : offers) mapMarker(world, offer.getResult());
                    NbtIo.write(saveMob(world, trader).getCompoundOrEmpty("Offers"),
                        Path.of(job + "-" + level + "-" + draw + ".nbt"));
                    dump.flush();
                }
                dump.printf("next %s %d%n", name, world.getServer().getRandomSequence(name).nextLong());
            }
        }
        if (rebalance) for (int draw = 0; draw < 8; draw++) {
            var trader = EntityTypes.WANDERING_TRADER.create(world, EntitySpawnReason.COMMAND);
            trader.getOffers();
            dump.printf("wanderer %d%n", draw);
            NbtIo.write(saveMob(world, trader).getCompoundOrEmpty("Offers"), Path.of("wanderer-" + draw + ".nbt"));
        }
        world.getServer().saveAllChunks(false, true, false);
    }

    static void mapMarker(ServerLevel world, ItemStack stack) {
        var id = stack.get(DataComponents.MAP_ID);
        if (id == null) return;
        var player = new ServerPlayer(world.getServer(), world,
            new GameProfile(new UUID(1, 2), "MapProbe"), ClientInformation.createDefault());
        player.setItemSlot(EquipmentSlot.MAINHAND, stack.copy());
        var map = net.minecraft.world.item.MapItem.getSavedData(stack, world);
        map.tickCarriedBy(player, stack, null);
        var packet = (net.minecraft.network.protocol.game.ClientboundMapItemDataPacket) map.getUpdatePacket(id, player);
        for (var marker : packet.decorations().orElseThrow()) {
            var type = marker.type().unwrapKey().orElseThrow().identifier();
            dump.printf("marker %d %d %s %d %d %d%n", id.id(), map.scale, type,
                marker.x(), marker.y(), marker.rot());
        }
    }

    static void traderSpawns(ServerLevel world) throws Exception {
        forceArea(world, 4);
        var server = world.getServer();
        var player = anchor(world, 1, 0, -60, 0, false);
        for (int x = -48; x < 48; x++) for (int z = -48; z < 48; z++)
            world.setBlock(new BlockPos(x, -60, z), Blocks.SHORT_GRASS.defaultBlockState(), 2);
        var store = server.getDataStorage();
        var data = store.computeIfAbsent(net.minecraft.world.level.saveddata.WanderingTraderData.TYPE);
        var spawner = new net.minecraft.world.entity.npc.wanderingtrader.WanderingTraderSpawner(store);
        dump.printf("initial %d %d%n", data.spawnDelay(), data.spawnChance());
        for (boolean enabled : List.of(false, true)) {
            world.getGameRules().set(GameRules.SPAWN_WANDERING_TRADERS, enabled, server);
            for (int tick = 1; tick <= (enabled ? 2400000 : 2400); tick++) {
                int previous = data.spawnDelay();
                spawner.tick(world, true);
                if (previous != data.spawnDelay() || tick == 2400) {
                    var group = world.getEntitiesOfClass(Mob.class, player.getBoundingBox().inflate(80),
                        m -> m.getType() == EntityTypes.WANDERING_TRADER || m.getType() == EntityTypes.TRADER_LLAMA);
                    dump.printf("clock %s %d %d %d %d%n", enabled, tick, data.spawnDelay(), data.spawnChance(), group.size());
                    for (var m : group) {
                        if (m.getType() == EntityTypes.WANDERING_TRADER)
                            dump.println("site " + BuiltInRegistries.BLOCK.getKey(world.getBlockState(m.blockPosition()).getBlock()));
                        dump.println("member " + saveMob(world, m));
                        m.discard();
                    }
                    if (!group.isEmpty() && tick >= 144000) break;
                }
            }
        }
    }

    static boolean villageAward(ServerLevel world, ServerPlayer player, String path) {
        var entry = world.getServer().getAdvancements().get(Identifier.withDefaultNamespace(path));
        return player.getAdvancements().getOrStartProgress(entry).isDone();
    }

    static void builtPlots(ServerLevel world, ServerPlayer player) {
        var head = new BlockPos(8, 85, 8);
        player.setPos(9.5, 84, 9.5);
        var area = player.getBoundingBox().inflate(8);
        for (var block : List.of(Blocks.SNOW_BLOCK, Blocks.IRON_BLOCK)) {
            for (var direction : net.minecraft.core.Direction.values()) {
                var body = head.relative(direction);
                var feet = body.relative(direction);
                world.setBlock(body, block.defaultBlockState(), 3);
                world.setBlock(feet, block.defaultBlockState(), 3);
                if (block == Blocks.IRON_BLOCK) {
                    var side = direction.getAxis() == net.minecraft.core.Direction.Axis.X
                        ? net.minecraft.core.Direction.UP : net.minecraft.core.Direction.EAST;
                    world.setBlock(body.relative(side), block.defaultBlockState(), 3);
                    world.setBlock(body.relative(side.getOpposite()), block.defaultBlockState(), 3);
                }
                world.setBlock(head, Blocks.CARVED_PUMPKIN.defaultBlockState(), 3);
                var guard = world.getEntitiesOfClass(Mob.class, area, m -> m.getType() == EntityTypes.IRON_GOLEM || m.getType() == EntityTypes.SNOW_GOLEM).getFirst();
                dump.printf("built %s %s %.2f %.2f %.2f %b %b%n", BuiltInRegistries.ENTITY_TYPE.getKey(guard.getType()),
                    direction, guard.getX(), guard.getY(), guard.getZ(),
                    world.isEmptyBlock(head) && world.isEmptyBlock(body) && world.isEmptyBlock(feet),
                    villageAward(world, player, "adventure/summon_iron_golem"));
                guard.discard();
            }
        }
        var guard = placeMob(world, EntityTypes.IRON_GOLEM.create(world, EntitySpawnReason.COMMAND), 8.5,84,8.5);
        var client = new CombatClient();
        var victim = client.join(world, "Defence");
        victim.setPos(9.5,84,8.5);
        victim.setDeltaMovement(Vec3.ZERO);
        victim.setOnGround(false);
        client.drain();
        guard.doHurtTarget(world, victim);
        dump.printf("lift %.4f %s%n", victim.getDeltaMovement().y, client.drain());
        world.getServer().getPlayerList().remove(victim);
        guard.discard();
        for (var floor : List.of(Blocks.GLASS, Blocks.OAK_LEAVES, Blocks.ICE)) {
            world.setBlock(head.below(), floor.defaultBlockState(), 2);
            var snow = placeMob(world, EntityTypes.SNOW_GOLEM.create(world, EntitySpawnReason.COMMAND), 8.5,85,8.5);
            snow.setNoAi(true);
            snow.tick();
            dump.printf("trail %s %b%n", BuiltInRegistries.BLOCK.getKey(floor), world.getBlockState(head).is(Blocks.SNOW));
            snow.discard();
            world.setBlock(head, Blocks.AIR.defaultBlockState(), 2);
        }
        var nether = world.getServer().getLevel(Level.NETHER);
        var snow = placeMob(nether, EntityTypes.SNOW_GOLEM.create(nether, EntitySpawnReason.COMMAND), 8.5,120,8.5);
        snow.setNoAi(true);
        snow.tick();
        dump.printf("melt %.1f%n", snow.getHealth());
        snow.discard();
    }

    static void defenderPlots(ServerLevel world, ServerPlayer player) throws Exception {
        var server = world.getServer();
        var area = new net.minecraft.world.phys.AABB(-10, -64, -10, 46, -40, 30);
        player.setPos(8.5, -60, -9.5);
        for (String plot : List.of("stone", "glass", "glowstone", "smooth_stone_slab", "sea_lantern", "pits", "hill",
                "magma_block", "ochre_froglight", "barrier", "tnt", "soul_sand", "mud", "top_stairs", "glass_roof", "leaf_roof")) {
            for (int x = 0; x <= 16; x++) for (int z = 0; z <= 16; z++) {
                int top = switch (plot) {
                    case "pits" -> x % 2 == 0 && z % 2 == 0 ? -62 : -61;
                    case "hill" -> -61 + x / 3;
                    default -> -61;
                };
                var ground = switch (plot) {
                    case "hill", "pits", "glass_roof", "leaf_roof" -> Blocks.STONE.defaultBlockState();
                    case "top_stairs" -> Blocks.OAK_STAIRS.defaultBlockState().setValue(BlockStateProperties.HALF,
                        net.minecraft.world.level.block.state.properties.Half.TOP);
                    default -> BuiltInRegistries.BLOCK.getValue(Identifier.parse(plot)).defaultBlockState();
                };
                for (int y = -62; y <= -55; y++) {
                    var state = y <= top ? ground : Blocks.AIR.defaultBlockState();
                    if (y == -56 && plot.equals("glass_roof")) state = Blocks.GLASS.defaultBlockState();
                    if (y == -56 && plot.equals("leaf_roof"))
                        state = Blocks.OAK_LEAVES.defaultBlockState().setValue(BlockStateProperties.PERSISTENT, true);
                    world.setBlock(new BlockPos(x, y, z), state, 2);
                }
            }
            int found = 0, low = 0;
            for (int i = 0; i < 40; i++) {
                var v = placeMob(world, villager(world, "none", 1, new CompoundTag()), 8.5, -60, 8.5);
                v.getBrain().setMemory(net.minecraft.world.entity.ai.memory.MemoryModuleType.LAST_SLEPT, world.getGameTime());
                v.spawnGolemIfNeeded(world, world.getGameTime(), 1);
                for (var g : world.getEntitiesOfClass(Mob.class, area, m -> m.getType() == EntityTypes.IRON_GOLEM)) {
                    found++;
                    if (g.getY() < (plot.endsWith("_roof") ? -56 : -60)) low++;
                    g.discard();
                }
                v.discard();
            }
            dump.printf("ground %s %d %d%n", plot, found, low);
        }
        for (int x = 0; x <= 40; x++) for (int z = 0; z <= 16; z++)
            for (int y = -61; y <= -55; y++)
                world.setBlock(new BlockPos(x, y, z), (y == -61 ? Blocks.STONE : Blocks.AIR).defaultBlockState(), 2);
        for (boolean defend : new boolean[]{true, false}) {
            for (int d : defend ? new int[]{6, 12, 20, 30} : new int[]{12, 15, 18, 24}) {
                player.setPos(defend ? 8.5 + d : 8.5, -60, defend ? 8.5 : -20);
                var golem = placeMob(world, EntityTypes.IRON_GOLEM.create(world, EntitySpawnReason.COMMAND), 8.5,-60,8.5);
                var gossip = new CompoundTag();
                gossip.putString("Type", "major_negative");
                gossip.putInt("Value", 100);
                gossip.putIntArray("Target", new int[]{0,0,0,701});
                var list = new ListTag();
                list.add(gossip);
                var tag = new CompoundTag();
                tag.put("Gossips", list);
                Mob other = defend ? placeMob(world, villager(world, "none", 1, tag), 7.5,-60,8.5)
                    : placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 8.5 + d,-60,8.5);
                other.setNoAi(true);
                for (int t = 0; t < 200 && golem.getTarget() == null; t++) {
                    golem.setPos(8.5,-60,8.5);
                    world.tickNonPassenger(golem);
                }
                dump.printf("%s %d %b%n", defend ? "defend" : "hunt", d, golem.getTarget() == (defend ? player : other));
                other.discard();
                golem.discard();
            }
        }
        var wanderer = EntityTypes.WANDERING_TRADER.create(world, EntitySpawnReason.COMMAND);
        var home = new CompoundTag();
        home.putIntArray("wander_target", new int[]{8,-60,8});
        wanderer.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), home));
        placeMob(world, wanderer, 8.5,-60,8.5);
        for (int t = 0; t < 20; t++) world.tickNonPassenger(wanderer);
        dump.println("wander " + saveMob(world, wanderer).getIntArray("wander_target").isPresent());
        wanderer.setPos(14.5, -60, 8.5);
        for (int t = 0; t < 40; t++) {
            wanderer.setOnGround(true);
            world.tickNonPassenger(wanderer);
        }
        dump.println("return " + (wanderer.getX() < 14.5));
        wanderer.discard();
        // Ask the avoidance goals directly so random strolling cannot look like flight.
        var goals = Mob.class.getDeclaredField("goalSelector");
        goals.setAccessible(true);
        for (var type : List.of(EntityTypes.ZOMBIE, EntityTypes.ZOMBIFIED_PIGLIN, EntityTypes.EVOKER,
                EntityTypes.VINDICATOR, EntityTypes.VEX, EntityTypes.PILLAGER, EntityTypes.ILLUSIONER, EntityTypes.ZOGLIN)) {
            int radius = type == EntityTypes.PILLAGER ? 15 : type == EntityTypes.ZOGLIN ? 10 :
                type == EntityTypes.EVOKER || type == EntityTypes.ILLUSIONER ? 12 : 8;
            for (double distance : new double[]{radius - 0.5, radius + 0.5}) {
                var trader = placeMob(world, EntityTypes.WANDERING_TRADER.create(world, EntitySpawnReason.COMMAND), 8.5,-60,8.5);
                trader.setOnGround(true);
                var enemy = placeMob(world, type.create(world, EntitySpawnReason.COMMAND), 8.5 + distance,-60,8.5);
                var selector = (net.minecraft.world.entity.ai.goal.GoalSelector) goals.get(trader);
                var avoid = new ArrayList<net.minecraft.world.entity.ai.goal.Goal>();
                selector.removeAllGoals(goal -> {
                    if (goal instanceof net.minecraft.world.entity.ai.goal.AvoidEntityGoal<?>) avoid.add(goal);
                    return false;
                });
                boolean active = false;
                for (int i = 0; i < 40 && !active; i++) active = avoid.stream().anyMatch(goal -> goal.canUse());
                dump.printf("avoid %s %.1f %b%n", BuiltInRegistries.ENTITY_TYPE.getKey(type), distance, active);
                enemy.discard();
                trader.discard();
            }
        }
        for (boolean hurt : List.of(false, true)) {
            var trader = placeMob(world, EntityTypes.WANDERING_TRADER.create(world, EntitySpawnReason.COMMAND), 8.5,-60,8.5);
            var enemy = placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 11.5,-60,8.5);
            enemy.setNoAi(true);
            if (hurt) {
                trader.hurtServer(world, world.damageSources().mobAttack(enemy), 1);
                trader.setDeltaMovement(Vec3.ZERO);
                enemy.discard();
            }
            double travelled = 0;
            for (int t = 0; t < 40; t++) {
                trader.setOnGround(true);
                world.tickNonPassenger(trader);
                travelled = Math.max(travelled, Math.hypot(trader.getX() - 8.5, trader.getZ() - 8.5));
            }
            dump.printf("flee %b %b%n", hurt, hurt ? travelled > 1 : trader.getX() < 8.5);
            trader.discard();
            enemy.discard();
        }
        var snow = placeMob(world, EntityTypes.SNOW_GOLEM.create(world, EntitySpawnReason.COMMAND), 8.5,-60,8.5);
        var zombie = placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 14.5,-60,8.5);
        for (int i = 0; i < 400; i++) snow.performRangedAttack(zombie, 1);
        var shots = world.getEntities(snow, area, e -> e.getType() == EntityTypes.SNOWBALL);
        var mean = shots.stream().map(Entity::getDeltaMovement).reduce(Vec3.ZERO, Vec3::add).scale(1.0 / shots.size());
        dump.printf("aim %.5f %.5f %.5f%n", mean.x, mean.y, mean.z);
        for (String biome : List.of("plains","desert","snowy_plains","swamp","savanna","jungle","taiga")) {
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
                "fillbiome 0 76 0 15 83 15 minecraft:" + biome);
            for (var reason : List.of(EntitySpawnReason.NATURAL, EntitySpawnReason.COMMAND)) {
                var jobs = new java.util.TreeSet<String>();
                var kinds = new java.util.TreeSet<String>();
                for (int i = 0; i < 256; i++) {
                    var mob = EntityTypes.ZOMBIE_VILLAGER.create(world, reason);
                    mob.setPos(8.5,80,8.5);
                    mob.finalizeSpawn(world, world.getCurrentDifficultyAt(mob.blockPosition()), reason, null);
                    mob.stopRiding();
                    var data = saveMob(world, mob).getCompoundOrEmpty("VillagerData");
                    jobs.add(data.getStringOr("profession", ""));
                    kinds.add(data.getStringOr("type", ""));
                }
                dump.printf("infected_spawn %s %s %s %s%n", biome, reason, String.join(",", kinds), String.join(",", jobs));
            }
        }
    }

    static void villageMobs(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var player = anchor(world, 700, 8.5, -60, 8.5, false);
        player.setGameMode(GameType.SURVIVAL);
        var hand = InteractionHand.MAIN_HAND;
        var area = player.getBoundingBox().inflate(16);
        for (var difficulty : Difficulty.values()) {
            world.getServer().setDifficulty(Difficulty.HARD, true);
            var zombie = placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 9.5, -60, 8.5);
            world.getServer().setDifficulty(difficulty, true);
            int infected = 0;
            for (int i = 0; i < 32; i++) {
                var v = placeMob(world, villager(world, "farmer", 2, new CompoundTag()), 10.5, -60, 8.5);
                v.getOffers();
                v.setHealth(1);
                zombie.doHurtTarget(world, v);
                v.discard();
                for (var other : world.getEntitiesOfClass(Mob.class, area, m -> m.getType() == EntityTypes.ZOMBIE_VILLAGER)) {
                    infected++;
                    if (difficulty == Difficulty.HARD && i == 0) {
                        dump.println("infected " + saveMob(world, other));
                        other.setItemSlot(EquipmentSlot.HEAD, new ItemStack(Items.IRON_HELMET));
                        other.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.IRON_SHOVEL));
                        other.setGuaranteedDrop(EquipmentSlot.MAINHAND);
                        other.addEffect(new MobEffectInstance(MobEffects.WEAKNESS, 100));
                        player.setItemInHand(hand, new ItemStack(Items.GOLDEN_APPLE));
                        player.interactOn(other, hand, Vec3.ZERO);
                        var saved = saveMob(world, other);
                        dump.println("curing " + saved);
                        saved.putInt("ConversionTime", 3);
                        other.discard();
                        var copy = EntityTypes.ZOMBIE_VILLAGER.create(world, EntitySpawnReason.LOAD);
                        copy.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), saved));
                        world.addFreshEntity(copy);
                        for (int t = 1; t <= 4 && !copy.isRemoved(); t++) {
                            copy.tick();
                            dump.printf("cure %d %d%n", t, saveMob(world, copy).getIntOr("ConversionTime", -1));
                        }
                        for (var cured : world.getEntitiesOfClass(Villager.class, area, Entity::isAlive)) {
                            dump.println("cured " + saveMob(world, cured));
                            dump.println("cure_award " + villageAward(world, player, "story/cure_zombie_villager"));
                            for (var item : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, area)) {
                                dump.println("cure_drop " + item.getItem().getItem());
                                item.discard();
                            }
                            cured.discard();
                        }
                        copy.discard();
                    }
                    other.discard();
                }
            }
            zombie.discard();
            dump.printf("infection %s %d%n", difficulty, infected);
        }
        var time = world.getServer().getWorldData().overworldData();
        for (boolean panic : List.of(true, false)) {
            int threshold = panic ? 3 : 5;
            for (int count = threshold - 1; count <= threshold; count++) {
                var group = new ArrayList<Villager>();
                for (int i = 0; i < count; i++) {
                    var tag = new CompoundTag();
                    var memories = new CompoundTag();
                    var slept = new CompoundTag();
                    slept.putLong("value", 2999);
                    memories.put("minecraft:last_slept", slept);
                    var brain = new CompoundTag();
                    brain.put("memories", memories);
                    tag.put("Brain", brain);
                    group.add(placeMob(world, villager(world, "none", 1, tag), 8.5 + i * 0.5, -60, 8.5));
                }
                var threat = placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 6.5, -60, 8.5);
                if (!panic) threat.discard();
                restockClock(world, "gather", 3000, 9500);
                int first = -1;
                for (int t = 1; t <= 1200; t++) {
                    time.setGameTime(3000 + t);
                    for (int i = 0; i < count; i++) {
                        var v = group.get(i);
                        v.setPos(8.5 + i * 0.5, -60, 8.5);
                        v.setOnGround(true);
                        world.tickNonPassenger(v);
                    }
                    var golems = world.getEntitiesOfClass(Mob.class, area.inflate(8), m -> m.getType() == EntityTypes.IRON_GOLEM);
                    if (!golems.isEmpty()) {
                        first = t;
                        dump.println("guard " + saveMob(world, golems.getFirst()));
                        golems.forEach(Entity::discard);
                        break;
                    }
                }
                dump.printf("gather %b %d %d%n", panic, count, first);
                threat.discard();
                group.forEach(Entity::discard);
            }
        }
        var iron = placeMob(world, EntityTypes.IRON_GOLEM.create(world, EntitySpawnReason.COMMAND), 10.5, -60, 8.5);
        iron.setHealth(40);
        player.setItemInHand(hand, new ItemStack(Items.IRON_INGOT, 2));
        player.interactOn(iron, hand, Vec3.ZERO);
        dump.printf("repair %.0f %d%n", iron.getHealth(), player.getItemInHand(hand).getCount());
        iron.discard();
        var snow = placeMob(world, EntityTypes.SNOW_GOLEM.create(world, EntitySpawnReason.COMMAND), 10.5, -60, 8.5);
        player.setItemInHand(hand, new ItemStack(Items.SHEARS));
        player.interactOn(snow, hand, Vec3.ZERO);
        snow.tick();
        dump.println("snow " + saveMob(world, snow));
        var target = placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 13.5, -60, 8.5);
        target.setNoAi(true);
        for (int t = 1; t <= 100; t++) {
            snow.setPos(10.5, -60, 8.5);
            world.tickNonPassenger(snow);
            var balls = world.getEntities(snow, area, e -> e.getType() == EntityTypes.SNOWBALL);
            if (!balls.isEmpty()) {
                dump.printf("snowball %d %b%n", t, world.getBlockState(snow.blockPosition()).is(Blocks.SNOW));
                balls.forEach(Entity::discard);
            }
        }
        target.discard();
        snow.discard();
        var visitor = placeMob(world, EntityTypes.WANDERING_TRADER.create(world, EntitySpawnReason.COMMAND), 10.5, -60, 8.5);
        for (int hour : new int[]{18000, 6000}) {
            restockClock(world, "visitor", 0, hour);
            world.updateSkyBrightness();
            boolean hidden = visitor.isInvisible();
            int start = 0;
            for (int t = 1; t <= 120; t++) {
                visitor.setOnGround(true);
                visitor.setPos(10.5, -60, 8.5);
                world.tick(() -> true);
                if (start == 0 && visitor.isUsingItem()) start = visitor.tickCount;
                if (visitor.isInvisible() != hidden) {
                    dump.printf("drink %d %d %b%n", hour, visitor.tickCount - start, visitor.isInvisible());
                    break;
                }
            }
        }
        visitor.discard();
        var trader = EntityTypes.WANDERING_TRADER.create(world, EntitySpawnReason.COMMAND);
        var tag = new CompoundTag();
        tag.putInt("DespawnDelay", 4);
        trader.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), tag));
        placeMob(world, trader, 10.5, -60, 8.5);
        trader.getOffers();
        NbtIo.write(saveMob(world, trader).getCompoundOrEmpty("Offers"), Path.of("stock.nbt"));
        dump.println("stock stock.nbt");
        for (int t = 1; t <= 4; t++) {
            trader.tick();
            dump.printf("trader %d %d%n", t, saveMob(world, trader).getIntOr("DespawnDelay", -1));
        }
        defenderPlots(world, player);
        builtPlots(world, player);
    }

    static void villageWork(ServerLevel world) throws Exception {
        var server = world.getServer();
        var time = server.getWorldData().overworldData();
        world.getGameRules().set(GameRules.ADVANCE_TIME, false, server);
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        world.getGameRules().set(GameRules.MOB_GRIEFING, true, server);
        restockClock(world, "work", 1000, 3000);
        world.getChunk(0, 0);
        var manager = ServerLevel.class.getDeclaredField("entityManager");
        manager.setAccessible(true);
        var sections = (PersistentEntitySectionManager<?>) manager.get(world);
        sections.updateChunkStatus(new ChunkPos(0, 0), Visibility.TRACKED);
        var job = new BlockPos(9, -60, 8);
        var crop = new BlockPos(8, -60, 9);
        var source = server.createCommandSourceStack().withSuppressedOutput();
        for (int seeds : new int[]{10, 11, 30, 64}) {
            world.setBlockAndUpdate(job, Blocks.COMPOSTER.defaultBlockState());
            world.setBlockAndUpdate(crop.below(), Blocks.FARMLAND.defaultBlockState());
            server.getCommands().performPrefixedCommand(source, "setblock 8 -60 9 wheat[age=7]");
            var farmer = restockTrader(world, 4, 0, 1000, job);
            var saved = saveMob(world, farmer);
            var inventory = new ListTag();
            for (var stack : List.of(new ItemStack(Items.WHEAT_SEEDS, seeds), new ItemStack(Items.WHEAT, 15))) {
                inventory.add(ItemStack.CODEC.encodeStart(world.registryAccess().createSerializationContext(
                    net.minecraft.nbt.NbtOps.INSTANCE), stack).getOrThrow());
            }
            saved.put("Inventory", inventory);
            farmer.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), saved));
            placeMob(world, farmer, 8.5, -60, 8.5);
            String last = "";
            for (int tick = 1000; tick < 3000; tick++) {
                time.setGameTime(tick);
                farmer.setPos(8.5, -60, 9.2);
                farmer.setDeltaMovement(Vec3.ZERO);
                farmer.setOnGround(true);
                world.tickNonPassenger(farmer);
                var now = saveMob(world, farmer);
                String line = world.getBlockState(crop) + " " + world.getBlockState(job) + " "
                    + now.getListOrEmpty("Inventory") + " " + now.getIntOr("RestocksToday", 0);
                if (!line.equals(last)) dump.printf("farm %d %d %s%n", seeds, tick, line);
                last = line;
            }
            farmer.discard();
        }
        // Compare the distribution of one visit. Give each farmer 20
        // spare seeds, with nothing to plant or pick up in the pen.
        world.setBlockAndUpdate(crop.below(), Blocks.DIRT.defaultBlockState());
        world.setBlockAndUpdate(crop, Blocks.AIR.defaultBlockState());
        var visits = new int[8];
        for (int sample = 0; sample < 256; sample++) {
            world.setBlockAndUpdate(job, Blocks.COMPOSTER.defaultBlockState());
            var farmer = restockTrader(world, 4, 0, 1000, job);
            var saved = saveMob(world, farmer);
            var inventory = new ListTag();
            var seeds = new ItemStack(Items.WHEAT_SEEDS, 30);
            inventory.add(ItemStack.CODEC.encodeStart(world.registryAccess().createSerializationContext(
                net.minecraft.nbt.NbtOps.INSTANCE), seeds).getOrThrow());
            saved.put("Inventory", inventory);
            farmer.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), saved));
            placeMob(world, farmer, 8.5, -60, 8.5);
            for (int tick = 1000; tick < 1100; tick++) {
                time.setGameTime(tick);
                farmer.setPos(8.5, -60, 8.5);
                farmer.setDeltaMovement(Vec3.ZERO);
                farmer.setOnGround(true);
                world.tickNonPassenger(farmer);
                if (farmer.getOffers().getFirst().getUses() == 0) break;
            }
            visits[world.getBlockState(job).getValue(net.minecraft.world.level.block.ComposterBlock.LEVEL)]++;
            farmer.discard();
        }
        for (int i = 0; i < visits.length; i++) dump.printf("compost %d %d%n", i, visits[i]);
        world.setBlockAndUpdate(job, Blocks.AIR.defaultBlockState());
        var nbt = new CompoundTag();
        var gossip = new CompoundTag();
        gossip.putString("Type", "minor_negative");
        gossip.putInt("Value", 60);
        gossip.putIntArray("Target", new int[]{1,2,3,4});
        var list = new ListTag();
        list.add(gossip);
        nbt.put("Gossips", list);
        var a = placeMob(world, villager(world, "none", 1, nbt), 8.5, -60, 8.5);
        var b = placeMob(world, villager(world, "none", 1, new CompoundTag()), 9.5, -60, 8.5);
        restockClock(world, "meet", 3000, 9500);
        for (int tick = 3000; tick < 5000; tick++) {
            time.setGameTime(tick);
            for (var v : List.of(a,b)) {
                v.setPos(v == a ? 8.5 : 9.5, -60, 8.5);
                v.setOnGround(true);
                world.tickNonPassenger(v);
            }
            var news = saveMob(world, b).getListOrEmpty("Gossips");
            if (!news.isEmpty()) {
                dump.printf("gossip %d %s%n", tick, news);
                break;
            }
        }
        a.discard();
        b.discard();
        var zombie = placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 12.5, -60, 8.5);
        zombie.setNoAi(true);
        for (int distance : new int[]{4, 8, 9}) {
            zombie.setPos(6.5 + distance, -60, 8.5);
            var v = placeMob(world, villager(world, "none", 1, new CompoundTag()), 6.5, -60, 8.5);
            for (int i = 0; i < 100; i++) {
                time.setGameTime(5000 + i);
                v.setOnGround(true);
                world.tickNonPassenger(v);
                if (i % 10 == 9) dump.printf("danger %d %d %s%n", distance, i+1, vector(v.position()));
            }
            v.discard();
        }
    }

    static void village(ServerLevel world) throws Exception {
        var server = world.getServer();
        var time = server.getWorldData().overworldData();
        world.getGameRules().set(GameRules.ADVANCE_TIME, false, server);
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        restockClock(world, "village", 1000, 3000);
        var manager = ServerLevel.class.getDeclaredField("entityManager");
        manager.setAccessible(true);
        var sections = (PersistentEntitySectionManager<?>) manager.get(world);
        var job = new BlockPos(17, -60, 8);
        var bed = job.south(2);
        var bell = job.north(2);
        world.getChunk(0, 0);
        world.getChunk(1, 0);
        world.setBlockAndUpdate(job, Blocks.COMPOSTER.defaultBlockState());
        var source = server.createCommandSourceStack().withSuppressedOutput();
        server.getCommands().performPrefixedCommand(source, "setblock 17 -60 11 red_bed[facing=north,part=foot]");
        server.getCommands().performPrefixedCommand(source, "setblock 17 -60 10 red_bed[facing=north,part=head]");
        world.setBlockAndUpdate(bell, Blocks.BELL.defaultBlockState());
        var a = placeMob(world, villager(world, "none", 1, new CompoundTag()), 16.5, -60, 8.5);
        var b = placeMob(world, villager(world, "none", 1, new CompoundTag()), 18.5, -60, 8.5);
        sections.updateChunkStatus(a.chunkPosition(), Visibility.TRACKED);
        for (int i = 0; i < 400; i++) {
            time.setGameTime(1000 + i);
            for (var v : i < 100 ? List.of(a) : List.of(a, b)) {
                v.setPos(v == a ? 16.5 : 18.5, -60, 8.5);
                v.setDeltaMovement(Vec3.ZERO);
                v.setOnGround(true);
                world.tickNonPassenger(v);
            }
        }
        var owner = memories(world, a).contains("minecraft:job_site") ? a : b;
        var rival = owner == a ? b : a;
        claimRow(world, "owner", owner, job, bed, bell);
        if (!memories(world, owner).contains("minecraft:job_site")) throw new IllegalStateException("No job");
        claimRow(world, "rival", rival, job, bed, bell);
        rival.discard();
        var other = placeMob(world, villager(world, "none", 1, new CompoundTag()), 18.5, -60, 8.5);
        owner.setPos(15.5, -60, 8.5);
        sections.updateChunkStatus(owner.chunkPosition(), Visibility.TRACKED);
        sections.updateChunkStatus(owner.chunkPosition(), Visibility.HIDDEN);
        sections.saveAll();
        if (!owner.isRemoved()) throw new IllegalStateException("Owner still active");
        server.saveAllChunks(false, true, false);
        for (int i = 1; i <= 48000; i++) {
            time.setGameTime(1400 + i);
            other.setPos(18.5, -60, 8.5);
            other.setDeltaMovement(Vec3.ZERO);
            other.setOnGround(true);
            world.tickNonPassenger(other);
            if (i == 1 || i == 200 || i % 12000 == 0) claimRow(world, "unloaded_" + i, other, job, bed, bell);
        }
        world.setBlockAndUpdate(job, Blocks.AIR.defaultBlockState());
        world.setBlockAndUpdate(job, Blocks.COMPOSTER.defaultBlockState());
        for (int i = 1; i <= 400; i++) {
            time.setGameTime(49400 + i);
            other.setPos(18.5, -60, 8.5);
            other.setOnGround(true);
            world.tickNonPassenger(other);
        }
        claimRow(world, "replaced", other, job, bed, bell);
    }

    static CompoundTag memories(ServerLevel world, Villager v) {
        return saveMob(world, v).getCompoundOrEmpty("Brain").getCompoundOrEmpty("memories");
    }

    static void claimRow(ServerLevel world, String stage, Villager v, BlockPos... sites) {
        var mem = memories(world, v);
        dump.printf("claims %s %b %b %b", stage, mem.contains("minecraft:job_site"),
            mem.contains("minecraft:home"), mem.contains("minecraft:meeting_point"));
        for (var site : sites) dump.printf(" %d", world.getPoiManager().getCountInRange(type -> true, site, 0, net.minecraft.world.entity.ai.village.poi.PoiManager.Occupancy.HAS_SPACE));
        dump.println();
        dump.println(mem);
        dump.flush();
    }

    static void villagerRestock(ServerLevel world) {
        var server = world.getServer();
        var time = server.getWorldData().overworldData();
        world.getGameRules().set(GameRules.ADVANCE_TIME, false, server);
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);

        // Drive the two clocks independently to isolate the exact restock boundaries.
        var trader = restockTrader(world, 4, 0, 0, null);
        for (int tick = 1000; tick <= 15_405; ++tick) {
            switch (tick) {
                case 1000 -> restockClock(world, "limits", tick, 3000);
                case 3403 -> restockClock(world, "limits", tick, 27_000);
                case 3404 -> restockClock(world, "limits", tick, 51_000);
            }
            time.setGameTime(tick);
            if (tick == 1001 || tick == 3402 || tick == 3404) {
                trader.getOffers().getFirst().setToOutOfStock();
                dump.printf("sellout limits %d%n", tick);
            }
            restockCheck(world, trader, "limits", tick);
        }

        // Leave partially used offers untouched until the elapsed-time reset.
        for (int completed = 0; completed <= 2; ++completed) {
            trader = restockTrader(world, 2, completed, 500, null);
            var scenario = "completed_" + completed;
            restockClock(world, scenario, 12_501, 51_000);
            for (int tick = 12_501; tick <= 12_503; ++tick) {
                time.setGameTime(tick);
                restockCheck(world, trader, scenario, tick);
            }
        }

        trader = restockTrader(world, 2, 2, 500, null);
        int[] dayTimes = {51_000, 52_000, 27_000, 51_000};
        for (int i = 0; i < dayTimes.length; ++i) {
            time.setGameTime(1000 + i);
            restockClock(world, "clock_changes", 1000 + i, dayTimes[i]);
            restockCheck(world, trader, "clock_changes", 1000 + i);
        }

        // Let the ordinary brain decide whether to work with each clock and job site.
        var feet = new BlockPos(8, -60, 8);
        var near = feet.east();
        var far = feet.east(5);
        world.getChunk(0, 0);
        world.setBlockAndUpdate(near, Blocks.COMPOSTER.defaultBlockState());
        world.setBlockAndUpdate(far, Blocks.COMPOSTER.defaultBlockState());
        for (var scenario : List.of("work", "night", "unclaimed", "distant")) {
            restockClock(world, scenario, 1000, scenario.equals("night") ? 39_000 : 27_000);
            var site = scenario.equals("unclaimed") ? null : scenario.equals("distant") ? far : near;
            trader = restockTrader(world, 4, 0, 1000, site);
            for (int tick = 1000; tick <= 1399; ++tick) {
                time.setGameTime(tick);
                trader.setPos(feet.getX() + 0.5, feet.getY(), feet.getZ() + 0.5);
                trader.setDeltaMovement(Vec3.ZERO);
                trader.tick();
                restockRow(world, trader, scenario, tick, false);
            }
        }

        restockClock(world, "saved_offers", 13_000, 27_000);
        time.setGameTime(13_000);
        trader = restockTrader(world, 4, 0, 13_000, null);
        restockRow(world, trader, "saved_offers", 13_000, false);
        dump.printf("max_uses saved_offers %d%n", trader.getOffers().getFirst().getMaxUses());
        restockCheck(world, trader, "saved_offers", 13_000);
        restockCheck(world, restockTrader(world, 4, 2, Long.MAX_VALUE, null), "max_last", 13_000);
        restockCheck(world, restockTrader(world, 4, Integer.MIN_VALUE, 0, null), "min_count", 13_000);
        for (long last : new long[] {13_000, 0}) {
            var scenario = last == 0 ? "missing_missed" : "missing_recent";
            trader = restockTrader(world, 0, 0, last, null, false);
            restockRow(world, trader, scenario, 12_999, false);
            restockCheck(world, trader, scenario, 13_000);
        }

        restockClock(world, "early_work", 100, 27_000);
        trader = restockTrader(world, 4, 0, 0, near);
        for (int tick = 100; tick <= 350; ++tick) {
            time.setGameTime(tick);
            trader.setPos(feet.getX() + 0.5, feet.getY(), feet.getZ() + 0.5);
            trader.setDeltaMovement(Vec3.ZERO);
            trader.tick();
            restockRow(world, trader, "early_work", tick, false);
        }
        restockOpenMenu(world, feet, near, "open_refill", 1000, 1000, true);
        restockOpenMenu(world, feet, near, "open_missed", 13_000, 0, false);
    }

    static void tradeProgress(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getChunk(0, 0);
        var profile = new GameProfile(new UUID(1, 2), "TradeProbe");
        var player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
        player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND),
            player, CommonListenerCookie.createInitial(profile, false)) {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet) {}
        };
        player.setPos(8.5, -60, 9.5);
        player.addEffect(new MobEffectInstance(MobEffects.HERO_OF_THE_VILLAGE, 200));
        var nbt = new CompoundTag();
        var gossip = new CompoundTag();
        gossip.putString("Type", "minor_negative");
        gossip.putInt("Value", 60);
        gossip.putIntArray("Target", new int[]{0,1,0,2});
        var list = new ListTag();
        list.add(gossip);
        nbt.put("Gossips", list);
        nbt.putInt("Xp", 8);
        var trader = villager(world, "farmer", 1, nbt);
        trader.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
        var offer = trader.getOffers().stream().filter(o -> o.getXp() == 2).findFirst().orElseThrow();
        dump.printf("price %d %d%n", offer.getBaseCostA().getCount(), offer.getCostA().getCount());
        trader.notifyTrade(offer);
        for (int i = 0; i <= 55; i++) {
            if (i == 10) player.closeContainer();
            trader.setPos(8.5, -60, 8.5);
            trader.setDeltaMovement(Vec3.ZERO);
            trader.setOnGround(true);
            if (i > 0) trader.tick();
            var saved = saveMob(world, trader);
            dump.printf("progress %d %d %d %d %d %d%n", i, trader.getVillagerXp(),
                saved.getCompoundOrEmpty("VillagerData").getIntOr("level", 1), trader.getOffers().size(),
                offer.getUses(), offer.getCostA().getCount());
            if (i == 55) NbtIo.write(saved.getCompoundOrEmpty("Offers"), Path.of("progress.nbt"));
        }
    }

    static void restockOpenMenu(ServerLevel world, BlockPos feet, BlockPos site,
                                String scenario, int start, long last, boolean keepEffect) {
        var server = world.getServer();
        var time = server.getWorldData().overworldData();
        var profile = new GameProfile(UUID.randomUUID(), "RestockProbe");
        var player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
        var updates = new ArrayList<String>();
        player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND),
            player, CommonListenerCookie.createInitial(profile, false)) {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet) {
                if (packet instanceof ClientboundMerchantOffersPacket offers) {
                    var first = offers.getOffers().getFirst();
                    updates.add(first.getUses() + "," + first.getDemand() + "," + first.getCostA().getCount());
                }
            }
        };
        player.setPos(feet.getX() + 0.5, feet.getY(), feet.getZ() - 0.5);
        player.addEffect(new MobEffectInstance(MobEffects.HERO_OF_THE_VILLAGE, 200));
        restockClock(world, scenario, start, 27_000);
        time.setGameTime(start);
        var trader = restockTrader(world, 4, 0, last, site);
        trader.setPos(feet.getX() + 0.5, feet.getY(), feet.getZ() + 0.5);
        trader.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
        var menu = player.containerMenu;
        if (updates.size() != 1 || trader.getTradingPlayer() != player) {
            throw new IllegalStateException("The customer did not open a trade screen");
        }
        if (!keepEffect) player.removeEffect(MobEffects.HERO_OF_THE_VILLAGE);
        restockRow(world, trader, scenario, start - 1, false);
        for (int tick = start; tick < start + 50; ++tick) {
            time.setGameTime(tick);
            trader.setPos(feet.getX() + 0.5, feet.getY(), feet.getZ() + 0.5);
            trader.setDeltaMovement(Vec3.ZERO);
            trader.tick();
            if (updates.size() > 1 && trader.getOffers().getFirst().getUses() == 0) {
                if (player.containerMenu != menu || trader.getTradingPlayer() != player) {
                    throw new IllegalStateException("The customer lost the original trade screen");
                }
                restockRow(world, trader, scenario, tick, false);
                dump.printf("menu %s %d %s%n", scenario, tick, String.join(" ", updates));
                return;
            }
        }
        throw new IllegalStateException("The customer did not receive the new stock for " + scenario);
    }

    static void restockClock(ServerLevel world, String scenario, int tick, int dayTime) {
        var server = world.getServer();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        server.getCommands().performPrefixedCommand(source, "time set " + dayTime);
        dump.printf("clock %s %d %d%n", scenario, tick, dayTime);
    }

    static Villager restockTrader(ServerLevel world, int uses, int completed, long last, BlockPos site) {
        return restockTrader(world, uses, completed, last, site, true);
    }

    static Villager restockTrader(ServerLevel world, int uses, int completed, long last, BlockPos site,
                                  boolean savedOffers) {
        var trader = EntityTypes.VILLAGER.create(world, EntitySpawnReason.COMMAND);
        var recipes = new ListTag();
        for (int[] offer : new int[][] {{uses, 4, 10, -3}, {3, 8, 20, 2}, {0, 16, 50, 0}}) {
            var buy = new CompoundTag();
            buy.putString("id", "minecraft:wheat");
            buy.putInt("count", 20);
            var sell = new CompoundTag();
            sell.putString("id", "minecraft:emerald");
            sell.putInt("count", 1);
            var recipe = new CompoundTag();
            recipe.put("buy", buy);
            recipe.put("sell", sell);
            recipe.putInt("uses", offer[0]);
            recipe.putInt("maxUses", offer[1]);
            recipe.putInt("demand", offer[2]);
            recipe.putInt("specialPrice", offer[3]);
            recipe.putFloat("priceMultiplier", 0.05f);
            recipes.add(recipe);
        }
        var offers = new CompoundTag();
        offers.put("Recipes", recipes);
        var data = new CompoundTag();
        data.putString("type", "minecraft:plains");
        data.putString("profession", "minecraft:farmer");
        data.putInt("level", 2);
        var nbt = new CompoundTag();
        if (savedOffers) nbt.put("Offers", offers);
        nbt.put("VillagerData", data);
        nbt.putInt("Xp", 10);
        nbt.putInt("RestocksToday", completed);
        nbt.putLong("LastRestock", last);
        if (site != null) {
            var position = new CompoundTag();
            position.putString("dimension", "minecraft:overworld");
            position.putIntArray("pos", new int[] {site.getX(), site.getY(), site.getZ()});
            var job = new CompoundTag();
            job.put("value", position);
            var memories = new CompoundTag();
            memories.put("minecraft:job_site", job);
            var brain = new CompoundTag();
            brain.put("memories", memories);
            nbt.put("Brain", brain);
        }
        trader.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), nbt));
        return trader;
    }

    static void restockCheck(ServerLevel world, Villager trader, String scenario, int tick) {
        boolean filled = trader.shouldRestock(world);
        if (filled) trader.restock();
        restockRow(world, trader, scenario, tick, filled);
    }

    static void restockRow(ServerLevel world, Villager trader, String scenario, int tick, boolean filled) {
        var saved = saveMob(world, trader);
        dump.printf("restock %s %d %b %d %d", scenario, tick, filled,
            saved.getIntOr("RestocksToday", 0), saved.getLongOr("LastRestock", 0));
        for (var row : saved.getCompoundOrEmpty("Offers").getListOrEmpty("Recipes")) {
            var offer = (CompoundTag) row;
            dump.printf(" %d,%d,%d", offer.getIntOr("uses", 0), offer.getIntOr("demand", 0),
                offer.getIntOr("specialPrice", 0));
        }
        dump.println();
    }

    // Count the two categories before either half has had a chance to despawn.
    static void despawnJockeys(ServerLevel world, ServerPlayer player) {
        var chunk = world.getChunk(0, 0);
        NaturalSpawner.ChunkGetter loaded = (pos, consume) -> {
            if (pos == chunk.getPos().pack()) consume.accept(chunk);
        };
        for (int distance : new int[]{400, 64}) {
            player.setPos(8.5 + distance, 100, 8.5);
            for (var kind : List.of("chicken", "plain", "spider", "strider", "zoglin"))
                despawnPair(world, player, loaded, kind, distance);
        }
    }

    static void despawnPair(ServerLevel world, ServerPlayer player, NaturalSpawner.ChunkGetter loaded,
                            String kind, int distance) {
        Mob root = switch (kind) {
            case "spider" -> EntityTypes.SPIDER.create(world, EntitySpawnReason.NATURAL);
            case "strider" -> EntityTypes.STRIDER.create(world, EntitySpawnReason.NATURAL);
            case "zoglin" -> EntityTypes.ZOGLIN.create(world, EntitySpawnReason.NATURAL);
            default -> EntityTypes.CHICKEN.create(world, EntitySpawnReason.NATURAL);
        };
        Mob rider = switch (kind) {
            case "chicken" -> EntityTypes.ZOMBIE.create(world, EntitySpawnReason.NATURAL);
            case "spider" -> EntityTypes.SKELETON.create(world, EntitySpawnReason.NATURAL);
            case "strider" -> EntityTypes.ZOMBIFIED_PIGLIN.create(world, EntitySpawnReason.NATURAL);
            default -> null;
        };
        if (kind.equals("chicken")) {
            ((net.minecraft.world.entity.animal.chicken.Chicken) root).setChickenJockey(true);
            rider.setBaby(true);
        }
        if (kind.equals("zoglin")) root.setLeashedTo(player, false);
        root.setPos(8.5, 100, 8.5);
        world.addFreshEntity(root);
        if (rider != null) {
            rider.setPos(8.5, 101, 8.5);
            world.addFreshEntity(rider);
            if (!rider.startRiding(root, true, false)) throw new IllegalStateException(kind);
        }
        if (distance == 64) {
            root.getRandom().setSeed(42);
            if (rider != null) rider.getRandom().setSeed(73);
            for (int i = 0; i < 16384 && !root.isRemoved(); i++) {
                if (rider != null) {
                    rider.setNoActionTime(700);
                    rider.checkDespawn();
                }
                root.setNoActionTime(700);
                root.checkDespawn();
            }
            boolean seatedGone = rider != null && rider.isRemoved();
            if (rider != null) for (int i = 0; i < 16384 && !rider.isRemoved(); i++) {
                rider.setNoActionTime(700);
                rider.checkDespawn();
            }
            dump.printf("random %s %s %s %s%n", kind, root.isRemoved(), seatedGone, rider == null ? "-" : rider.isRemoved());
        } else {
            var counts = NaturalSpawner.createState(289, world, loaded,
                new LocalMobCapCalculator(world.getChunkSource().chunkMap)).getMobCategoryCounts();
            if (rider != null) rider.checkDespawn();
            boolean seatedGone = rider != null && rider.isRemoved();
            root.checkDespawn();
            if (rider != null) {
                var after = NaturalSpawner.createState(289, world, loaded,
                    new LocalMobCapCalculator(world.getChunkSource().chunkMap)).getMobCategoryCounts();
                dump.printf("passenger %s %s %d%n", kind, seatedGone, after.getInt(MobCategory.MONSTER));
                if (!rider.isRemoved()) rider.checkDespawn();
            }
            dump.printf("despawn %s %d %d %s %s%n", kind, counts.getInt(MobCategory.CREATURE),
                counts.getInt(MobCategory.MONSTER), root.isRemoved(), rider == null ? "-" : rider.isRemoved());
        }
        root.discard();
        if (rider != null) rider.discard();
    }

    static int droppedLeads(ServerLevel world) {
        var items = world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class,
            new net.minecraft.world.phys.AABB(-16, 90, -16, 32, 110, 32), e -> e.getItem().is(Items.LEAD));
        int count = 0;
        for (var e : items) {
            count += e.getItem().getCount();
            e.discard();
        }
        return count;
    }

    static void mountedPlayer(ServerLevel world, CompoundTag group) {
        world.getServer().setDifficulty(Difficulty.NORMAL, true);
        var client = new CombatClient() {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                    io.netty.channel.ChannelFutureListener listener, boolean flush) {
                if (packet instanceof ClientboundSoundPacket p) {
                    events.add(p.getSound().value().location().getPath() + " " + p.getSource() + " " +
                        vector(new Vec3(p.getX(), p.getY(), p.getZ())) + " " + p.getVolume() + " " + p.getPitch());
                } else if (packet instanceof ClientboundBundlePacket bundle) bundle.subPackets().forEach(this::send);
            }
        };
        var p = client.join(world, "Rider");
        despawnJockeys(world, p);
        var hand = InteractionHand.MAIN_HAND;
        p.setPos(8.5, 100, 8.5);
        var cow = placeMob(world, EntityTypes.COW.create(world, EntitySpawnReason.COMMAND), 10.5, 100, 8.5);
        client.drain();
        p.setItemInHand(hand, new ItemStack(Items.LEAD));
        p.interactOn(cow, hand, Vec3.ZERO);
        dump.printf("sound attach %d %s%n", droppedLeads(world), client.drain());
        p.setItemInHand(hand, ItemStack.EMPTY);
        p.interactOn(cow, hand, Vec3.ZERO);
        dump.printf("sound release %d %s%n", droppedLeads(world), client.drain());
        cow.setLeashedTo(p, true);
        cow.setPos(21.5, 100, 8.5);
        client.drain();
        net.minecraft.world.entity.Leashable.tickLeash(world, cow);
        dump.printf("sound snap %d %s%n", droppedLeads(world), client.drain());
        cow.discard();

        var fence = new BlockPos(8, 100, 8);
        world.setBlockAndUpdate(fence, Blocks.OAK_FENCE.defaultBlockState());
        var hit = new net.minecraft.world.phys.BlockHitResult(Vec3.atCenterOf(fence), net.minecraft.core.Direction.UP, fence, false);
        p.setPos(8.5, 100, 14.5);
        var herd = new ArrayList<Mob>();
        for (double dz : new double[]{8, -7.6, -11.9, -12, -12.1}) {
            var animal = placeMob(world, EntityTypes.COW.create(world, EntitySpawnReason.COMMAND), 8.5, 100, 8.5 + dz);
            animal.setLeashedTo(p, true);
            herd.add(animal);
        }
        client.drain();
        world.getBlockState(fence).useWithoutItem(world, p, hit);
        dump.printf("sound tie %d %s%n", droppedLeads(world), client.drain());
        for (var animal : herd) {
            dump.println("range " + (animal.getZ() - 8.5) + " " + (animal.getLeashHolder() != p));
            animal.discard();
        }
        var knot = net.minecraft.world.entity.decoration.LeashFenceKnotEntity.getOrCreateKnot(world, fence);
        cow = placeMob(world, EntityTypes.COW.create(world, EntitySpawnReason.COMMAND), 10.5, 100, 8.5);
        cow.setLeashedTo(knot, true);
        p.setPos(9.5, 100, 9.5);
        client.drain();
        p.interactOn(knot, hand, Vec3.ZERO);
        dump.printf("sound take %d %s%n", droppedLeads(world), client.drain());
        p.setShiftKeyDown(true);
        p.gameMode.useItemOn(p, world, p.getItemInHand(hand), hand, hit);
        p.setShiftKeyDown(false);
        dump.printf("sound sneak %d %s%n", droppedLeads(world), client.drain());
        if (cow.getLeashHolder() == p) world.getBlockState(fence).useWithoutItem(world, p, hit);
        knot = net.minecraft.world.entity.decoration.LeashFenceKnotEntity.getOrCreateKnot(world, fence);
        client.drain();
        p.attack(knot);
        dump.printf("sound punch %d %s%n", droppedLeads(world), client.drain());
        net.minecraft.world.entity.Leashable.tickLeash(world, cow);
        dump.printf("sound after-punch %d %s%n", droppedLeads(world), client.drain());
        cow.discard();
        world.setBlockAndUpdate(fence, Blocks.AIR.defaultBlockState());

        var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, 100, 8.5);
        p.setItemInHand(hand, new ItemStack(Items.SADDLE));
        p.interactOn(pig, hand, Vec3.ZERO);
        p.setItemInHand(hand, new ItemStack(Items.CARROT_ON_A_STICK));
        p.startRiding(pig, true, false);
        pig.causeFallDamage(10., 1.f, world.damageSources().fall());
        dump.printf("fall 10 %s %s%n", pig.getHealth(), p.getHealth());
        var out = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
        p.saveWithoutId(out);
        group.put("vehicle", out.buildResult().get("RootVehicle"));
        world.getServer().getPlayerList().remove(p);
        dump.println("logout " + pig.isRemoved());
    }

    // Obstruct the actual exit chosen on the last attempt, in each direction.
    static void exits(ServerLevel world, Mob mob, ServerPlayer player, String name, int yaw) {
        var blocked = new ArrayList<BlockPos>();
        // A horse can step onto a two block wall. Obstruct that exit too.
        int wall = name.equals("skeleton_horse") ? 3 : 2;
        for (int i = 0; i < 9; ++i) {
            var at = mob.getDismountLocationForPassenger(player);
            dump.println("exit " + name + " " + yaw + " " + i + " " + vector(at));
            var pos = BlockPos.containing(at);
            if (pos.getY() != 100 || pos.equals(mob.blockPosition()) || blocked.contains(pos)) break;
            blocked.add(pos);
            for (int h = 0; h < wall; ++h) world.setBlockAndUpdate(pos.above(h), Blocks.STONE.defaultBlockState());
        }
        for (var pos : blocked) for (int h = 0; h < wall; ++h)
            world.setBlockAndUpdate(pos.above(h), Blocks.AIR.defaultBlockState());
        if (yaw == 0) for (int h : new int[]{0, 1}) {
            var pos = new BlockPos(7, 100 + h, 8);
            world.setBlockAndUpdate(pos, Blocks.STONE.defaultBlockState());
            dump.println("obstacle " + name + " " + h + " " + vector(mob.getDismountLocationForPassenger(player)));
            world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
        }
    }

    // Sample the first movement of a taut lead and a moving player's seat
    // independently of the client's vehicle physics.
    static void ridingOrder(ServerLevel world, ServerPlayer player) {
        player.setPos(8.5, 100, 8.5);
        var cow = placeMob(world, EntityTypes.COW.create(world, EntitySpawnReason.COMMAND), 15.5, 100, 8.5);
        cow.setNoGravity(false);
        cow.setYRot(0);
        cow.setYBodyRot(0);
        cow.setLeashedTo(player, false);
        world.tickNonPassenger(cow);
        dump.println("pull-tick " + vector(cow.position()) + " " + vector(cow.getDeltaMovement()));
        cow.discard();

        var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, 100, 8.5);
        pig.setNoAi(true);
        player.startRiding(pig, true, false);
        pig.positionRider(player);
        var before = vector(player.position());
        pig.setPos(8.75, 100, 8.5);
        world.tickNonPassenger(pig);
        dump.println("seat-tick " + before + " " + vector(pig.position()) + " " + vector(player.position()));
        player.stopRiding();
        pig.discard();
        player.setPos(8.5, 100, 8.5);
    }

    static void prime(ServerLevel world) {
        var tnt = new PrimedTnt(world, 12.5, 100, 8.5, null);
        tnt.setFuse(1);
        world.addFreshEntity(tnt);
    }

    // An item born during the entity pass should still be at rest at age zero.
    static void leadOrder(ServerLevel world, ServerPlayer player) {
        player.setPos(1.5, 100, 8.5);
        for (var when : List.of("snap", "between", "tnt-before", "tnt-after")) {
            if (when.equals("tnt-before")) prime(world);
            double x = when.equals("snap") ? 14.6 : 11.5;
            var cow = placeMob(world, EntityTypes.COW.create(world, EntitySpawnReason.COMMAND), x, 100, 8.5);
            cow.setNoAi(true);
            cow.setHealth(1);
            cow.setLeashedTo(player, true);
            if (when.equals("tnt-after")) prime(world);
            if (when.equals("between")) cow.hurtServer(world, world.damageSources().generic(), 5);
            for (int tick = 0; tick < 3; tick++) {
                world.tick(() -> true);
                var leads = world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class,
                    new net.minecraft.world.phys.AABB(0, 90, 0, 16, 110, 16), e -> e.getItem().is(Items.LEAD));
                if (leads.size() > 1) throw new IllegalStateException("Duplicate lead");
                var lead = leads.isEmpty() ? null : leads.getFirst();
                dump.printf("drop %s %d %s %s %d %s%n", when, tick, cow.isAlive(), cow.isLeashed(),
                    lead == null ? -1 : lead.tickCount, lead == null ? "-" : lead.getY());
            }
            cow.discard();
            droppedLeads(world);
        }
    }

    static net.minecraft.world.entity.ExperienceOrb seatOrb(ServerLevel world) {
        var orb = new net.minecraft.world.entity.ExperienceOrb(world, 9.5, 108, 8.5, 1);
        orb.setNoGravity(true);
        orb.setDeltaMovement(Vec3.ZERO);
        world.addFreshEntity(orb);
        return orb;
    }

    static Mob fallingPig(ServerLevel world, LivingEntity rider, double y) {
        var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, y, 8.5);
        pig.setNoGravity(false);
        pig.getAttribute(Attributes.MOVEMENT_SPEED).setBaseValue(0);
        rider.setPos(pig.position());
        if (!rider.startRiding(pig, true, false)) throw new IllegalStateException("Missing seat");
        return pig;
    }

    // The orb accelerates towards the seat it sees on its own turn.
    static void seatOrder(ServerLevel world, ServerPlayer player, CombatClient client) {
        for (boolean first : List.of(true, false)) {
            var orb = first ? seatOrb(world) : null;
            var pig = fallingPig(world, player, 112);
            if (!first) orb = seatOrb(world);
            for (int tick = 0; tick < 5; tick++) {
                world.tick(() -> true);
                player.doTick();
                dump.printf("orb %s %d %s %s %s%n", first ? "before" : "after", tick,
                    vector(pig.position()), vector(player.position()), vector(orb.getDeltaMovement()));
            }
            player.stopRiding();
            pig.discard();
            orb.discard();
        }
        var pig = fallingPig(world, player, 100);
        pig.hurtServer(world, world.damageSources().generic(), 20);
        for (int tick = 0; tick < 20; tick++) {
            client.events.clear();
            world.tick(() -> true);
            player.doTick();
            dump.printf("corpse %d %s %s %s %s%n", tick, pig.isRemoved(), player.isPassenger(),
                vector(player.position()), client.events.contains("teleport"));
        }
    }

    static void bounce(ServerLevel world) throws Exception {
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, world.getServer());
        forceArea(world, 0);
        // Remove voluntary jumps without disabling gravity or travel.
        var goals = Mob.class.getDeclaredField("goalSelector");
        goals.setAccessible(true);
        var player = anchor(world, 700, 1.5, 100, 8.5, false);
        var floor = new BlockPos(8, 99, 8);
        var bed = BuiltInRegistries.BLOCK.getValue(Identifier.parse("minecraft:white_bed"));
        for (var block : List.of(Blocks.SLIME_BLOCK, bed)) {
            world.setBlockAndUpdate(floor, block.defaultBlockState());
            for (int height : new int[]{1, 4, 10}) {
                var kinds = new ArrayList<>(List.of("pig", "ridden", "chicken", "slime"));
                if (block == Blocks.SLIME_BLOCK) {
                    if (height == 4) kinds.addAll(List.of("carpet", "snow"));
                    if (height == 10) kinds.add("slow_falling");
                }
                for (String kind : kinds) {
                    var cover = switch (kind) {
                        case "carpet" -> BuiltInRegistries.BLOCK
                            .getValue(Identifier.parse("minecraft:white_carpet")).defaultBlockState();
                        case "snow" -> Blocks.SNOW.defaultBlockState().setValue(
                            net.minecraft.world.level.block.state.properties.BlockStateProperties.LAYERS, 2);
                        default -> Blocks.AIR.defaultBlockState();
                    };
                    world.setBlock(floor.above(), cover, 18);
                    var type = switch (kind) {
                        case "chicken" -> EntityTypes.CHICKEN;
                        case "slime" -> EntityTypes.SLIME;
                        default -> EntityTypes.PIG;
                    };
                    boolean ridden = kind.equals("ridden");
                    var mob = ridden ? fallingPig(world, player, 100 + height)
                        : placeMob(world, type.create(world, EntitySpawnReason.COMMAND), 8.5, 100 + height, 8.5);
                    mob.setNoGravity(false);
                    mob.getAttribute(Attributes.MOVEMENT_SPEED).setBaseValue(0);
                    if (kind.equals("slow_falling")) {
                        mob.addEffect(new MobEffectInstance(MobEffects.SLOW_FALLING, 100000, 0));
                    }
                    // A size one slime can die on the highest bed drop.
                    if (mob instanceof net.minecraft.world.entity.monster.cubemob.Slime slime) slime.setSize(4, true);
                    ((net.minecraft.world.entity.ai.goal.GoalSelector) goals.get(mob)).removeAllGoals(g -> true);
                    dump.printf("drop %s %s %d%n", BuiltInRegistries.BLOCK.getKey(block).getPath(), kind, height);
                    int grounded = 0;
                    for (int tick = 0; tick < 600 && grounded < 5; tick++) {
                        world.tick(() -> true);
                        if (ridden) player.doTick();
                        dump.printf("tick %d %s %s %s %s %s%n", tick, mob.getY(), mob.getDeltaMovement().y,
                            mob.onGround(), ridden ? player.getY() : 0, ridden ? player.getDeltaMovement().y : 0);
                        grounded = mob.onGround() ? grounded + 1 : 0;
                    }
                    if (grounded < 5) throw new IllegalStateException("Did not settle: " + kind);
                    if (ridden) {
                        player.stopRiding();
                        player.setPos(1.5, 100, 8.5);
                    }
                    mob.discard();
                }
            }
        }
    }

    // Read both health values on contact, before a player can heal. Run at
    // night so that the zombie cannot take sunlight damage during the fall.
    static void landings(ServerLevel world, ServerPlayer player) {
        var floor = new BlockPos(8, 99, 8);
        var bed = BuiltInRegistries.BLOCK.getValue(Identifier.parse("minecraft:white_bed"));
        for (var block : List.of(Blocks.STONE, Blocks.HAY_BLOCK, Blocks.SLIME_BLOCK, bed)) {
            world.setBlockAndUpdate(floor, block.defaultBlockState());
            for (int height : new int[]{7, 8, 10, 13}) {
                for (boolean mounted : List.of(true, false)) {
                    LivingEntity rider = mounted ? player
                        : placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 8.5, 110, 8.5);
                    if (rider instanceof Mob mob) mob.setNoAi(true);
                    rider.setHealth(20);
                    var pig = fallingPig(world, rider, 100 + height);
                    for (int tick = 0; tick < 40 && !pig.onGround(); tick++) {
                        world.tick(() -> true);
                        if (mounted) player.doTick();
                    }
                    if (!pig.onGround()) throw new IllegalStateException("Missed the landing");
                    dump.printf("landing %s %s %d %s %s %s%n", BuiltInRegistries.BLOCK.getKey(block).getPath(),
                        mounted ? "player" : "zombie", height, pig.getHealth(), rider.getHealth(), pig.getY());
                    rider.stopRiding();
                    pig.discard();
                    if (!mounted) rider.discard();
                }
            }
        }
    }

    static void ridingTicks(ServerLevel world) {
        var server = world.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(), "time set 18000");
        for (int x = 0; x < 16; x++) for (int z = 0; z < 16; z++)
            world.setBlockAndUpdate(new BlockPos(x, 99, z), Blocks.BEDROCK.defaultBlockState());
        var client = new CombatClient() {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                    io.netty.channel.ChannelFutureListener listener, boolean flush) {
                if (packet instanceof net.minecraft.network.protocol.game.ClientboundPlayerPositionPacket)
                    events.add("teleport");
                super.send(packet, listener, flush);
            }
        };
        var player = client.join(world, "Seat");
        leadOrder(world, player);
        seatOrder(world, player, client);
        landings(world, player);
        server.getPlayerList().remove(player);
    }

    static void boats(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var player = anchor(world, 802, 4, 100, 8, false);
        player.setGameMode(GameType.SURVIVAL);
        for (var p : BlockPos.betweenClosed(4, 99, 4, 12, 99, 12))
            world.setBlock(p, Blocks.STONE.defaultBlockState(), 18);
        for (var type : List.of(EntityTypes.OAK_BOAT, EntityTypes.BAMBOO_RAFT,
                EntityTypes.OAK_CHEST_BOAT, EntityTypes.BAMBOO_CHEST_RAFT)) {
            for (String order : List.of("player", "pig", "player_pig", "pig_player", "pig_cow", "spider", "bee", "zombie")) {
                var boat = type.create(world, EntitySpawnReason.COMMAND);
                boat.setPos(8.5, 100, 8.5);
                world.addFreshEntity(boat);
                var nearby = new java.util.ArrayList<Entity>();
                for (String passenger : order.split("_")) {
                    if (passenger.equals("player")) {
                        player.setPos(8.5, 100, 6.5);
                        player.interactOn(boat, InteractionHand.MAIN_HAND, Vec3.ZERO);
                        if (player.containerMenu != player.inventoryMenu) player.closeContainer();
                    } else {
                        var species = switch (passenger) {
                            case "cow" -> EntityTypes.COW;
                            case "spider" -> EntityTypes.SPIDER;
                            case "bee" -> EntityTypes.BEE;
                            case "zombie" -> EntityTypes.ZOMBIE;
                            default -> EntityTypes.PIG;
                        };
                        var mob = placeMob(world, species.create(world, EntitySpawnReason.COMMAND), 8.5, 100, 8.5);
                        mob.setNoAi(true);
                        nearby.add(mob);
                        world.tickNonPassenger(boat);
                    }
                }
                for (int yaw : new int[]{0, 90, -45}) {
                    boat.setYRot(yaw);
                    dump.printf("seat %s %s %d", BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath(), order, yaw);
                    for (var e : boat.getPassengers()) {
                        boat.positionRider(e);
                        dump.print(" " + BuiltInRegistries.ENTITY_TYPE.getKey(e.getType()).getPath() +
                            " " + vector(e.position().subtract(boat.position())));
                    }
                    dump.println();
                }
                player.stopRiding();
                player.setPos(4, 100, 8);
                nearby.forEach(Entity::discard);
                boat.discard();
            }
        }
    }

    static void camelIdle(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var server = world.getServer();
        var source = server.createCommandSourceStack();
        server.getCommands().performPrefixedCommand(source, "fill 0 99 0 15 99 15 stone");
        server.getCommands().performPrefixedCommand(source, "fill 0 100 0 15 102 15 glass outline");
        server.getCommands().performPrefixedCommand(source, "fill 1 102 1 14 102 14 air");
        for (int i = 0; i < 30; i++) {
            server.getCommands().performPrefixedCommand(source, "summon camel 8.5 100 8.5");
            var camel = world.getEntitiesOfClass(net.minecraft.world.entity.animal.camel.Camel.class,
                new net.minecraft.world.phys.AABB(0, 99, 0, 16, 105, 16)).getFirst();
            long start = world.getGameTime();
            long last = saveMob(world, camel).getLongOr("LastPoseTick", 0);
            dump.println("idle " + i + " 0 " + (last - start));
            for (int tick = 1; tick <= 7200; tick++) {
                server.getWorldData().overworldData().setGameTime(start + tick);
                camel.tickCount++;
                camel.tick();
                if (tick % 20 != 0) continue;
                long pose = saveMob(world, camel).getLongOr("LastPoseTick", 0);
                if (pose != last) dump.println("idle " + i + " " + tick + " " + (Math.abs(pose) - start) + " " + (pose < 0));
                last = pose;
            }
            camel.discard();
        }
    }

    static void mounts(ServerLevel world, boolean groups) throws Exception {
        forceArea(world, 0);
        var player = anchor(world, 700, 8.5, 100, 8.5, false);
        player.setGameMode(GameType.SURVIVAL);
        var hand = InteractionHand.MAIN_HAND;
        for (int x = 1; x < 16; x++) for (int z = 1; z < 16; z++)
            world.setBlockAndUpdate(new BlockPos(x, 99, z), Blocks.STONE.defaultBlockState());
        for (var type : List.of(EntityTypes.HORSE, EntityTypes.DONKEY, EntityTypes.MULE,
                EntityTypes.ZOMBIE_HORSE, EntityTypes.SKELETON_HORSE, EntityTypes.LLAMA,
                EntityTypes.TRADER_LLAMA, EntityTypes.CAMEL, EntityTypes.CAMEL_HUSK)) {
            var name = BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
            net.minecraft.world.entity.SpawnGroupData group = null;
            for (int i = 0; i < (groups ? 8 : 1); i++) {
                var server = world.getServer();
                if (!groups) {
                    String tag = name.endsWith("llama") ? "{Strength:2}" : "{}";
                    server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
                        "summon " + name + " 8.5 100 8.5 " + tag);
                    if (name.endsWith("llama")) dump.println("strength " + name + " 2");
                }
                var mob = groups ? type.create(world, EntitySpawnReason.NATURAL)
                    : world.getEntitiesOfClass(net.minecraft.world.entity.animal.equine.AbstractHorse.class,
                        player.getBoundingBox().inflate(32), m -> m.getType() == type).getFirst();
                mob.setPos(8.5, 100, 8.5);
                mob.setOnGround(true);
                mob.getRandom().setSeed(700 + i);
                world.getRandom().setSeed(800 + i);
                if (groups) {
                    group = mob.finalizeSpawn(world, world.getCurrentDifficultyAt(mob.blockPosition()), EntitySpawnReason.NATURAL, group);
                    dump.println("group " + name + " " + i + " " + mob.isBaby() + " " + mob.getMaxHealth()
                        + " " + mob.getAttributeValue(Attributes.MOVEMENT_SPEED) + " " + mob.getAttributeValue(Attributes.JUMP_STRENGTH)
                        + " " + mob.getPassengers().stream().map(e -> BuiltInRegistries.ENTITY_TYPE.getKey(e.getType()).getPath()).toList());
                    continue;
                }
                player.setPos(8.5, 100, 8.5);
                player.setItemInHand(hand, ItemStack.EMPTY);
                player.interactOn(mob, hand, Vec3.ZERO);
                dump.println("wild " + name + " " + player.isPassenger() + " " + mob.isTamed() + " " + mob.getMaxTemper()
                    + " " + mob.getMaxHealth() + " " + mob.getAttributeValue(Attributes.MOVEMENT_SPEED)
                    + " " + mob.getAttributeValue(Attributes.JUMP_STRENGTH) + " " + mob.canBeLeashed());
                mob.setTemper(mob.getMaxTemper());
                for (int tick = 0; tick < 300 && player.isPassenger() && !mob.isTamed(); tick++) mob.tick();
                dump.println("tame " + name + " " + mob.isTamed());
                player.stopRiding();
                mob.setTamed(true);
                mob.setPos(8.5, 100, 8.5);
                mob.setYRot(0);
                mob.setYBodyRot(0);
                mob.setOnGround(true);
                for (var item : List.of(Items.CHEST, Items.SADDLE, Items.DIAMOND_HORSE_ARMOR, BuiltInRegistries.ITEM.getValue(net.minecraft.resources.Identifier.withDefaultNamespace("red_carpet")))) {
                    player.setItemInHand(hand, new ItemStack(item));
                    player.interactOn(mob, hand, Vec3.ZERO);
                    player.stopRiding();
                }
                player.setItemInHand(hand, ItemStack.EMPTY);
                player.startRiding(mob, true, false);
                mob.positionRider(player);
                dump.println("seat " + name + " " + mob.getInventoryColumns() + " " + mob.canJump()
                    + " " + vector(player.position().subtract(mob.position())));
                if (mob.getInventoryColumns() > 0)
                    mob.getSlot(500).set(new ItemStack(Items.DIAMOND, 7));
                var saved = saveMob(world, mob);
                dump.println("pack " + name + " " + saved.getIntOr("Strength", 0) + " "
                    + (mob.getInventoryColumns() > 0 ? mob.getSlot(500).get().getCount() : 0) + " " + mob.getItemBySlot(EquipmentSlot.BODY).getCount());
                if (mob instanceof net.minecraft.world.entity.animal.camel.Camel camel) {
                    var passenger = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
                    passenger.startRiding(mob, true, false);
                    mob.positionRider(passenger);
                    dump.println("rear " + name + " " + vector(passenger.position().subtract(mob.position())));
                    passenger.stopRiding();
                }
                if (mob.canJump()) {
                    player.setYRot(0);
                    player.zza = 1;
                    mob.onPlayerJump(90);
                    mob.setDeltaMovement(Vec3.ZERO);
                    var jump = net.minecraft.world.entity.animal.equine.AbstractHorse.class
                        .getDeclaredMethod("executeRidersJump", float.class, Vec3.class);
                    jump.setAccessible(true);
                    jump.invoke(mob, 1f, new Vec3(0, 0, 1));
                    dump.println("jump " + name + " " + vector(mob.getDeltaMovement()) + " " + vector(mob.position()));
                }
                player.stopRiding();
                if (mob instanceof net.minecraft.world.entity.animal.camel.Camel camel) {
                    world.getServer().getWorldData().overworldData().setGameTime(100);
                    camel.sitDown();
                    dump.println("sit " + name + " " + camel.getJumpCooldown() + " "
                        + saveMob(world, camel).getLongOr("LastPoseTick", 0L) + " " + camel.getBbHeight());
                }
                if (!mob.getItemBySlot(EquipmentSlot.BODY).isEmpty()) {
                    player.setItemInHand(hand, new ItemStack(Items.SHEARS));
                    for (int cut = 1; cut <= 2; cut++) {
                        player.interactOn(mob, hand, Vec3.ZERO);
                        player.stopRiding();
                        dump.println("shear " + name + " " + cut + " " + mob.getItemBySlot(EquipmentSlot.BODY).getCount()
                            + " " + mob.getItemBySlot(EquipmentSlot.SADDLE).getCount() + " " + player.getMainHandItem().getDamageValue());
                    }
                }
                var mate = type.create(world, EntitySpawnReason.COMMAND);
                mate.setTamed(true);
                mob.getRandom().setSeed(909);
                world.getRandom().setSeed(910);
                var child = mob.getBreedOffspring(world, mate);
                if (child != null) dump.println("child " + name + " " + child.getMaxHealth() + " "
                    + child.getAttributeValue(Attributes.MOVEMENT_SPEED) + " " + child.getAttributeValue(Attributes.JUMP_STRENGTH));
                mob.discard();
            }
        }
        if (!groups) {
            llamaTargets(world);
            caravan(world, player);
            var trader = EntityTypes.WANDERING_TRADER.create(world, EntitySpawnReason.COMMAND);
            var animal = EntityTypes.TRADER_LLAMA.create(world, EntitySpawnReason.COMMAND);
            trader.setPos(4.5, 100, 4.5);
            animal.setPos(5.5, 100, 4.5);
            trader.setDespawnDelay(5);
            world.addFreshEntity(trader);
            world.addFreshEntity(animal);
            animal.setLeashedTo(trader, false);
            for (int i = 1; i <= 6; i++) {
                if (!trader.isRemoved()) trader.tick();
                if (!animal.isRemoved()) animal.tick();
                dump.println("trader " + i + " " + trader.isRemoved() + " " + animal.isRemoved());
            }
        }
    }

    static void llamaTargets(ServerLevel world) throws Exception {
        var player = new CombatClient().join(world, "LlamaTarget");
        var server = world.getServer();
        server.setDifficulty(Difficulty.NORMAL, true);
        var source = server.createCommandSourceStack();
        java.util.function.Consumer<String> run = cmd -> server.getCommands().performPrefixedCommand(source, cmd);
        var area = new net.minecraft.world.phys.AABB(-16, 80, -16, 32, 120, 32);
        run.accept("fill -8 99 -8 24 99 24 stone");
        for (var scenario : List.of("creative", "survival", "mob", "trader", "wolf")) {
            player.setGameMode(scenario.equals("creative") ? GameType.CREATIVE : GameType.SURVIVAL);
            player.setPos(8.5, 100, 10.5);
            boolean trader = scenario.equals("trader");
            run.accept("summon " + (trader ? "trader_llama" : "llama") + " 8.5 100 8.5");
            var llama = world.getEntitiesOfClass(net.minecraft.world.entity.animal.equine.Llama.class, area).getFirst();
            Mob victim = llama;
            if (trader) {
                run.accept("summon wandering_trader 6 100 8 {NoAI:1b,DespawnDelay:600}");
                victim = world.getEntitiesOfClass(Mob.class, area, m -> m.getType() == EntityTypes.WANDERING_TRADER).getFirst();
                llama.setLeashedTo(victim, false);
            }
            // World ticks advance the victim's attack timestamp before the first hit.
            for (int t = 0; t < 10; t++) world.tick(() -> true);
            if (trader || scenario.equals("mob")) {
                run.accept("summon zombie 8 100 12 {NoAI:1b}");
                var zombie = world.getEntitiesOfClass(Mob.class, area, m -> m.getType() == EntityTypes.ZOMBIE).getFirst();
                victim.hurtServer(world, world.damageSources().mobAttack(zombie), 1);
            } else if (scenario.equals("wolf")) {
                run.accept("summon wolf 8.5 100 11.5");
            } else {
                player.attack(llama);
            }
            // Leave each projectile in place so all shots can be counted.
            for (int i = 0; i < 110; i++) {
                server.getWorldData().overworldData().setGameTime(world.getGameTime() + 1);
                llama.tickCount++;
                llama.tick();
            }
            dump.println("target " + scenario + " " + world.getEntitiesOfClass(Entity.class, area,
                e -> e.getType() == EntityTypes.LLAMA_SPIT).size());
            for (var e : world.getEntitiesOfClass(Entity.class, area)) if (!(e instanceof ServerPlayer)) e.discard();
        }
        run.accept("summon llama 8.5 100 8.5 {Strength:5,NoAI:1b}");
        run.accept("summon wolf 8.5 100 11.5");
        var wolf = world.getEntitiesOfClass(Mob.class, area, m -> m.getType() == EntityTypes.WOLF).getFirst();
        for (int i = 0; i < 40; i++) world.tick(() -> true);
        dump.println("avoid " + wolf.distanceToSqr(8.5, 100, 8.5));
        for (var e : world.getEntitiesOfClass(Entity.class, area)) if (!(e instanceof ServerPlayer)) e.discard();
        server.getPlayerList().remove(player);
    }

    static void caravan(ServerLevel world, ServerPlayer player) {
        var leader = EntityTypes.LLAMA.create(world, EntitySpawnReason.COMMAND);
        var server = world.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "summon llama 8.5 100 5.5");
        var tail = world.getEntitiesOfClass(net.minecraft.world.entity.animal.equine.Llama.class,
            player.getBoundingBox().inflate(32)).getFirst();
        leader.setPos(8.5, 100, 11.5);
        tail.setPos(8.5, 100, 5.5);
        leader.setNoAi(true);
        player.setPos(8.5, 100, 13.5);
        leader.setLeashedTo(player, false);
        world.addFreshEntity(leader);
        for (int i = 0; i < 40; i++) { tail.tickCount++; tail.tick(); }
        dump.println("caravan " + tail.inCaravan() + " " + vector(tail.position()));
        tail.setYRot(0);
        tail.setYBodyRot(0);
        tail.performRangedAttack(player, 1f);
        for (var shot : world.getEntitiesOfClass(Entity.class, tail.getBoundingBox().inflate(3))) {
            if (shot.getType() != EntityTypes.LLAMA_SPIT) continue;
            shot.setDeltaMovement(0, 0.2, 1);
            Vec3 start = shot.position();
            shot.tick();
            dump.println("spit " + vector(shot.position().subtract(start)) + " " + vector(shot.getDeltaMovement()));
        }
    }

    static void riding(ServerLevel world) throws Exception {
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, world.getServer());
        forceArea(world, 0);
        var group = new CompoundTag();
        mountedPlayer(world, group);
        ridingTicks(world);
        var player = anchor(world, 700, 8.5, 100, 8.5, false);
        player.setGameMode(GameType.SURVIVAL);
        var hand = InteractionHand.MAIN_HAND;
        for (int x = 3; x < 15; ++x) for (int z = 3; z < 16; ++z) {
            world.setBlockAndUpdate(new BlockPos(x, 99, z), Blocks.STONE.defaultBlockState());
        }
        ridingOrder(world, player);
        dump.println("motion");
        // Vehicle travel is local to the controlling client. Query the
        // resulting speed on the server after each mounted tick.
        var speed = LivingEntity.class.getDeclaredMethod("getRiddenSpeed", net.minecraft.world.entity.player.Player.class);
        speed.setAccessible(true);
        for (var type : List.of(EntityTypes.PIG, EntityTypes.STRIDER, EntityTypes.SKELETON_HORSE,
                EntityTypes.CHICKEN, EntityTypes.SPIDER, EntityTypes.COW, EntityTypes.ZOMBIE,
                EntityTypes.VILLAGER, EntityTypes.HOGLIN, EntityTypes.SLIME, EntityTypes.SHEEP,
                EntityTypes.MOOSHROOM, EntityTypes.ZOGLIN, EntityTypes.ZOMBIFIED_PIGLIN,
                EntityTypes.PIGLIN, EntityTypes.FROSTBITE, EntityTypes.SKELETON, EntityTypes.ENDERMAN,
                EntityTypes.CREEPER, EntityTypes.WITCH, EntityTypes.CAVE_SPIDER, EntityTypes.GHAST, EntityTypes.BEE)) {
            var name = BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
            var mob = type.create(world, EntitySpawnReason.COMMAND);
            mob.setPos(8.5, 100, 8.5);
            mob.setYRot(0);
            mob.setYBodyRot(0);
            if (mob instanceof net.minecraft.world.entity.animal.equine.AbstractHorse horse) {
                horse.setTamed(true);
                dump.println("jump " + name + " " + horse.getAttributeValue(Attributes.JUMP_STRENGTH));
            }
            dump.println("lead " + name + " " + mob.canBeLeashed() + " " + mob.leashElasticDistance() + " " + mob.leashSnapDistance());
            player.setItemInHand(hand, new ItemStack(Items.SADDLE));
            player.interactOn(mob, hand, Vec3.ZERO);
            player.setItemInHand(hand, ItemStack.EMPTY);
            player.interactOn(mob, hand, Vec3.ZERO);
            boolean mounted = player.isPassenger();
            if (!mounted) player.startRiding(mob, true, false);
            mob.positionRider(player);
            dump.println("seat " + name + " " + mounted + " " + vector(player.position().subtract(mob.position())));
            if (mounted) for (int yaw : new int[]{0, 90, 180, -90, 45, 22, -22}) {
                mob.setYRot(yaw);
                player.setYRot(yaw);
                exits(world, mob, player, name, yaw);
            }
            player.stopRiding();
            player.setPos(8.5, 100, 8.5);
            if (!mounted || type == EntityTypes.SKELETON_HORSE) continue;
            var stick = new ItemStack(type == EntityTypes.PIG ? Items.CARROT_ON_A_STICK : Items.WARPED_FUNGUS_ON_A_STICK);
            player.setItemInHand(hand, stick);
            player.setYRot(0);
            mob.setYRot(0);
            player.startRiding(mob, true, false);
            mob.setOnGround(true);
            dump.println("start " + name + " " + speed.invoke(mob, player));
            mob.getRandom().setSeed(42);
            for (int tick = 0; tick < 520; ++tick) {
                if (tick == 4 || tick == 5) {
                    mob.getEntityData().packDirty();
                    stick.use(world, player, hand);
                    dump.println("boost " + name + " " + stick.getDamageValue() + " " + Optional.ofNullable(mob.getEntityData().packDirty())
                        .map(values -> values.getFirst().id() + " " + values.getFirst().value()).orElse("-"));
                }
                world.tickNonPassenger(mob);
                dump.println("drive " + name + " " + tick + " " + speed.invoke(mob, player));
            }
            player.stopRiding();
        }
        var cow = EntityTypes.COW.create(world, EntitySpawnReason.COMMAND);
        cow.setPos(15.5, 100, 8.5);
        cow.setYRot(0);
        cow.setYBodyRot(0);
        player.setYRot(0);
        for (double dx : new double[]{0, 3, 5, 6, 6.01, 7, 8, 9, 10, 11, 11.99, 11.999, 12, 12.01, 13, 14, 16}) {
            player.setPos(15.5 - dx, 100, 8.5);
            cow.setLeashedTo(player, false);
            cow.setDeltaMovement(Vec3.ZERO);
            cow.setYRot(0);
            cow.setYBodyRot(0);
            net.minecraft.world.entity.Leashable.tickLeash(world, cow);
            dump.println("stretch " + dx + " " + cow.isLeashed() + " " + vector(cow.getDeltaMovement()));
        }
        var fence = new BlockPos(16, 100, 8);
        world.setBlockAndUpdate(fence, Blocks.OAK_FENCE.defaultBlockState());
        var knot = net.minecraft.world.entity.decoration.LeashFenceKnotEntity.getOrCreateKnot(world, fence);
        world.addFreshEntity(cow);
        player.setPos(14.5, 100, 8.5);
        player.setItemInHand(hand, ItemStack.EMPTY);
        cow.setLeashedTo(knot, false);
        player.interactOn(knot, hand, Vec3.ZERO);
        dump.println("untie " + (cow.getLeashHolder() == player) + " " + cow.isLeashed());
        var chicken = EntityTypes.CHICKEN.create(world, EntitySpawnReason.COMMAND);
        chicken.setYRot(0);
        chicken.setYBodyRot(0);
        var zombie = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
        zombie.setBaby(true);
        chicken.startRiding(cow, true, false);
        zombie.startRiding(chicken, true, false);
        cow.positionRider(chicken);
        chicken.positionRider(zombie);
        dump.println("positions " + vector(chicken.position()) + " " + vector(zombie.position()));
        for (var mount : List.of(EntityTypes.SPIDER, EntityTypes.STRIDER, EntityTypes.SKELETON_HORSE, EntityTypes.CHICKEN)) {
            var vehicle = mount.create(world, EntitySpawnReason.COMMAND);
            vehicle.setPos(8.5, 100, 8.5);
            vehicle.setYRot(0);
            vehicle.setYBodyRot(0);
            for (var passenger : List.of(EntityTypes.SKELETON, EntityTypes.STRIDER, EntityTypes.ZOMBIFIED_PIGLIN, EntityTypes.ZOMBIE, EntityTypes.BEE)) {
                var rider = passenger.create(world, EntitySpawnReason.COMMAND);
                rider.setBaby(passenger == EntityTypes.STRIDER || passenger == EntityTypes.ZOMBIE);
                rider.startRiding(vehicle, true, false);
                vehicle.positionRider(rider);
                dump.println("offset " + BuiltInRegistries.ENTITY_TYPE.getKey(mount) + " " +
                    BuiltInRegistries.ENTITY_TYPE.getKey(passenger) + " " + vector(rider.position().subtract(vehicle.position())));
                rider.stopRiding();
            }
        }
        for (var holder : List.<Entity>of(player, net.minecraft.world.entity.decoration.LeashFenceKnotEntity.getOrCreateKnot(world, fence))) {
            cow.setLeashedTo(holder, false);
            var data = saveMob(world, cow);
            var input = TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), data);
            var restored = net.minecraft.world.entity.EntityType.loadEntityRecursive(input, world, EntitySpawnReason.LOAD, e -> e);
            var key = holder == player ? "player" : "fence";
            dump.println("tree " + key + " " + data.get("leash") + " " + restored.getSelfAndPassengers().count());
            group.put(key, data);
        }
        try (var out = new DataOutputStream(Files.newOutputStream(Path.of("riding.nbt")))) {
            NbtIo.write(group, out);
        }
    }

    static void jockeys(ServerLevel world) {
        var difficulty = new net.minecraft.world.DifficultyInstance(Difficulty.NORMAL, 0, 0, 0);
        world.getChunk(0, 0);
        for (var type : List.of(EntityTypes.ZOMBIE, EntityTypes.ZOMBIFIED_PIGLIN, EntityTypes.FROSTBITE,
                EntityTypes.SPIDER, EntityTypes.STRIDER)) {
            int samples = 20000, babies = 0, chicken = 0, skeleton = 0, strider = 0, piglin = 0;
            for (int i = 0; i < samples; ++i) {
                var mob = type.create(world, EntitySpawnReason.NATURAL);
                mob.setPos(8.5, 100, 8.5);
                mob.finalizeSpawn(world, difficulty, EntitySpawnReason.NATURAL, null);
                if (mob.isBaby()) babies++;
                if (mob.getVehicle() instanceof Mob mount) {
                    if (mount.getType() == EntityTypes.CHICKEN) chicken++;
                    mount.discard();
                }
                if (mob.getFirstPassenger() instanceof Mob rider) {
                    if (rider.getType() == EntityTypes.SKELETON) skeleton++;
                    if (rider.getType() == EntityTypes.STRIDER) strider++;
                    if (rider.getType() == EntityTypes.ZOMBIFIED_PIGLIN) piglin++;
                    rider.discard();
                }
                mob.discard();
            }
            dump.printf("jockey %s %d %d %d %d %d %d%n", BuiltInRegistries.ENTITY_TYPE.getKey(type),
                samples, babies, chicken, skeleton, strider, piglin);
        }
    }

    static void strider(ServerLevel world) throws Exception {
        world.getChunk(0, 0);
        var air = Blocks.AIR.defaultBlockState();
        var lava = Blocks.LAVA.defaultBlockState();
        var stone = Blocks.STONE.defaultBlockState();
        var flowing = lava.setValue(net.minecraft.world.level.block.LiquidBlock.LEVEL, 4);
        var falling = lava.setValue(net.minecraft.world.level.block.LiquidBlock.LEVEL, 8);
        var water = Blocks.WATER.defaultBlockState();
        var caveAir = Blocks.CAVE_AIR.defaultBlockState();
        var fire = Blocks.FIRE.defaultBlockState();
        var torch = Blocks.TORCH.defaultBlockState();
        var glass = Blocks.GLASS.defaultBlockState();
        var waterloggedSlab = Blocks.OAK_SLAB.defaultBlockState()
            .setValue(net.minecraft.world.level.block.state.properties.BlockStateProperties.WATERLOGGED, true);
        var rng = new LegacyRandomSource(1);
        // Each case is the base y, then the blocks from one below the base upwards; everything else is air.
        var cases = new java.util.ArrayList<java.util.Map.Entry<Integer, List<net.minecraft.world.level.block.state.BlockState>>>();
        for (var column : List.of(
                List.of(stone, air, air, air),
                List.of(lava, air, air, air),
                List.of(stone, lava, air, air),
                List.of(lava, lava, lava, air),
                List.of(lava, lava, lava, stone),
                List.of(stone, lava, stone, air),
                List.of(stone, flowing, air, air),
                // Below the spawn point.
                List.of(air, lava, air),
                List.of(water, lava, air),
                List.of(lava, lava, air),
                // What follows the lava.
                List.of(stone, lava, air, stone),
                List.of(stone, lava, caveAir),
                List.of(stone, lava, fire),
                List.of(stone, lava, torch),
                List.of(stone, lava, glass),
                List.of(stone, lava, water),
                List.of(stone, lava, waterloggedSlab),
                List.of(stone, lava, flowing, air),
                List.of(stone, lava, falling, air),
                List.of(stone, lava, flowing, flowing, air),
                List.of(stone, lava, lava, water),
                List.of(stone, lava, lava, waterloggedSlab),
                List.of(stone, lava, lava, fire),
                List.of(stone, lava, lava, lava, lava, lava, lava, lava, air),
                List.of(stone, lava, lava, lava, lava, lava, lava, lava, stone),
                // The spawn point itself.
                List.of(stone, flowing, flowing, air),
                List.of(stone, falling, air),
                List.of(stone, water, air),
                List.of(stone, waterloggedSlab, air),
                List.of(stone, stone, air),
                List.of(stone, stone, lava, air),
                List.of(stone, stone, stone),
                List.of(stone, air, lava, air),
                List.of(stone, air, lava, stone),
                List.of(stone, lava, Blocks.VOID_AIR.defaultBlockState()),
                List.of(stone, lava, lava, Blocks.CAVE_AIR.defaultBlockState()),
                List.of(stone, lava, Blocks.MAGMA_BLOCK.defaultBlockState(), air),
                List.of(stone, lava, Blocks.SHORT_GRASS.defaultBlockState()),
                List.of(stone, lava, Blocks.SNOW.defaultBlockState()),
                List.of(stone, lava, Blocks.NETHER_PORTAL.defaultBlockState()))) {
            cases.add(java.util.Map.entry(131, column));
        }
        // Tall columns, then lava running into the top of the world and the bottom of the Nether.
        var tall = new java.util.ArrayList<net.minecraft.world.level.block.state.BlockState>();
        tall.add(stone);
        for (int i = 0; i < 40; i++) tall.add(lava);
        cases.add(java.util.Map.entry(131, List.copyOf(tall)));
        tall.add(air);
        cases.add(java.util.Map.entry(131, List.copyOf(tall)));
        tall.set(tall.size() - 1, stone);
        cases.add(java.util.Map.entry(131, List.copyOf(tall)));
        var towering = new java.util.ArrayList<net.minecraft.world.level.block.state.BlockState>();
        towering.add(stone);
        for (int i = 0; i < 125; i++) towering.add(lava);
        cases.add(java.util.Map.entry(131, List.copyOf(towering)));
        towering.set(100, stone);
        cases.add(java.util.Map.entry(131, List.copyOf(towering)));
        towering.set(100, air);
        cases.add(java.util.Map.entry(131, List.copyOf(towering)));
        cases.add(java.util.Map.entry(254, List.of(stone, lava, air)));
        cases.add(java.util.Map.entry(254, List.of(stone, lava, lava)));
        cases.add(java.util.Map.entry(254, List.of(stone, lava, stone)));
        cases.add(java.util.Map.entry(255, List.of(stone, lava)));
        cases.add(java.util.Map.entry(255, List.of(lava, lava)));
        cases.add(java.util.Map.entry(1, List.of(lava, lava, air)));
        cases.add(java.util.Map.entry(0, List.of(lava, air)));
        cases.add(java.util.Map.entry(0, List.of(lava, lava)));
        for (var entry : cases) {
            var base = new BlockPos(8, entry.getKey(), 8);
            var column = entry.getValue();
            var probe = (ServerLevelAccessor) Proxy.newProxyInstance(ServerLevelAccessor.class.getClassLoader(),
                new Class<?>[] {ServerLevelAccessor.class}, (self, method, values) -> {
                    if (method.getName().equals("getBlockState") || method.getName().equals("getFluidState")) {
                        var at = (BlockPos) values[0];
                        int index = at.getY() - base.getY() + 1;
                        var state = index >= 0 && index < column.size() ? column.get(index) : air;
                        return method.getName().equals("getBlockState") ? state : state.getFluidState();
                    }
                    return method.isDefault()
                        ? java.lang.reflect.InvocationHandler.invokeDefault(self, method, values)
                        : method.invoke(world, values);
                });
            dump.printf("column y=%d %s placement %s rules %s spawner %s%n", base.getY(), column,
                SpawnPlacements.isSpawnPositionOk(EntityTypes.STRIDER, probe, base),
                SpawnPlacements.checkSpawnRules(EntityTypes.STRIDER, probe, EntitySpawnReason.NATURAL, base, rng),
                SpawnPlacements.checkSpawnRules(EntityTypes.STRIDER, probe, EntitySpawnReason.SPAWNER, base, rng));
        }
        for (int x = 5; x <= 11; x++) {
            for (int z = 5; z <= 11; z++) {
                var at = new BlockPos(x, 130, z);
                world.setBlockAndUpdate(at, stone);
                if (x <= 8) world.setBlockAndUpdate(at.above(), lava);
            }
        }
        var warm = placeMob(world, EntityTypes.STRIDER.create(world, EntitySpawnReason.COMMAND), 7.5, 132, 8.5);
        var cold = placeMob(world, EntityTypes.STRIDER.create(world, EntitySpawnReason.COMMAND), 10.5, 131, 8.5);
        var baby = placeMob(world, EntityTypes.STRIDER.create(world, EntitySpawnReason.COMMAND), 11.5, 131, 8.5);
        baby.setAge(-24000);
        warm.setNoGravity(false);
        cold.setNoGravity(false);
        warm.setItemSlot(EquipmentSlot.SADDLE, new ItemStack(Items.SADDLE));
        warm.setGuaranteedDrop(EquipmentSlot.SADDLE);
        dump.printf("adult %.3f %.3f eyes %.5f health %.0f, baby %.3f %.3f eyes %.5f%n",
            warm.getBbWidth(), warm.getBbHeight(), warm.getEyeHeight(), warm.getHealth(),
            baby.getBbWidth(), baby.getBbHeight(), baby.getEyeHeight());
        for (int tick = 1; tick <= 20; tick++) {
            world.tickNonPassenger(warm);
            world.tickNonPassenger(cold);
            dump.printf("tick %d warm y=%.5f ground=%s cold=%s speed=%.5f, dry y=%.5f cold=%s speed=%.5f%n",
                tick, warm.getY(), warm.onGround(), warm.isSuffocating(),
                warm.getAttributeValue(Attributes.MOVEMENT_SPEED), cold.getY(), cold.isSuffocating(),
                cold.getAttributeValue(Attributes.MOVEMENT_SPEED));
        }
        var fixtures = new CompoundTag();
        fixtures.put("warm", saveMob(world, warm));
        fixtures.put("baby", saveMob(world, baby));
        try (var file = new DataOutputStream(Files.newOutputStream(Path.of("strider.nbt")))) {
            NbtIo.write(fixtures, file);
        }
    }

    static net.minecraft.world.entity.monster.creaking.Creaking freshCreaking(ServerLevel world, double x, double y, double z) {
        var c = (net.minecraft.world.entity.monster.creaking.Creaking) EntityTypes.CREAKING.create(world, EntitySpawnReason.COMMAND);
        return placeMob(world, c, x, y, z);
    }

    static void hearts(ServerLevel world) throws Exception {
        flatGround(world);
        var server = world.getServer();
        server.setDifficulty(Difficulty.HARD, true);
        var source = server.createCommandSourceStack().withSuppressedOutput();
        java.util.function.Consumer<String> run = command -> server.getCommands().performPrefixedCommand(source, command);
        var player = anchor(world, 0, 0.5, 80, 0.5, false);
        player.setGameMode(GameType.SURVIVAL);
        player.setYRot(0); player.setYHeadRot(0); player.setXRot(0);
        var players = new java.util.ArrayList<net.minecraft.world.entity.player.Player>(List.of(player));
        // 1. Gaze cone: creaking 6 blocks away at a horizontal angle from the look direction.
        for (int deg = 40; deg <= 80; deg += 2) {
            double r = Math.toRadians(deg);
            var c = freshCreaking(world, 0.5 - 6 * Math.sin(r), 80, 0.5 + 6 * Math.cos(r));
            c.getBrain().setMemory(net.minecraft.world.entity.ai.memory.MemoryModuleType.NEAREST_PLAYERS, players);
            dump.printf("cone %d inactive_can_move=%b%n", deg, c.checkCanMove());
            c.discard();
        }
        // Glass between the watcher and a creaking straight ahead.
        for (var wall : List.of(Blocks.AIR, Blocks.GLASS, Blocks.STONE)) {
            for (int y = 80; y < 83; y++) world.setBlockAndUpdate(new BlockPos(0, y, 3), wall.defaultBlockState());
            var c = freshCreaking(world, 0.5, 80, 5.5);
            c.getBrain().setMemory(net.minecraft.world.entity.ai.memory.MemoryModuleType.NEAREST_PLAYERS, players);
            dump.printf("wall %s can_move=%b%n", BuiltInRegistries.BLOCK.getKey(wall), c.checkCanMove());
            c.discard();
        }
        for (int y = 80; y < 83; y++) world.setBlockAndUpdate(new BlockPos(0, y, 3), Blocks.AIR.defaultBlockState());
        // 3. Heart activation around dusk and dawn.
        var heart = new BlockPos(10, 81, 10);
        var type = net.minecraft.world.level.block.entity.BlockEntityTypes.CREAKING_HEART;
        world.setBlockAndUpdate(heart.below(), Blocks.PALE_OAK_LOG.defaultBlockState());
        world.setBlockAndUpdate(heart.above(), Blocks.PALE_OAK_LOG.defaultBlockState());
        world.setBlockAndUpdate(heart, Blocks.CREAKING_HEART.defaultBlockState());
        world.setBlockAndUpdate(heart.above(), Blocks.AIR.defaultBlockState());
        world.setBlockAndUpdate(heart.above(), Blocks.PALE_OAK_LOG.defaultBlockState());
        world.getBlockState(heart).tick(world, heart, world.getRandom());
        for (int time : new int[]{12541, 12542, 12599, 12600, 23400, 23401, 23459, 23460}) {
            run.accept("time set " + time);
            var entity = world.getBlockEntity(heart, type).orElseThrow();
            var ticker = world.getBlockState(heart).getTicker(world, type);
            if (ticker != null) for (int t = 0; t < 30; t++) ticker.tick(world, heart, world.getBlockState(heart), entity);
            dump.printf("time %d %s%n", time, world.getBlockState(heart).getValue(net.minecraft.world.level.block.CreakingHeartBlock.STATE));
        }
        // Stripped logs and wood count as roots.
        for (var root : List.of(Blocks.STRIPPED_PALE_OAK_LOG, Blocks.PALE_OAK_WOOD)) {
            var h2 = new BlockPos(14, 81, 10);
            world.setBlockAndUpdate(h2.below(), root.defaultBlockState());
            world.setBlockAndUpdate(h2.above(), root.defaultBlockState());
            world.setBlockAndUpdate(h2, Blocks.CREAKING_HEART.defaultBlockState());
            world.setBlockAndUpdate(h2.above(), Blocks.AIR.defaultBlockState());
            world.setBlockAndUpdate(h2.above(), root.defaultBlockState());
            world.getBlockState(h2).tick(world, h2, world.getRandom());
            dump.printf("root %s %s%n", BuiltInRegistries.BLOCK.getKey(root), world.getBlockState(h2).getValue(net.minecraft.world.level.block.CreakingHeartBlock.STATE));
            world.removeBlock(h2, false);
        }
        // 4. Hurt windows and comparator output on a linked creaking at night.
        run.accept("time set midnight");
        var entity = world.getBlockEntity(heart, type).orElseThrow();
        var ticker = world.getBlockState(heart).getTicker(world, type);
        for (int t = 0; t < 30; t++) ticker.tick(world, heart, world.getBlockState(heart), entity);
        var tree = freshCreaking(world, 10.5, 80, 14.5);
        tree.setTransient(heart);
        entity.setCreakingInfo(tree);
        java.util.function.IntSupplier resin = () -> (int) BlockPos.betweenClosedStream(heart.offset(-4,-4,-4), heart.offset(4,4,4))
            .filter(p -> world.getBlockState(p).is(Blocks.RESIN_CLUMP)).count();
        int[] hits = {0, 4, 9, 30, 99, 101, 110};
        int now = 0;
        for (int at : hits) {
            for (; now < at; now++) { tree.aiStep(); ticker.tick(world, heart, world.getBlockState(heart), entity); }
            boolean ok = tree.hurtServer(world, world.damageSources().playerAttack(player), 1);
            dump.printf("hit %d accepted=%b resin_faces=%d%n", at, ok, resin.getAsInt());
        }
        for (double dz : new double[]{0, 8, 16, 24, 31, 33}) {
            tree.setPos(10.5, 80, 10.5 + dz);
            ticker.tick(world, heart, world.getBlockState(heart), entity);
            dump.printf("comparator %.0f %d%n", dz, entity.computeAnalogOutputSignal());
        }
        // Measure from the bottom centre at two comparator thresholds.
        for (double dx : new double[]{2.1, 4.2}) {
            tree.setPos(10.5 + dx, 81, 10.5);
            ticker.tick(world, heart, world.getBlockState(heart), entity);
            dump.printf("level %.1f %d%n", dx, entity.computeAnalogOutputSignal());
        }
        tree.setPos(10.5, 81, 10.5 + 34.2);
        for (int t = 0; t < 30; t++) ticker.tick(world, heart, world.getBlockState(heart), entity);
        dump.printf("leash34.2 removed=%b%n", tree.isRemoved());
        // 5. Leash: a linked creaking 35 blocks from the heart.
        tree.setPos(10.5, 80, 10.5 + 35);
        for (int t = 0; t < 30; t++) ticker.tick(world, heart, world.getBlockState(heart), entity);
        dump.printf("leash35 removed=%b%n", tree.isRemoved());
        // Hold each phantom in place so circling cannot change which players are in range.
        player.setPos(0.5, 80, 0.5);
        for (int distance : new int[]{20, 10}) {
            var phantom = (net.minecraft.world.entity.monster.Phantom) EntityTypes.PHANTOM.create(world, EntitySpawnReason.COMMAND);
            placeMob(world, phantom, 0.5, 100, 0.5 - distance);
            for (int t = 0; t < 200 && phantom.getTarget() == null; t++) {
                phantom.setPos(0.5, 100, 0.5 - distance);
                phantom.setDeltaMovement(Vec3.ZERO);
                phantom.tick();
            }
            dump.printf("fixed %d target=%s%n", distance, phantom.getTarget() != null);
            phantom.discard();
        }
    }

    static void special(ServerLevel world, boolean spawning) throws Exception {
        flatGround(world);
        var server = world.getServer();
        server.setDifficulty(Difficulty.HARD, true);
        var source = server.createCommandSourceStack().withSuppressedOutput();
        server.getCommands().performPrefixedCommand(source, "time set midnight");
        world.tick(() -> true);
        var player = anchor(world, 0, 0.5, 80, 0.5, false);
        player.setGameMode(GameType.SURVIVAL);
        if (spawning) {
            var rest = net.minecraft.stats.Stats.CUSTOM.get(net.minecraft.stats.Stats.TIME_SINCE_REST);
            for (int ticks : new int[]{72000, 144000, 100000000}) {
                player.getStats().setValue(player, rest, ticks);
                for (int seed = 0; seed < 64; ++seed) {
                    world.getRandom().setSeed(seed);
                    new net.minecraft.world.level.levelgen.PhantomSpawner().tick(world, true);
                    var pack = world.getEntities(player, PLOT, e -> e.getType() == EntityTypes.PHANTOM);
                    dump.printf("%d %d %d", ticks, seed, pack.size());
                    for (var mob : pack) {
                        dump.printf(" %d %d %d", mob.getBlockX(), mob.getBlockY(), mob.getBlockZ());
                        mob.discard();
                    }
                    dump.println();
                }
            }
            return;
        }
        for (var type : List.of(EntityTypes.ENDERMITE, EntityTypes.SILVERFISH, EntityTypes.CREAKING, EntityTypes.PHANTOM)) {
            var mob = type.create(world, EntitySpawnReason.COMMAND);
            dump.printf("size %s %s %s %s %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(type), mob.getBbWidth(),
                mob.getBbHeight(), mob.getEyeHeight(), mob.getMaxHealth());
        }
        var mite = placeMob(world, EntityTypes.ENDERMITE.create(world, EntitySpawnReason.COMMAND), 3, 80, 3);
        mite.setNoAi(true);
        for (int i = 1; i <= 2401; ++i) {
            mite.tick();
            if (mite.isRemoved()) { dump.println("expire " + i); break; }
        }
        var fish = placeMob(world, EntityTypes.SILVERFISH.create(world, EntitySpawnReason.COMMAND), 2, 80, 2);
        var stone = new BlockPos(2, 79, 2);
        world.setBlockAndUpdate(stone, Blocks.INFESTED_STONE.defaultBlockState());
        fish.hurtServer(world, world.damageSources().playerAttack(player), 1);
        for (int i = 1; i <= 40; ++i) {
            fish.setPos(2, 80, 2);
            fish.tick();
            if (world.getBlockState(stone).isAir()) { dump.println("call " + i); break; }
        }
        var heart = new BlockPos(4, 81, 4);
        for (var pos : List.of(heart.above(), heart.below())) world.setBlockAndUpdate(pos, Blocks.PALE_OAK_LOG.defaultBlockState());
        world.setBlockAndUpdate(heart, Blocks.CREAKING_HEART.defaultBlockState());
        world.removeBlock(heart.above(), false);
        world.setBlockAndUpdate(heart.above(), Blocks.PALE_OAK_LOG.defaultBlockState());
        world.getGameRules().set(GameRules.SPAWN_MOBS, true, server);
        for (int i = 0; i < 400; i++) {
            world.tick(() -> true);
            var found = world.getEntities(player, PLOT, e -> e.getType() == EntityTypes.CREAKING);
            if (!found.isEmpty()) {
                var tree = (net.minecraft.world.entity.monster.creaking.Creaking) found.getFirst();
                world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
                world.getEntities(player, PLOT, e -> e instanceof Mob && e != tree).forEach(e -> e.discard());
                player.setHealth(20);
                player.setPos(0.5, 80, 0.5);
                player.setYRot(0);
                player.setXRot(0);
                for (boolean blocked : List.of(false, true)) {
                    for (int y = 80; y < 83; y++) {
                        world.setBlockAndUpdate(new BlockPos(0, y, 2), (blocked ? Blocks.STONE : Blocks.AIR).defaultBlockState());
                    }
                    for (int t = 0; t < 120; t++) {
                        player.setYHeadRot(0);
                        tree.setPos(0.5, 80, 3.5);
                        world.tick(() -> true);
                    }
                    dump.printf("sight %b %b %b%n", blocked, tree.canMove(), tree.isActive());
                }
                tree.hurtServer(world, world.damageSources().playerAttack(player), 1);
                long resin = BlockPos.betweenClosedStream(heart.offset(-3,-3,-3), heart.offset(3,3,3))
                    .filter(p -> world.getBlockState(p).is(Blocks.RESIN_CLUMP)).count();
                dump.printf("linked %s %b%n", tree.getHealth(), resin > 0);
                world.removeBlock(heart, false);
                for (int t = 0; t <= 100; t++) {
                    if (tree.isRemoved()) { dump.println("break " + t); break; }
                    world.tick(() -> true);
                }
                break;
            }
        }
        if (!world.getBlockState(heart).isAir()) throw new AssertionError("No linked creaking");
        world.setBlockAndUpdate(heart, Blocks.CREAKING_HEART.defaultBlockState());
        world.removeBlock(heart.above(), false);
        world.setBlockAndUpdate(heart.above(), Blocks.PALE_OAK_LOG.defaultBlockState());
        world.getGameRules().set(GameRules.SPAWN_MOBS, true, server);
        for (int i = 0; i < 400; i++) {
            world.tick(() -> true);
            var found = world.getEntities(player, PLOT, e -> e.getType() == EntityTypes.CREAKING);
            if (found.isEmpty()) continue;
            var tree = found.getFirst();
            server.getCommands().performPrefixedCommand(source, "time set day");
            for (int t = 0; t < 200 && !tree.isRemoved(); t++) world.tick(() -> true);
            dump.println("dawn " + tree.isRemoved());
            return;
        }
        throw new AssertionError("No second creaking at dawn");
    }

    static void ghast(ServerLevel world) throws Exception {
        var server = world.getServer();
        server.setDifficulty(Difficulty.NORMAL, true);
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        world.getGameRules().set(GameRules.MOB_GRIEFING, false, server);
        world.getChunk(0, 0);
        var ghast = placeMob(world, EntityTypes.GHAST.create(world, EntitySpawnReason.COMMAND), 12.5, 70, 8.5);
        ghast.setNoAi(true);
        var manager = ServerLevel.class.getDeclaredField("entityManager");
        manager.setAccessible(true);
        ((PersistentEntitySectionManager<?>) manager.get(world)).updateChunkStatus(ghast.chunkPosition(), Visibility.TRACKED);
        var player = anchor(world, 0, 3.5, 70, 8.5, false);
        player.setGameMode(GameType.SURVIVAL);
        player.setYRot(-90);
        var shot = new net.minecraft.world.entity.projectile.hurtingprojectile.LargeFireball(
            world, ghast, new Vec3(-1, 0, 0), 1);
        shot.setPos(5.5, 72, 8.5);
        world.addFreshEntity(shot);
        var fixtures = new CompoundTag();
        fixtures.put("ghast", saveMob(world, ghast));
        var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
        shot.save(output);
        fixtures.put("fireball", output.buildResult());
        try (var file = new DataOutputStream(Files.newOutputStream(Path.of("ghast.nbt")))) {
            NbtIo.write(fixtures, file);
        }
        dump.printf("ghast %.2f x %.2f, eyes %.2f, health %.0f%n",
            ghast.getBbWidth(), ghast.getBbHeight(), ghast.getEyeHeight(), ghast.getHealth());
        player.attack(shot);
        dump.printf("reflected %s velocity %.2f %.2f %.2f%n",
            shot.getOwner() == player, shot.getDeltaMovement().x, shot.getDeltaMovement().y,
            shot.getDeltaMovement().z);
        int elapsed = 0;
        while (!shot.isRemoved() && elapsed < 20) {
            world.tickNonPassenger(shot);
            elapsed++;
        }
        dump.printf("impact after %d ticks at %.2f, ghast health %.0f%n", elapsed, shot.getX(), ghast.getHealth());
    }

    static void netherMobs(ServerLevel world) throws Exception {
        var server = world.getServer();
        server.setDifficulty(Difficulty.NORMAL, true);
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        world.getChunk(0, 0);
        double y = world.getHeight(Heightmap.Types.WORLD_SURFACE, 8, 8);
        var player = anchor(world, 0, 10.5, y, 8.5, false);
        player.setGameMode(GameType.SURVIVAL);
        var source = placeMob(world, EntityTypes.ZOMBIFIED_PIGLIN.create(world, EntitySpawnReason.COMMAND), 8.5, y, 8.5);
        source.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.GOLDEN_SWORD));
        var nearby = placeMob(world, EntityTypes.ZOMBIFIED_PIGLIN.create(world, EntitySpawnReason.COMMAND), 14.5, y, 8.5);
        var inside = placeMob(world, EntityTypes.ZOMBIFIED_PIGLIN.create(world, EntitySpawnReason.COMMAND), 43, y, 8.5);
        var outside = placeMob(world, EntityTypes.ZOMBIFIED_PIGLIN.create(world, EntitySpawnReason.COMMAND), 46, y, 8.5);
        var high = placeMob(world, EntityTypes.ZOMBIFIED_PIGLIN.create(world, EntitySpawnReason.COMMAND), 12, y + 12, 8.5);
        var group = List.of(source, nearby, inside, outside, high);
        var positions = group.stream().map(Mob::position).toList();
        // This probe advances mobs directly, without a network player's chunk tickets.
        var manager = ServerLevel.class.getDeclaredField("entityManager");
        manager.setAccessible(true);
        var sections = (PersistentEntitySectionManager<?>) manager.get(world);
        group.stream().map(Mob::chunkPosition).distinct()
            .forEach(chunk -> sections.updateChunkStatus(chunk, Visibility.TRACKED));
        for (int i = 0; i < 10; i++) for (var mob : group) world.tickNonPassenger(mob);
        for (int i = 0; i < group.size(); i++) group.get(i).setPos(positions.get(i));
        dump.printf("follow range %.1f, before hit %s%n",
            source.getAttributeValue(Attributes.FOLLOW_RANGE), source.getTarget() != null);
        source.hurtServer(world, world.damageSources().playerAttack(player), 1);
        for (int i = 0; i < 10 && source.getTarget() == null; i++) world.tickNonPassenger(source);
        dump.printf("alert targets at source, 6 across, 34.5 across, 37.5 across, 12 up %s%n",
            group.stream().map(mob -> mob.getTarget() == player).toList());
        for (int i = 0; i < 10; i++) for (var mob : group) world.tickNonPassenger(mob);
        dump.printf("remaining anger ticks %d%n", source.getPersistentAngerEndTime() - world.getGameTime());

        var hoglin = placeMob(world, EntityTypes.HOGLIN.create(world, EntitySpawnReason.COMMAND), 72.5, y, 8.5);
        var piglin = placeMob(world, EntityTypes.PIGLIN.create(world, EntitySpawnReason.COMMAND), 80.5, y, 8.5);
        piglin.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.CROSSBOW));
        piglin.getInventory().setItem(0, new ItemStack(Items.GOLD_NUGGET, 4));
        var brute = placeMob(world, EntityTypes.PIGLIN_BRUTE.create(world, EntitySpawnReason.COMMAND), 88.5, y, 8.5);
        brute.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.GOLDEN_AXE));
        var zoglin = placeMob(world, EntityTypes.ZOGLIN.create(world, EntitySpawnReason.COMMAND), 96.5, y, 8.5);
        var fixtures = new CompoundTag();
        for (var mob : List.of(source, hoglin, piglin, brute, zoglin)) {
            var nbt = saveMob(world, mob);
            fixtures.put(mob.getType().toString(), nbt);
        }
        try (var output = new DataOutputStream(Files.newOutputStream(Path.of("nether-mobs.nbt")))) {
            NbtIo.write(fixtures, output);
        }
        for (int tick = 1; tick <= 301; tick++) {
            for (var mob : List.of(hoglin, piglin, brute)) {
                if (mob.isAlive()) world.tickNonPassenger(mob);
            }
            if (tick >= 300)
                dump.printf("conversion tick %d removed %s%n", tick,
                    List.of(hoglin, piglin, brute).stream().map(Mob::isRemoved).toList());
        }
    }

    static void pathRecompute(ServerLevel world) throws Exception {
        var server = world.getServer();
        var rules = world.getGameRules();
        rules.set(GameRules.SPAWN_MOBS, false, server);
        rules.set(GameRules.RANDOM_TICK_SPEED, 0, server);
        rules.set(GameRules.ADVANCE_WEATHER, false, server);
        rules.set(GameRules.ADVANCE_TIME, false, server);
        var chunks = world.getChunkSource();
        chunks.setViewDistance(10);
        chunks.setSimulationDistance(10);
        anchor(world, 0, 16.5, 110.0, 8.5, true);
        for (int cx = -2; cx <= 5; cx++) {
            for (int cz = -2; cz <= 3; cz++) {
                world.getChunk(cx, cz);
            }
        }
        for (int w = 0; w < 5; w++) {
            world.tick(() -> true);
        }
        var goalField = Mob.class.getDeclaredField("goalSelector");
        goalField.setAccessible(true);
        var targetField = Mob.class.getDeclaredField("targetSelector");
        targetField.setAccessible(true);
        int y = 80;
        var air = Blocks.AIR.defaultBlockState();
        var stone = Blocks.STONE.defaultBlockState();
        var cobble = Blocks.COBBLESTONE.defaultBlockState();
        var dirt = Blocks.DIRT.defaultBlockState();
        var grass = Blocks.GRASS_BLOCK.defaultBlockState();
        var shortGrass = Blocks.SHORT_GRASS.defaultBlockState();
        var leaves1 = Blocks.OAK_LEAVES.defaultBlockState().setValue(BlockStateProperties.DISTANCE, 1).setValue(BlockStateProperties.PERSISTENT, true);
        var leaves2 = Blocks.OAK_LEAVES.defaultBlockState().setValue(BlockStateProperties.DISTANCE, 2).setValue(BlockStateProperties.PERSISTENT, true);
        var lowerClosed = Blocks.OAK_DOOR.defaultBlockState();
        var upperClosed = lowerClosed.setValue(BlockStateProperties.DOUBLE_BLOCK_HALF, net.minecraft.world.level.block.state.properties.DoubleBlockHalf.UPPER);
        var lowerOpen = lowerClosed.setValue(BlockStateProperties.OPEN, true);
        var upperOpen = upperClosed.setValue(BlockStateProperties.OPEN, true);

        for (var scenario : List.of(
                "wall_late", "wall_early", "floor_removed",
                "door_closed", "door_opened", "shortcut_wall",
                "cosmetic_same_class", "far_solid",
                "near_fire", "near_water", "near_lava", "near_cactus")) {
            // Reset arena: stone floor at y-1, air at y..y+2, cleared chasm below.
            for (int x = -2; x <= 44; x++) {
                for (int z = 0; z <= 16; z++) {
                    for (int dy = -5; dy <= 2; dy++) {
                        var p = new BlockPos(x, y + dy, z);
                        world.setBlock(p, dy == -1 ? stone : air, Block.UPDATE_NONE);
                        world.getPathTypeCache().invalidate(p);
                    }
                }
            }
            if (scenario.equals("door_closed") || scenario.equals("door_opened") || scenario.equals("shortcut_wall")) {
                int zMin = scenario.equals("door_closed") ? 6 : 5;
                int zMax = scenario.equals("door_closed") ? 10 : 11;
                for (int z = zMin; z <= zMax; z++) {
                    for (int dy = 0; dy <= 1; dy++) {
                        var p = new BlockPos(10, y + dy, z);
                        world.setBlock(p, stone, Block.UPDATE_NONE);
                        world.getPathTypeCache().invalidate(p);
                    }
                }
                if (scenario.equals("door_closed")) {
                    world.setBlock(new BlockPos(10, y, 8), lowerOpen, Block.UPDATE_NONE);
                    world.setBlock(new BlockPos(10, y + 1, 8), upperOpen, Block.UPDATE_NONE);
                    world.getPathTypeCache().invalidate(new BlockPos(10, y, 8));
                    world.getPathTypeCache().invalidate(new BlockPos(10, y + 1, 8));
                } else if (scenario.equals("door_opened")) {
                    world.setBlock(new BlockPos(10, y, 8), lowerClosed, Block.UPDATE_NONE);
                    world.setBlock(new BlockPos(10, y + 1, 8), upperClosed, Block.UPDATE_NONE);
                    world.getPathTypeCache().invalidate(new BlockPos(10, y, 8));
                    world.getPathTypeCache().invalidate(new BlockPos(10, y + 1, 8));
                }
            }
            if (scenario.equals("cosmetic_same_class")) {
                var p = new BlockPos(8, y, 7);
                world.setBlock(p, leaves1, Block.UPDATE_NONE);
                world.getPathTypeCache().invalidate(p);
            }
            var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 2.5, y, 8.5);
            pig.setNoGravity(false);
            ((net.minecraft.world.entity.ai.goal.GoalSelector) goalField.get(pig)).removeAllGoals(g -> true);
            ((net.minecraft.world.entity.ai.goal.GoalSelector) targetField.get(pig)).removeAllGoals(g -> true);
            // Advance game time so each scenario starts cleanly past any previous timer.
            for (int w = 0; w < 25; w++) {
                world.tick(() -> true);
            }
            pig.setPos(2.5, y, 8.5);
            pig.setDeltaMovement(Vec3.ZERO);
            pig.setYRot(0);
            pig.setYHeadRot(0);
            pig.setYBodyRot(0);
            pig.getRandom().setSeed(42);
            pig.setOnGround(true);
            var nav = pig.getNavigation();
            float health = pig.getHealth();
            boolean moved = nav.moveTo(14.5, y, 8.5, 1.0);
            var lastPath = nav.getPath();
            int recomputes = 0;
            var recomputeTicks = new ArrayList<Integer>();
            boolean detoured = false;
            boolean fell = false;
            dump.printf("scenario %s moved=%s ground=%s below=%s start_nodes=%d start_reach=%s%n",
                scenario, moved, pig.onGround(), world.getBlockState(new BlockPos(2, y - 1, 8)),
                lastPath == null ? 0 : lastPath.getNodeCount(), lastPath != null && lastPath.canReach());

            for (int t = 1; t <= 160; t++) {
                switch (scenario) {
                    case "wall_late" -> {
                        if (t == 25) {
                            for (int z = 6; z <= 10; z++) {
                                world.setBlock(new BlockPos(10, y, z), stone, Block.UPDATE_ALL);
                                world.setBlock(new BlockPos(10, y + 1, z), stone, Block.UPDATE_ALL);
                            }
                        }
                    }
                    case "wall_early" -> {
                        if (t == 5) {
                            for (int z = 6; z <= 10; z++) {
                                world.setBlock(new BlockPos(8, y, z), stone, Block.UPDATE_ALL);
                                world.setBlock(new BlockPos(8, y + 1, z), stone, Block.UPDATE_ALL);
                            }
                        }
                    }
                    case "floor_removed" -> {
                        if (t == 25) {
                            for (int x = 9; x <= 12; x++) {
                                for (int z = 0; z <= 16; z++) {
                                    world.setBlock(new BlockPos(x, y - 1, z), air, Block.UPDATE_ALL);
                                }
                            }
                        }
                    }
                    case "door_closed" -> {
                        if (t == 25) {
                            world.setBlock(new BlockPos(10, y, 8), lowerClosed, Block.UPDATE_ALL);
                            world.setBlock(new BlockPos(10, y + 1, 8), upperClosed, Block.UPDATE_ALL);
                        }
                    }
                    case "door_opened" -> {
                        if (t == 25) {
                            world.setBlock(new BlockPos(10, y, 8), lowerOpen, Block.UPDATE_ALL);
                            world.setBlock(new BlockPos(10, y + 1, 8), upperOpen, Block.UPDATE_ALL);
                        }
                    }
                    case "shortcut_wall" -> {
                        if (t == 25) {
                            world.setBlock(new BlockPos(10, y, 8), air, Block.UPDATE_ALL);
                            world.setBlock(new BlockPos(10, y + 1, 8), air, Block.UPDATE_ALL);
                        }
                    }
                    case "cosmetic_same_class" -> {
                        if (t >= 22 && t <= 45) {
                            world.setBlock(new BlockPos(9, y - 1, 8), (t % 2 == 0) ? cobble : stone, Block.UPDATE_ALL);
                            world.setBlock(new BlockPos(10, y - 1, 8), (t % 2 == 0) ? dirt : grass, Block.UPDATE_ALL);
                            world.setBlock(new BlockPos(11, y, 8), (t % 2 == 0) ? shortGrass : air, Block.UPDATE_ALL);
                            world.setBlock(new BlockPos(8, y, 7), (t % 2 == 0) ? leaves2 : leaves1, Block.UPDATE_ALL);
                        }
                    }
                    case "far_solid" -> {
                        if (t >= 22 && t <= 45) {
                            world.setBlock(new BlockPos(40, y, 8), (t % 2 == 0) ? stone : air, Block.UPDATE_ALL);
                            world.setBlock(new BlockPos(40, y + 1, 8), (t % 2 == 0) ? stone : air, Block.UPDATE_ALL);
                        }
                    }
                    case "near_fire" -> {
                        if (t == 25) {
                            world.setBlock(new BlockPos(10, y, 8), Blocks.FIRE.defaultBlockState(), Block.UPDATE_ALL);
                        }
                    }
                    case "near_water" -> {
                        if (t == 25) {
                            world.setBlock(new BlockPos(10, y, 8), Blocks.WATER.defaultBlockState(), Block.UPDATE_ALL);
                        }
                    }
                    case "near_lava" -> {
                        if (t == 25) {
                            world.setBlock(new BlockPos(10, y, 8), Blocks.LAVA.defaultBlockState(), Block.UPDATE_ALL);
                        }
                    }
                    case "near_cactus" -> {
                        if (t == 25) {
                            world.setBlock(new BlockPos(10, y - 1, 8), Blocks.SAND.defaultBlockState(), Block.UPDATE_ALL);
                            world.setBlock(new BlockPos(10, y, 8), Blocks.CACTUS.defaultBlockState(), Block.UPDATE_ALL);
                        }
                    }
                }
                var afterEdit = nav.getPath();
                if (afterEdit != lastPath && afterEdit != null) {
                    recomputes++;
                    recomputeTicks.add(t);
                    lastPath = afterEdit;
                    dump.printf("  recompute_on_edit tick=%d pos=%.2f,%.2f,%.2f nodes=%d reach=%s%n",
                        t, pig.getX(), pig.getY(), pig.getZ(), afterEdit.getNodeCount(), afterEdit.canReach());
                }
                world.tick(() -> true);
                if (scenario.equals("near_lava") && pig.getHealth() < health) {
                    health = pig.getHealth();
                    dump.printf("  burn %d %.6f %.1f%n", t, pig.getX(), health);
                }
                var afterTick = nav.getPath();
                if (afterTick != lastPath && afterTick != null) {
                    recomputes++;
                    recomputeTicks.add(t);
                    lastPath = afterTick;
                    dump.printf("  recompute_on_tick tick=%d pos=%.2f,%.2f,%.2f nodes=%d reach=%s%n",
                        t, pig.getX(), pig.getY(), pig.getZ(), afterTick.getNodeCount(), afterTick.canReach());
                }
                if (Math.abs(pig.getZ() - 8.5) > 1.5) detoured = true;
                if (pig.getY() < y - 0.5) fell = true;
            }
            dump.printf("result %s pos=%.2f,%.2f,%.2f recomputes=%d ticks=%s detoured=%s fell=%s done=%s%n",
                scenario, pig.getX(), pig.getY(), pig.getZ(), recomputes, recomputeTicks, detoured, fell, nav.isDone());
            pig.discard();
        }
    }

    static void peaceful(ServerLevel world) {
        var server = world.getServer();
        server.setDifficulty(Difficulty.PEACEFUL, true);
        world.getChunk(0, 0);
        record Case(int health, int food, float saturation, int disabledTicks, int ticks) {}
        for (var test : List.of(new Case(8, 0, 0, 0, 200), new Case(12, 0, 0, 85, 120),
                new Case(10, 17, 0, 0, 100), new Case(10, 20, 0, 0, 80),
                new Case(16, 20, 0, 0, 80), new Case(18, 20, 6, 0, 40),
                new Case(20, 0, 0, 10, 440), new Case(20, 20, 19.5f, 0, 40),
                new Case(20, 8, 8, 10, 20), new Case(20, 20, 5, 25, 80))) {
            var profile = new GameProfile(UUID.randomUUID(), "PeacefulProbe");
            var player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
            var packets = new ArrayList<ClientboundSetHealthPacket>();
            player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND),
                    player, CommonListenerCookie.createInitial(profile, false)) {
                @Override public void send(net.minecraft.network.protocol.Packet<?> packet) {
                    if (packet instanceof ClientboundSetHealthPacket update) packets.add(update);
                }
                @Override public boolean hasClientLoaded() { return true; }
            };
            player.setPos(8.5, -60, 8.5);
            player.setGameMode(GameType.SURVIVAL);
            player.setHealth(test.health);
            var food = player.getFoodData();
            food.setFoodLevel(test.food);
            food.setSaturation(test.saturation);
            dump.printf("case %d %d %s%n", test.health, test.food, test.saturation);
            for (int tick = 1; tick <= test.ticks; tick++) {
                boolean enabled = tick > test.disabledTicks;
                if (tick == 1 || tick == test.disabledTicks + 1) {
                    world.getGameRules().set(GameRules.NATURAL_HEALTH_REGENERATION, enabled, server);
                }
                packets.clear();
                world.tickNonPassenger(player);
                player.doTick();
                var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                food.addAdditionalSaveData(output);
                var saved = output.buildResult();
                dump.printf("%d %b %d %s %s", player.tickCount, enabled, saved.getIntOr("foodTickTimer", 0),
                    saved.getFloatOr("foodExhaustionLevel", 0), food.getSaturationLevel());
                for (var packet : packets) {
                    dump.printf(" %s %d %s", packet.getHealth(), packet.getFood(), packet.getSaturation());
                }
                dump.println();
            }
        }
    }

    static void suffocation(ServerLevel world) {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        world.getGameRules().set(GameRules.NATURAL_HEALTH_REGENERATION, false, server);
        world.getChunk(0, 0);
        var head = new BlockPos(8, -59, 8);
        var foot = head.below();
        for (var name : List.of("stone", "head_only", "glass", "leaves", "slab_bottom",
                "slab_top", "slab_double", "farmland", "above_farmland",
                "edge", "sliver", "touch", "outside", "corner",
                "eye_below", "eye_on_face", "eye_above", "creative", "spectator", "pig",
                "falling_sand", "falling_gravel")) {
            var state = switch (name) {
                case "glass" -> Blocks.GLASS.defaultBlockState();
                case "farmland", "above_farmland" -> Blocks.FARMLAND.defaultBlockState();
                case "leaves" -> Blocks.OAK_LEAVES.defaultBlockState();
                case "slab_bottom" -> Blocks.STONE_SLAB.defaultBlockState();
                case "slab_top", "slab_double" -> Blocks.STONE_SLAB.defaultBlockState().setValue(
                    BlockStateProperties.SLAB_TYPE,
                    name.equals("slab_top")
                        ? SlabType.TOP
                        : SlabType.DOUBLE);
                case "falling_sand", "falling_gravel" -> Blocks.AIR.defaultBlockState();
                default -> Blocks.STONE.defaultBlockState();
            };
            world.setBlock(head, state, Block.UPDATE_NONE);
            world.setBlock(foot, name.equals("head_only") ? Blocks.AIR.defaultBlockState()
                : name.equals("pig") ? state : Blocks.GLASS.defaultBlockState(), Block.UPDATE_NONE);
            // Use glass at foot level to keep the player in their current pose.
            double half = (0.6F * 0.8F) / 2.0;
            double x = switch (name) {
                case "edge", "corner" -> 8 - half + 0.001;
                case "sliver" -> 8 - half + 0.00000005;
                case "touch" -> 8 - half;
                case "outside" -> 8 - half - 0.001;
                default -> 8.5;
            };
            double z = name.equals("corner") ? x : 8.5;
            double y = switch (name) {
                case "eye_below" -> head.getY() - (double) 1.62F - 0.000001;
                case "eye_on_face" -> head.getY() - (double) 1.62F;
                case "eye_above" -> head.getY() - (double) 1.62F + 0.000001;
                case "farmland" -> head.getY() + 0.9 - (double) 1.62F;
                case "above_farmland" -> head.getY() + 0.97 - (double) 1.62F;
                default -> foot.getY();
            };
            LivingEntity subject;
            if (name.equals("pig")) {
                var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
                pig.setNoAi(true);
                subject = pig;
            } else {
                var profile = new GameProfile(UUID.randomUUID(), "SuffocationProbe");
                var player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
                player.connection = new ServerGamePacketListenerImpl(server,
                    new Connection(PacketFlow.SERVERBOUND), player,
                    CommonListenerCookie.createInitial(profile, false)) {
                    @Override public void send(net.minecraft.network.protocol.Packet<?> packet) {}
                    @Override public boolean hasClientLoaded() { return true; }
                };
                player.setGameMode(switch (name) {
                    case "creative" -> GameType.CREATIVE;
                    case "spectator" -> GameType.SPECTATOR;
                    default -> GameType.SURVIVAL;
                });
                subject = player;
            }
            subject.setNoGravity(true);
            var falling = switch (name) {
                case "falling_sand" -> FallingBlockEntity.fall(world, head.above(4), Blocks.SAND.defaultBlockState());
                case "falling_gravel" -> FallingBlockEntity.fall(world, head.above(4), Blocks.GRAVEL.defaultBlockState());
                default -> null;
            };
            dump.print(name);
            for (int tick = 1; tick <= 25; ++tick) {
                if (falling != null && !falling.isRemoved()) {
                    falling.tick();
                    if (world.getBlockState(head).is(falling.getBlockState().getBlock())) {
                        dump.printf(" %d:landed", tick);
                    }
                }
                subject.setPos(x, y, z);
                subject.setDeltaMovement(Vec3.ZERO);
                float health = subject.getHealth();
                if (subject instanceof ServerPlayer player) {
                    player.tick();
                    player.doTick();
                } else {
                    subject.tick();
                }
                if (subject.getHealth() != health) {
                    var damage = subject.getLastDamageSource().typeHolder().unwrapKey().orElseThrow();
                    dump.printf(" %d:%s:%.0f", tick, damage.identifier(), health - subject.getHealth());
                }
            }
            dump.println();
        }
    }

    static String waterData(Mob mob) {
        var values = mob.getEntityData().getNonDefaultValues();
        if (values == null) return "-";
        return values.stream().filter(v -> v.id() >= 16).map(v -> v.id() + "=" + v.value())
            .collect(java.util.stream.Collectors.joining(",", "[", "]"));
    }

    static List<net.minecraft.world.entity.EntityType<? extends Mob>> waterTypes() { return List.of(
        EntityTypes.COD, EntityTypes.SALMON, EntityTypes.TROPICAL_FISH, EntityTypes.PUFFERFISH,
        EntityTypes.SQUID, EntityTypes.GLOW_SQUID, EntityTypes.AXOLOTL, EntityTypes.TADPOLE,
        EntityTypes.DOLPHIN, EntityTypes.NAUTILUS); }

    static void school(ServerLevel world, ServerPlayer player, String scenario) {
        var at = new BlockPos(8, 80, 8);
        var members = new ArrayList<Mob>();
        for (var type : List.of(EntityTypes.COD, EntityTypes.SALMON, EntityTypes.TROPICAL_FISH)) {
            for (int seed = 0; seed < 256; seed++) {
                if (scenario.equals("school")) player.setPos(2.5, 80, 2.5);
                else player.setPos(8.5, 100, 8.5);
                net.minecraft.world.entity.SpawnGroupData group = null;
                for (int i = 0; i < 5; i++) {
                    var fish = type.create(world, EntitySpawnReason.NATURAL);
                    fish.setPos(5.5 + i, 80, 8.5);
                    fish.getRandom().setSeed(seed * 123L + i);
                    group = fish.finalizeSpawn(world, world.getCurrentDifficultyAt(at), EntitySpawnReason.NATURAL, group);
                    world.addFreshEntity(fish);
                    members.add(fish);
                }
                for (int t = 1; t <= 100; t++) {
                    if (scenario.equals("approach") && t == 11) player.setPos(7.5, 80, 7.5);
                    for (var fish : members) world.tickNonPassenger(fish);
                    var leader = members.getFirst();
                    var distance = members.stream().mapToDouble(m -> m.distanceTo(leader)).sum() / 4;
                    double retreat = members.subList(1, 5).stream().mapToDouble(m -> m.distanceTo(player)).average().orElseThrow();
                    dump.printf("%s %s %d %d %.4f %s %.4f%n", scenario, type, seed, t, distance, vector(leader.position()), retreat);
                }
                members.forEach(Entity::discard);
                members.clear();
            }
        }
    }

    static void aquaticLoot(ServerLevel world, ServerPlayer player) {
        var sword = new ItemStack(Items.DIAMOND_SWORD);
        sword.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.LOOTING), 3);
        for (var type : waterTypes()) {
            String name = BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
            world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, PLOT).forEach(Entity::discard);
            dump.printf("tracking %s %d%n", name, type.clientTrackingRange());
            for (String trial : List.of("drops", "burning", "looting")) {
                if (trial.equals("burning") && type != EntityTypes.COD && type != EntityTypes.SALMON) continue;
                if (trial.equals("looting") && type != EntityTypes.SQUID && type != EntityTypes.GLOW_SQUID) continue;
                player.setItemInHand(InteractionHand.MAIN_HAND, trial.equals("looting") ? sword : ItemStack.EMPTY);
                for (int i = 0; i < 2048; i++) {
                    var subject = type.create(world, EntitySpawnReason.COMMAND);
                    subject.setPos(8.5, 80, 8.5);
                    if (trial.equals("burning")) subject.setRemainingFireTicks(100);
                    subject.hurtServer(world, trial.equals("looting") ? subject.damageSources().playerAttack(player)
                        : subject.damageSources().generic(), 40);
                    dump.printf("%s %s %d", trial, name, i);
                    for (var item : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, PLOT)) {
                        dump.printf(" %s %d", item.getItem().getItem(), item.getItem().getCount());
                        item.discard();
                    }
                    dump.println();
                }
            }
        }
    }

    static void swimTrials(ServerLevel world, ServerPlayer player) {
        // Keep an escape from turning into a long fall off the edge of the plot.
        var server = world.getServer();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        for (int edge : new int[]{-1, 16}) {
            server.getCommands().performPrefixedCommand(source, "fill " + edge + " 78 0 " + edge + " 85 15 stone");
            server.getCommands().performPrefixedCommand(source, "fill 0 78 " + edge + " 15 85 " + edge + " stone");
        }
        for (var type : waterTypes()) {
            String name = BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
            for (boolean hit : new boolean[]{false, true}) {
                if (hit && type != EntityTypes.SQUID && type != EntityTypes.GLOW_SQUID) continue;
                player.setPos(6.5, hit ? 79 : 100, 8.5);
                // Ours are known to differ here, so the replay needs a steadier mean.
                int seeds = type == EntityTypes.AXOLOTL || type == EntityTypes.TADPOLE ? 1000 : 64;
                for (int seed = 0; seed < seeds; seed++) {
                    var mob = type.create(world, EntitySpawnReason.COMMAND);
                    mob.setPos(8.5, 80, 8.5);
                    mob.getRandom().setSeed(seed * 123L);
                    if (hit) {
                        world.tickNonPassenger(mob);
                        mob.hurtServer(world, mob.damageSources().playerAttack(player), 1);
                        mob.setDeltaMovement(Vec3.ZERO); // Isolate swimming from the hit impulse.
                    } else mob.setDeltaMovement(0.15, 0.01, -0.1);
                    for (int t = 1; t <= 100; t++) {
                        world.tickNonPassenger(mob);
                        dump.printf("%s %s %d %d %s %s%n", hit ? "escape" : "roam", name, seed, t,
                            vector(mob.position()), vector(mob.getDeltaMovement()));
                    }
                }
            }
        }
        for (boolean tempt : new boolean[]{false, true}) {
            player.setPos(1.5, 89, 8.5);
            player.setItemInHand(InteractionHand.MAIN_HAND, tempt ? new ItemStack(Items.TROPICAL_FISH_BUCKET) : ItemStack.EMPTY);
            server.getCommands().performPrefixedCommand(source, "fill 11 89 5 14 89 11 " + (tempt ? "air" : "water"));
            for (int seed = 0; seed < 32; seed++) {
                var animal = EntityTypes.AXOLOTL.create(world, EntitySpawnReason.COMMAND);
                animal.setPos(7.5, 89, 8.5);
                animal.setOnGround(true);
                animal.getRandom().setSeed(seed * 123L);
                for (int t = 1; t <= 340; t++) {
                    world.tickNonPassenger(animal);
                    dump.printf("land %s %d %d %s %b%n", tempt, seed, t, vector(animal.position()), animal.isInWater());
                }
            }
        }
        player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
    }

    static void netherBuckets(ServerLevel world) throws Exception {
        forceArea(world, 0);
        class BucketClient extends CombatClient {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                    io.netty.channel.ChannelFutureListener listener, boolean flush) {
                if (packet instanceof ClientboundSoundPacket p) {
                    events.add(p.getSound().value().location().getPath() + ":" + p.getSource() + ":" +
                        vector(new Vec3(p.getX(), p.getY(), p.getZ())) + ":" + p.getVolume() + ":" + p.getPitch());
                } else if (packet instanceof ClientboundLevelParticlesPacket p) {
                    var buffer = new RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), world.registryAccess());
                    try {
                        ClientboundLevelParticlesPacket.STREAM_CODEC.encode(buffer, p);
                        events.add("particles:" + io.netty.buffer.ByteBufUtil.hexDump(buffer));
                    } finally {
                        buffer.release();
                    }
                } else if (packet instanceof net.minecraft.network.protocol.game.ClientboundLevelEventPacket e) {
                    events.add("event:" + e.getType() + ":" + e.getData());
                } else if (packet instanceof ClientboundBundlePacket bundle) bundle.subPackets().forEach(this::send);
            }
        }
        var server = world.getServer();
        var actor = new BucketClient();
        var client = new BucketClient();
        var player = actor.join(server.overworld(), "Pourer");
        var observer = client.join(server.overworld(), "Watcher");
        var source = server.createCommandSourceStack().withSuppressedOutput();
        server.getCommands().performPrefixedCommand(source, "execute in the_nether run tp Pourer 8.5 161 8.5 0 90");
        server.getCommands().performPrefixedCommand(source, "execute in the_nether run tp Watcher 6.5 161 8.5");
        var at = new BlockPos(8, 160, 8);
        world.setBlockAndUpdate(at.below(), Blocks.STONE.defaultBlockState());
        var nozzle = at.north();
        var state = Blocks.DISPENSER.defaultBlockState().setValue(BlockStateProperties.FACING, net.minecraft.core.Direction.SOUTH);
        world.setBlockAndUpdate(nozzle, state);
        var box = (net.minecraft.world.level.block.entity.DispenserBlockEntity) world.getBlockEntity(nozzle);
        for (boolean dispensed : new boolean[]{false, true}) {
            for (var item : List.of(Items.WATER_BUCKET, Items.COD_BUCKET, Items.AXOLOTL_BUCKET)) {
                var stack = new ItemStack(item);
                client.drain();
                actor.drain();
                if (dispensed) {
                    box.setItem(0, stack);
                    state.tick(world, nozzle, world.getRandom());
                } else {
                    player.setItemInHand(InteractionHand.MAIN_HAND, stack);
                    var result = player.gameMode.useItem(player, world, stack, InteractionHand.MAIN_HAND);
                    if (!result.consumesAction()) throw new IllegalStateException("Bucket use failed");
                }
                var fish = world.getEntitiesOfClass(Mob.class, new net.minecraft.world.phys.AABB(at));
                var animal = fish.isEmpty() ? "-" : BuiltInRegistries.ENTITY_TYPE.getKey(fish.getFirst().getType())
                    + "@" + vector(fish.getFirst().position()) + ":" + fish.getFirst().isAlive();
                dump.printf("nether %b %s %s %s %s %s %s%n", dispensed, item,
                    BuiltInRegistries.BLOCK.getKey(world.getBlockState(at).getBlock()),
                    dispensed ? box.getItem(0).getItem() : player.getMainHandItem().getItem(),
                    animal, actor.drain(), client.drain());
                fish.forEach(Entity::discard);
            }
        }
        server.getPlayerList().remove(observer);
        server.getPlayerList().remove(player);
    }

    static void recovery(ServerLevel world, ServerPlayer player) throws Exception {
        player.setPos(6.5, 80, 8.5);
        for (double[] trial : new double[][]{
                {0, 2, 0, 0}, {300, 2, 0, 0}, {2350, 2, 0, 0}, {2500, 2, 0, 0},
                {0, 19, 0, 0}, {0, 21, 0, 0}, {0, 30, 0, 0}, {0, 15, 0, 15},
                {0, 19, 0, 19}, {0, 19, 0, 21}, {0, 20.3, 0, 0}, {0, 20.5, 0, 0},
                {0, 20.65, 0, 0}, {0, 20.7, 0, 0}, {0, 0, 20.3, 0}, {0, 0, 20.5, 0},
                {0, 0, -21.7, 0}, {0, 0, -21.9, 0}}) {
            int remaining = (int) trial[0];
            var offset = new Vec3(trial[1], trial[2], trial[3]);
            player.setPos(6.5, 80, 8.5);
            player.removeAllEffects();
            player.addEffect(new MobEffectInstance(MobEffects.MINING_FATIGUE, 600));
            if (remaining > 0) player.addEffect(new MobEffectInstance(MobEffects.REGENERATION, remaining));
            var hunter = EntityTypes.AXOLOTL.create(world, EntitySpawnReason.COMMAND);
            var prey = EntityTypes.COD.create(world, EntitySpawnReason.COMMAND);
            prey.setNoAi(true);
            prey.setPos(8.7, 80, 8.5);
            hunter.setPos(8.5, 80, 8.5);
            world.addFreshEntity(hunter);
            world.addFreshEntity(prey);
            for (int t = 0; t < 100 && prey.getHealth() == 3; t++) {
                hunter.setPos(8.5, 80, 8.5);
                prey.setPos(8.7, 80, 8.5);
                world.tickNonPassenger(hunter);
                world.tickNonPassenger(prey);
            }
            if (prey.getHealth() != 1) throw new IllegalStateException("No hunt");
            hunter.setPos(8.5, 80, 8.5);
            player.setPos(hunter.position().add(offset));
            prey.hurtServer(world, prey.damageSources().playerAttack(player), 10);
            world.tickNonPassenger(hunter);
            dump.printf("assist %d %s %s%n", remaining, vector(offset), effects(player.getActiveEffects()));
            prey.discard();
            hunter.discard();
        }
        player.setPos(6.5, 80, 8.5);
        var holder = EntityTypes.COW.create(world, EntitySpawnReason.COMMAND);
        holder.setPos(6.5, 80, 8.5);
        for (boolean own : new boolean[]{true, false}) {
            var animal = EntityTypes.AXOLOTL.create(world, EntitySpawnReason.COMMAND);
            animal.setPos(8.5, 80, 8.5);
            world.addFreshEntity(animal);
            animal.setLeashedTo(own ? player : holder, true);
            player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.WATER_BUCKET));
            player.interactOn(animal, InteractionHand.MAIN_HAND, Vec3.ZERO);
            var leads = world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, PLOT, e -> e.getItem().is(Items.LEAD));
            dump.printf("leashed %b %s %d%n", own, player.getMainHandItem().getItem(), leads.size());
            leads.forEach(Entity::discard);
            animal.discard();
        }
        for (int seed = 0; seed < 64; seed++) {
            var subject = EntityTypes.AXOLOTL.create(world, EntitySpawnReason.COMMAND);
            subject.setPos(8.5, 80, 8.5);
            world.tickNonPassenger(subject);
            subject.getRandom().setSeed(seed * 179L);
            subject.hurtServer(world, subject.damageSources().playerAttack(player), 5);
            for (int t = 0; t < 40; t++) {
                subject.setPos(8.5, 80, 8.5);
                world.tickNonPassenger(subject);
            }
            if (!waterData(subject).contains("19=true")) continue;
            world.addFreshEntity(subject);
            NbtIo.write(saveMob(world, subject), Path.of("playing-dead.nbt"));
            world.getServer().saveAllChunks(false, true, false);
            return;
        }
        throw new IllegalStateException("No axolotl played dead");
    }

    static void aquaticReload(ServerLevel world) throws Exception {
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, world.getServer());
        forceArea(world, 0);
        var loaded = world.getEntitiesOfClass(Mob.class, PLOT, m -> m.getType() == EntityTypes.AXOLOTL).getFirst();
        for (int t = 0; t <= 205; t++) {
            dump.printf("reload %d %s %s%n", t, waterData(loaded), saveMob(world, loaded).getCompoundOrEmpty("Brain"));
            world.tickNonPassenger(loaded);
        }
    }

    static void aquatic(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 0);
        var client = eventClient(world);
        var player = client.join(world, "Swimmer");
        player.setNoGravity(true);
        player.setPos(8.5, 80, 8.5);
        var source = server.createCommandSourceStack();
        server.getCommands().performPrefixedCommand(source, "fill 0 77 0 15 77 15 stone");
        server.getCommands().performPrefixedCommand(source, "fill 0 78 0 15 83 15 water");
        server.getCommands().performPrefixedCommand(source, "fill 0 88 0 15 88 15 stone");
        var at = new BlockPos(8, 80, 8);
        for (var type : waterTypes()) {
            String name = BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
            var mob = type.create(world, EntitySpawnReason.NATURAL);
            mob.setPos(8.5, 80, 8.5);
            mob.getRandom().setSeed(43);
            mob.finalizeSpawn(world, world.getCurrentDifficultyAt(at), EntitySpawnReason.NATURAL, null);
            var cat = type.getCategory();
            dump.printf("type %s %s %d %d %d %s %s %s %s %s %s %s %s %s%n", name, cat, cat.getMaxInstancesPerChunk(),
                cat.getDespawnDistance(), mob.getMaxSpawnClusterSize(), type.getWidth(), type.getHeight(),
                mob.getBbWidth(), mob.getBbHeight(), mob.getEyeHeight(), mob.getMaxHealth(),
                mob.getAttributeValue(Attributes.MOVEMENT_SPEED), mob.getAttributeValue(Attributes.FOLLOW_RANGE), waterData(mob));
            if (type == EntityTypes.SALMON || type == EntityTypes.AXOLOTL || type == EntityTypes.TROPICAL_FISH) {
                var saved = saveMob(world, mob);
                if (type == EntityTypes.SALMON) saved.putString("type", "large");
                saved.putBoolean("Invulnerable", true);
                if (type == EntityTypes.AXOLOTL) {
                    saved.putInt("Variant", 4);
                    saved.putInt("Age", -1200);
                }
                if (type == EntityTypes.TROPICAL_FISH) saved.putInt("Variant", 0x04090300);
                mob.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), saved));
            }
            mob.setCustomName(Component.literal("Bubbles"));
            dump.printf("named %s %b%n", name, mob.isPersistenceRequired() || mob.requiresCustomPersistence());
            mob.setHealth(2);
            mob.setNoAi(true);
            mob.setSilent(true);
            mob.setNoGravity(true);
            mob.setGlowingTag(true);
            player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.WATER_BUCKET));
            mob.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
            var stack = player.getMainHandItem();
            dump.println("bucket " + name + " " + stackBytes(world, stack) + " " + ItemStack.CODEC.encodeStart(
                world.registryAccess().createSerializationContext(net.minecraft.nbt.NbtOps.INSTANCE), stack).getOrThrow());
            if (!stack.is(Items.WATER_BUCKET)) {
                player.setPos(10.5, 80, 10.5);
                player.setXRot(90);
                stack.use(world, player, InteractionHand.MAIN_HAND);
                var released = world.getEntitiesOfClass(Mob.class, PLOT, m -> m.getType() == type).getFirst();
                dump.printf("released %s %s %s %s %s %s%n", name, vector(released.position()), released.getHealth(),
                    released.getName().getString(), released.isPersistenceRequired(), waterData(released));
                released.discard();
            }
            player.setPos(2.5, 80, 2.5);
            var swim = type.create(world, EntitySpawnReason.COMMAND);
            swim.setPos(8.5, 80, 8.5);
            swim.setDeltaMovement(0.15, 0.01, -0.1);
            swim.getRandom().setSeed(7);
            for (int t = 1; t <= 80; t++) {
                world.tickNonPassenger(swim);
                dump.printf("swim %s %d %s %s %d %s%n", name, t, vector(swim.position()), vector(swim.getDeltaMovement()), swim.getAirSupply(), waterData(swim));
            }
            var dry = type.create(world, EntitySpawnReason.COMMAND);
            dry.setPos(8.5, 89, 8.5);
            dry.setAirSupply(1);
            for (int t = 1; t <= 42 && dry.isAlive(); t++) {
                world.tickNonPassenger(dry);
                dump.printf("dry %s %d %d %s %s %s%n", name, t, dry.getAirSupply(), dry.getHealth(),
                    vector(dry.position()), vector(dry.getDeltaMovement()));
            }
            dump.flush();
        }
        aquaticLoot(world, player);
        for (String scenario : List.of("school", "idle", "approach")) school(world, player, scenario);
        for (boolean near : new boolean[]{false, true}) {
            player.setPos(6.5, near ? 80 : 100, 8.5);
            for (int seed = 0; seed < 64; seed++) {
                var tadpole = EntityTypes.TADPOLE.create(world, EntitySpawnReason.COMMAND);
                tadpole.setPos(8.5, 80, 8.5);
                tadpole.getRandom().setSeed(seed * 123L);
                for (int t = 0; t < 60; t++) world.tickNonPassenger(tadpole);
                dump.printf("tadpole %b %d %s%n", near, seed, vector(tadpole.position()));
            }
        }
        swimTrials(world, player);
        player.setPos(2.5, 80, 2.5);
        var hunter = EntityTypes.AXOLOTL.create(world, EntitySpawnReason.COMMAND);
        var prey = EntityTypes.COD.create(world, EntitySpawnReason.COMMAND);
        prey.setNoAi(true);
        hunter.setPos(8.5, 80, 8.5);
        prey.setPos(8.7, 80, 8.5);
        world.addFreshEntity(hunter);
        world.addFreshEntity(prey);
        for (int t = 1; t <= 100; t++) {
            hunter.setPos(8.5, 80, 8.5);
            prey.setPos(8.7, 80, 8.5);
            world.tickNonPassenger(hunter);
            if (prey.isAlive()) world.tickNonPassenger(prey);
            dump.printf("hunt %d %s %s%n", t, prey.getHealth(), saveMob(world, hunter).getCompoundOrEmpty("Brain"));
        }
        player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.WATER_BUCKET));
        hunter.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
        dump.println("hunting_bucket " + stackBytes(world, player.getMainHandItem()));
        hunter.discard();
        prey.discard();
        player.setPos(8.5, 80, 8.5);
        for (var type : List.of(EntityTypes.SQUID, EntityTypes.GLOW_SQUID, EntityTypes.AXOLOTL)) {
            for (int trial = 0; trial < (type == EntityTypes.AXOLOTL ? 64 : 1); trial++) {
                var mob = type.create(world, EntitySpawnReason.COMMAND);
                mob.setPos(8.5, 80, 8.5);
                world.tickNonPassenger(mob);
                mob.getRandom().setSeed(trial * 179);
                client.drain();
                mob.hurtServer(world, mob.damageSources().playerAttack(player), 5);
                dump.println("hit " + type + " " + trial + " " + waterData(mob) + " " + client.drain());
                for (int t = 1; t <= (type == EntityTypes.AXOLOTL ? 210 : 103); t++) {
                    mob.setPos(8.5, 80, 8.5);
                    world.tickNonPassenger(mob);
                    if (trial == 0 || t == 2 || mob.hasEffect(MobEffects.REGENERATION))
                        dump.printf("hurt %s %d %d %s %s %s%n", type, trial, t, mob.getHealth(), waterData(mob), effects(mob.getActiveEffects()));
                    if (trial != 0 && (t == 20 || !waterData(mob).contains("19=true"))) break;
                }
            }
        }
        for (int health : new int[]{6, 7, 14}) {
            for (int damage : new int[]{1, 2, 3, 4, 5, 6, 8, 10}) {
                if (damage >= health) continue;
                int played = 0;
                for (int seed = 0; seed < 512; seed++) {
                    var animal = EntityTypes.AXOLOTL.create(world, EntitySpawnReason.COMMAND);
                    animal.setPos(8.5, 80, 8.5);
                    world.tickNonPassenger(animal);
                    animal.setHealth(health);
                    animal.getRandom().setSeed(seed * 7919L);
                    animal.hurtServer(world, animal.damageSources().playerAttack(player), damage);
                    world.tickNonPassenger(animal);
                    if (waterData(animal).contains("19=true")) played++;
                }
                dump.printf("play %d %d %d%n", health, damage, played);
            }
        }
        var puff = EntityTypes.PUFFERFISH.create(world, EntitySpawnReason.COMMAND);
        for (int t = 1; t <= 175; t++) {
            if (t == 50) player.setPos(4.5, 80, 4.5);
            puff.setPos(8.5, 80, 8.5);
            world.tickNonPassenger(puff);
            client.drain();
            if (t < 50) puff.playerTouch(player);
            if (t == 2) dump.println("sting " + client.drain());
            dump.printf("puff %d %s %s %s %s%n", t, puff.getBbWidth(), waterData(puff), player.getHealth(), effects(player.getActiveEffects()));
        }
        puff.setNoAi(true);
        var data = saveMob(world, puff);
        data.putInt("PuffState", 2);
        puff.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), data));
        world.addFreshEntity(puff);
        for (double dy : new double[]{-1.3, -1.1, 0, 2.2, 2.4}) {
            player.removeAllEffects();
            for (int i = 0; i < 21; i++) {
                player.setPos(2.5, 80, 2.5);
                player.tick();
                player.doTick();
            }
            player.setPos(8.5, 80, 8.5);
            player.setDeltaMovement(Vec3.ZERO);
            puff.setPos(8.5, 80 + dy, 8.5);
            player.setHealth(20);
            client.drain();
            player.tick();
            player.doTick();
            dump.printf("contact %.1f %s %s%n", dy, player.getHealth(), client.drain());
        }
        puff.discard();
        recovery(world, player);
        server.getPlayerList().remove(player);
        netherBuckets(server.getLevel(Level.NETHER));
    }

    static CombatClient eventClient(ServerLevel world) {
        return new CombatClient() {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                    io.netty.channel.ChannelFutureListener listener, boolean flush) {
                if (packet instanceof net.minecraft.network.protocol.game.ClientboundGameEventPacket event) {
                    var buffer = new RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), world.registryAccess());
                    try {
                        event.STREAM_CODEC.encode(buffer, event);
                        events.add("game:" + io.netty.buffer.ByteBufUtil.hexDump(buffer));
                    } finally {
                        buffer.release();
                    }
                }
                super.send(packet, listener, flush);
            }
        };
    }

    static void guardians(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 0);
        var client = eventClient(world);
        var player = client.join(world, "Diver");
        player.setNoGravity(true);
        player.setPos(12.5, 80, 8.5);
        var source = server.createCommandSourceStack();
        server.getCommands().performPrefixedCommand(source, "fill 0 77 0 15 77 15 stone");
        server.getCommands().performPrefixedCommand(source, "fill 0 78 0 15 83 15 water");
        server.getCommands().performPrefixedCommand(source, "fill 0 88 0 15 88 15 stone");
        for (var type : List.of(EntityTypes.GUARDIAN, EntityTypes.ELDER_GUARDIAN)) {
            var name = BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
            server.setDifficulty(Difficulty.NORMAL, true);
            var mob = type.create(world, EntitySpawnReason.COMMAND);
            mob.setPos(4.5, 80, 8.5);
            mob.getRandom().setSeed(43);
            world.addFreshEntity(mob);
            dump.printf("type %s %s %s %s %s %s %s %s %b %d%n", name, mob.getBbWidth(), mob.getBbHeight(),
                mob.getEyeHeight(), mob.getMaxHealth(), mob.getAttributeValue(Attributes.MOVEMENT_SPEED),
                mob.getAttributeValue(Attributes.FOLLOW_RANGE), mob.getAttributeValue(Attributes.ATTACK_DAMAGE),
                mob.isPersistenceRequired(), type.clientTrackingRange());
            player.setHealth(20);
            for (int i = 0; i < 21; i++) { player.tick(); player.doTick(); }
            player.setPos(12.5, 80, 8.5);
            mob.setTarget(player);
            client.events.clear();
            int firedTick = -1;
            float lookYaw = 0, lookPitch = 0;
            for (int tick = 1; tick <= 110; tick++) {
                mob.tickCount = tick;
                mob.tick();
                var data = mob.getEntityData().getNonDefaultValues();
                boolean beam = data != null && data.stream().anyMatch(v -> v.id() == 17);
                boolean moving = data != null && data.stream().anyMatch(v -> v.id() == 16 && Boolean.TRUE.equals(v.value()));
                if (tick == 50) {
                    lookYaw = mob.getYHeadRot();
                    lookPitch = mob.getXRot();
                }
                if (firedTick < 0) {
                    dump.printf("beam %s %d %b %s %s%n", name, tick, beam, player.getHealth(), mob.position());
                    if (player.getHealth() < 20) firedTick = tick;
                } else if (tick <= firedTick + 5) {
                    dump.printf("beam_after %s %d %b %b %b%n", name, tick - firedTick, beam, moving, mob.getTarget() != null);
                }
            }
            dump.printf("beam_look %s %.1f %.1f%n", name, lookYaw, lookPitch);
            mob.discard();

            // Beam damage across difficulties, unarmoured and in full diamond armour.
            for (var difficulty : List.of(Difficulty.EASY, Difficulty.NORMAL, Difficulty.HARD)) {
                server.setDifficulty(difficulty, true);
                for (boolean armoured : new boolean[]{false, true}) {
                    player.setItemSlot(EquipmentSlot.HEAD, armoured ? new ItemStack(Items.DIAMOND_HELMET) : ItemStack.EMPTY);
                    player.setItemSlot(EquipmentSlot.CHEST, armoured ? new ItemStack(Items.DIAMOND_CHESTPLATE) : ItemStack.EMPTY);
                    player.setItemSlot(EquipmentSlot.LEGS, armoured ? new ItemStack(Items.DIAMOND_LEGGINGS) : ItemStack.EMPTY);
                    player.setItemSlot(EquipmentSlot.FEET, armoured ? new ItemStack(Items.DIAMOND_BOOTS) : ItemStack.EMPTY);
                    var shooter = type.create(world, EntitySpawnReason.COMMAND);
                    shooter.setPos(4.5, 80, 8.5);
                    shooter.getRandom().setSeed(43);
                    world.addFreshEntity(shooter);
                    player.setPos(12.5, 80, 8.5);
                    player.setHealth(20);
                    for (int i = 0; i < 21; i++) { player.tick(); player.doTick(); }
                    shooter.setTarget(player);
                    for (int tick = 1; tick <= 110; tick++) {
                        shooter.tickCount = tick;
                        shooter.tick();
                        if (player.getHealth() < 20) break;
                    }
                    dump.printf("beam_diff %s %s %b %s%n", name, difficulty, armoured, 20.0f - player.getHealth());
                    shooter.discard();
                }
            }
            for (var slot : List.of(EquipmentSlot.HEAD, EquipmentSlot.CHEST, EquipmentSlot.LEGS, EquipmentSlot.FEET)) {
                player.setItemSlot(slot, ItemStack.EMPTY);
            }
            server.setDifficulty(Difficulty.NORMAL, true);

            // Check whether a guardian or elder acquires a player within 3 blocks. It is put
            // back after each tick, since a stroll would take it out of that range.
            {
                var closeMob = type.create(world, EntitySpawnReason.COMMAND);
                closeMob.setPos(4.5, 80, 8.5);
                closeMob.getRandom().setSeed(43);
                world.addFreshEntity(closeMob);
                player.setPos(6.5, 80, 8.5);
                boolean acquired = false;
                for (int tick = 1; tick <= 40; tick++) {
                    closeMob.tickCount = tick;
                    closeMob.tick();
                    if (closeMob.getTarget() == player) {
                        acquired = true;
                        break;
                    }
                    closeMob.setPos(4.5, 80, 8.5);
                }
                dump.printf("acquire_close %s %b%n", name, acquired);
                closeMob.discard();
                player.setPos(12.5, 80, 8.5);
            }

            // Two-player check: skips the player within 3 blocks and acquires the farther one.
            {
                var farClient = eventClient(world);
                var farPlayer = farClient.join(world, "FarDiver");
                farPlayer.setNoGravity(true);
                farPlayer.setPos(12.5, 80, 8.5);
                player.setPos(6.5, 80, 8.5);
                var twoMob = type.create(world, EntitySpawnReason.COMMAND);
                twoMob.setPos(4.5, 80, 8.5);
                twoMob.getRandom().setSeed(43);
                world.addFreshEntity(twoMob);
                String picked = "none";
                for (int tick = 1; tick <= 40; tick++) {
                    twoMob.tickCount = tick;
                    twoMob.tick();
                    if (twoMob.getTarget() != null) {
                        picked = twoMob.getTarget() == farPlayer ? "far" : "near";
                        break;
                    }
                    twoMob.setPos(4.5, 80, 8.5);
                }
                dump.printf("acquire_two %s %s%n", name, picked);
                twoMob.discard();
                server.getPlayerList().remove(farPlayer);
                player.setPos(12.5, 80, 8.5);
            }

            // Line-of-sight break and close-range abort checks.
            for (boolean close : new boolean[]{false, true}) {
                var shooter = type.create(world, EntitySpawnReason.COMMAND);
                shooter.setPos(4.5, 80, 8.5);
                world.addFreshEntity(shooter);
                player.setPos(12.5, 80, 8.5);
                shooter.setTarget(player);
                for (int tick = 1; tick <= 25; tick++) {
                    shooter.tickCount = tick;
                    shooter.tick();
                }
                // A stroll can carry it off before it takes aim.
                shooter.setPos(4.5, 80, 8.5);
                if (close) {
                    player.setPos(6.5, 80, 8.5);
                } else {
                    server.getCommands().performPrefixedCommand(source, "fill 8 78 7 8 83 10 stone");
                }
                for (int tick = 26; tick <= 27; tick++) {
                    shooter.tickCount = tick;
                    shooter.tick();
                    var data = shooter.getEntityData().getNonDefaultValues();
                    boolean beam = data != null && data.stream().anyMatch(v -> v.id() == 17);
                    dump.printf("beam_abort %s %s %d %b %b %d%n", name, close ? "close" : "los", tick - 25, beam, shooter.getTarget() != null, shooter.getId() % 2);
                }
                if (!close) {
                    server.getCommands().performPrefixedCommand(source, "fill 8 78 7 8 83 10 water");
                }
                shooter.discard();
            }
            player.setPos(12.5, 80, 8.5);

            // Spikes across difficulties, moving vs stationary, projectile and lethal blow.
            for (var difficulty : List.of(Difficulty.EASY, Difficulty.NORMAL, Difficulty.HARD)) {
                server.setDifficulty(difficulty, true);
                for (int i = 0; i < 21; i++) { player.tick(); player.doTick(); }
                player.setHealth(20);
                var spiker = type.create(world, EntitySpawnReason.COMMAND);
                spiker.setPos(4.5, 80, 8.5);
                world.addFreshEntity(spiker);
                spiker.hurtServer(world, world.damageSources().playerAttack(player), 1);
                dump.printf("spikes_diff %s %s %s%n", name, difficulty, 20.0f - player.getHealth());
                spiker.discard();
            }
            server.setDifficulty(Difficulty.NORMAL, true);
            for (int i = 0; i < 21; i++) { player.tick(); player.doTick(); }
            player.setHealth(20);
            var spiker = type.create(world, EntitySpawnReason.COMMAND);
            spiker.setPos(4.5, 80, 8.5);
            world.addFreshEntity(spiker);
            spiker.hurtServer(world, world.damageSources().playerAttack(player), 1);
            dump.printf("spikes %s %s%n", name, 20.0f - player.getHealth());
            spiker.discard();
            // Arrow hit should not trigger spikes.
            for (int i = 0; i < 21; i++) { player.tick(); player.doTick(); }
            player.setHealth(20);
            var arrowTarget = type.create(world, EntitySpawnReason.COMMAND);
            arrowTarget.setPos(4.5, 80, 8.5);
            world.addFreshEntity(arrowTarget);
            var arrow = new net.minecraft.world.entity.projectile.arrow.Arrow(world, player, new ItemStack(Items.ARROW), null);
            arrowTarget.hurtServer(world, world.damageSources().arrow(arrow, player), 1);
            dump.printf("spikes_arrow %s %s%n", name, 20.0f - player.getHealth());
            arrow.discard();
            arrowTarget.discard();
            // Moving guardian hit should not trigger spikes.
            var swimmer = type.create(world, EntitySpawnReason.COMMAND);
            swimmer.setPos(4.5, 80, 8.5);
            swimmer.setTarget(null);
            world.addFreshEntity(swimmer);
            boolean sawMoving = false;
            float movingSpikes = -1;
            for (int t = 1; t <= 200; t++) {
                swimmer.tickCount = t;
                swimmer.tick();
                var data = swimmer.getEntityData().getNonDefaultValues();
                boolean moving = data != null && data.stream().anyMatch(v -> v.id() == 16 && Boolean.TRUE.equals(v.value()));
                if (moving) {
                    sawMoving = true;
                    for (int i = 0; i < 21; i++) { player.tick(); player.doTick(); }
                    player.setHealth(20);
                    swimmer.hurtServer(world, world.damageSources().playerAttack(player), 1);
                    movingSpikes = 20.0f - player.getHealth();
                    break;
                }
            }
            dump.printf("spikes_moving %s %b %s%n", name, sawMoving, movingSpikes);
            swimmer.discard();

            // Elder curse cases: normal, silent, range, existing effect thresholds, game modes.
            var curser = type.create(world, EntitySpawnReason.COMMAND);
            curser.setPos(4.5, 80, 8.5);
            world.addFreshEntity(curser);
            client.events.clear();
            player.removeAllEffects();
            curser.tickCount = 1200 - curser.getId() % 1200;
            curser.tick();
            var fatigue = player.getEffect(net.minecraft.world.effect.MobEffects.MINING_FATIGUE);
            if (fatigue != null) dump.printf("curse %s %d %d %s%n", name, fatigue.getDuration(),
                fatigue.getAmplifier(), client.events.stream().filter(e -> e.startsWith("game:")).toList());
            if (type == EntityTypes.ELDER_GUARDIAN) {
                for (String kind : List.of("silent", "near_49", "far_51", "existing_1199", "existing_1200", "existing_amp1", "creative", "adventure")) {
                    client.events.clear();
                    player.removeAllEffects();
                    player.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);
                    curser.setSilent(false);
                    curser.setPos(4.5, 80, 8.5);
                    player.setPos(12.5, 80, 8.5);
                    if (kind.equals("silent")) curser.setSilent(true);
                    if (kind.equals("near_49")) player.setPos(53.5, 80, 8.5);
                    if (kind.equals("far_51")) player.setPos(55.5, 80, 8.5);
                    if (kind.equals("existing_1199")) player.addEffect(new net.minecraft.world.effect.MobEffectInstance(net.minecraft.world.effect.MobEffects.MINING_FATIGUE, 1199, 2));
                    if (kind.equals("existing_1200")) player.addEffect(new net.minecraft.world.effect.MobEffectInstance(net.minecraft.world.effect.MobEffects.MINING_FATIGUE, 1200, 2));
                    if (kind.equals("existing_amp1")) player.addEffect(new net.minecraft.world.effect.MobEffectInstance(net.minecraft.world.effect.MobEffects.MINING_FATIGUE, 5000, 1));
                    if (kind.equals("creative")) player.setGameMode(net.minecraft.world.level.GameType.CREATIVE);
                    if (kind.equals("adventure")) player.setGameMode(net.minecraft.world.level.GameType.ADVENTURE);
                    curser.tickCount = 2400 - curser.getId() % 1200;
                    curser.tick();
                    var ef = player.getEffect(net.minecraft.world.effect.MobEffects.MINING_FATIGUE);
                    dump.printf("curse_case %s %d %d %s%n", kind, ef == null ? -1 : ef.getDuration(),
                        ef == null ? -1 : ef.getAmplifier(), client.events.stream().filter(e -> e.startsWith("game:")).toList());
                }
                player.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);
                curser.setSilent(false);
                player.setPos(12.5, 80, 8.5);
                player.removeAllEffects();
            }
            curser.discard();

            // Land flopping and air supply on a fresh mob.
            var lander = type.create(world, EntitySpawnReason.COMMAND);
            lander.setPos(4.5, 89, 8.5);
            lander.getRandom().setSeed(43);
            lander.setDeltaMovement(net.minecraft.world.phys.Vec3.ZERO);
            lander.setOnGround(true);
            world.addFreshEntity(lander);
            for (int tick = 0; tick < 12; tick++) {
                lander.tickCount++;
                lander.tick();
                var data = lander.getEntityData().getNonDefaultValues();
                boolean moving = data != null && data.stream().anyMatch(v -> v.id() == 16 && Boolean.TRUE.equals(v.value()));
                dump.printf("land %s %d %s %s %d %b%n", name, tick, lander.getY(), lander.getDeltaMovement().y, lander.getAirSupply(), moving);
            }
            lander.discard();

            // Lethal hit on a stationary guardian in water: check spikes, drops and XP.
            var doomed = type.create(world, EntitySpawnReason.COMMAND);
            doomed.setPos(4.5, 80, 8.5);
            world.addFreshEntity(doomed);
            for (int i = 0; i < 21; i++) { player.tick(); player.doTick(); }
            player.setHealth(20);
            doomed.hurtServer(world, world.damageSources().playerAttack(player), 1000);
            dump.printf("spikes_lethal %s %s%n", name, 20.0f - player.getHealth());
            for (int t = 0; t < 22; t++) { doomed.tickCount++; doomed.tick(); }
            for (var drop : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, doomed.getBoundingBox().inflate(5))) {
                dump.printf("drop %s %s%n", name, drop.getItem());
                drop.discard();
            }
            int xp = 0;
            for (var orb : world.getEntitiesOfClass(net.minecraft.world.entity.ExperienceOrb.class, doomed.getBoundingBox().inflate(5))) {
                xp += orb.getValue();
                orb.discard();
            }
            dump.printf("xp %s %d%n", name, xp);
            doomed.discard();

            // Peaceful despawn check.
            var peacefulMob = type.create(world, EntitySpawnReason.COMMAND);
            peacefulMob.setPos(4.5, 80, 8.5);
            world.addFreshEntity(peacefulMob);
            server.setDifficulty(Difficulty.PEACEFUL, true);
            peacefulMob.checkDespawn();
            dump.printf("peaceful_removed %s %b%n", name, peacefulMob.isRemoved());
            peacefulMob.discard();
            server.setDifficulty(Difficulty.NORMAL, true);
        }
        server.getPlayerList().remove(player);
    }

    static boolean flag16(net.minecraft.world.entity.Mob mob) {
        var data = mob.getEntityData().getNonDefaultValues();
        return data != null && data.stream().anyMatch(v -> v.id() == 16 && Boolean.TRUE.equals(v.value()));
    }

    static int beamId(net.minecraft.world.entity.Mob mob) {
        var data = mob.getEntityData().getNonDefaultValues();
        if (data == null) return 0;
        return data.stream().filter(v -> v.id() == 17).map(v -> (Integer) v.value()).findFirst().orElse(0);
    }

    static net.minecraft.world.entity.Mob reviewMob(ServerLevel world, net.minecraft.world.entity.EntityType<? extends net.minecraft.world.entity.Mob> type, double x, double y, double z, long seed) {
        var mob = type.create(world, EntitySpawnReason.COMMAND);
        mob.setPos(x, y, z);
        mob.getRandom().setSeed(seed);
        world.addFreshEntity(mob);
        return mob;
    }

    static void rest(ServerPlayer player) {
        for (int i = 0; i < 21; i++) { player.tick(); player.doTick(); }
        player.setHealth(20);
    }

    static void guardianBoxed(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 0);
        var client = eventClient(world);
        var player = client.join(world, "Diver");
        player.setNoGravity(true);
        player.setGameMode(net.minecraft.world.level.GameType.CREATIVE);
        player.setPos(8.5, 95, 8.5);
        server.setDifficulty(Difficulty.NORMAL, true);
        var source = server.createCommandSourceStack().withSuppressedOutput();
        java.util.function.Consumer<String> run = c -> server.getCommands().performPrefixedCommand(source, c);
        run.accept("fill 0 77 0 15 77 15 stone");
        run.accept("fill 0 88 0 15 88 15 stone");
        for (var type : List.<net.minecraft.world.entity.EntityType<? extends net.minecraft.world.entity.Mob>>of(EntityTypes.GUARDIAN, EntityTypes.ELDER_GUARDIAN)) {
            String kind = type == EntityTypes.GUARDIAN ? "guardian" : "elder_guardian";
            for (int wait : new int[]{6, 40, 200}) {
                for (boolean hit : new boolean[]{true, false}) {
                    for (long seed = 0; seed < 100; seed++) {
                        run.accept("fill 0 78 0 15 83 15 stone");
                        run.accept("setblock 8 80 8 water");
                        var mob = reviewMob(world, type, 8.5, 80, 8.5, seed);
                        int t = 1;
                        boolean early = false;
                        for (; t <= 4 + wait; t++) {
                            mob.tickCount = t;
                            if (t == 4 && hit) mob.hurtServer(world, world.damageSources().playerAttack(player), 1);
                            mob.tick();
                            if (flag16(mob)) early = true;
                        }
                        run.accept("fill 0 78 0 15 83 15 water");
                        int first = -1;
                        for (int k = 0; k < 20; k++, t++) {
                            mob.tickCount = t;
                            mob.tick();
                            if (first < 0 && flag16(mob)) first = k;
                        }
                        dump.printf("boxed %s %d %b %d %d %b %d%n", kind, wait, hit, seed, mob.getId() % 2, early, first);
                        mob.discard();
                    }
                    dump.flush();
                }
            }
        }
        server.getPlayerList().remove(player);
    }

    static void guardianReview(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 0);
        var client = eventClient(world);
        var player = client.join(world, "Diver");
        player.setNoGravity(true);
        player.setPos(12.5, 80, 8.5);
        var source = server.createCommandSourceStack();
        server.getCommands().performPrefixedCommand(source, "fill 0 77 0 15 77 15 stone");
        server.getCommands().performPrefixedCommand(source, "fill 0 78 0 15 83 15 water");
        server.getCommands().performPrefixedCommand(source, "fill 0 88 0 15 88 15 stone");
        server.setDifficulty(Difficulty.NORMAL, true);
        var G = EntityTypes.GUARDIAN;

        // 1. Swimming after a hit, against no hit, on 200 seeds per kind. The player is creative so nothing targets it.
        player.setGameMode(net.minecraft.world.level.GameType.CREATIVE);
        for (var type : List.of(G, EntityTypes.ELDER_GUARDIAN)) {
            String kind = type == G ? "guardian" : "elder_guardian";
            for (boolean hit : new boolean[]{false, true}) {
                for (long seed = 0; seed < 200; seed++) {
                    var mob = reviewMob(world, type, 4.5, 80, 8.5, seed);
                    int first = -1;
                    for (int t = 1; t <= 60; t++) {
                        mob.tickCount = t;
                        if (t == 4 && hit) mob.hurtServer(world, world.damageSources().playerAttack(player), 1);
                        mob.tick();
                        if (t >= 4 && first < 0 && flag16(mob)) first = t - 4;
                    }
                    dump.printf("rv stroll %s %b %d %d %d%n", kind, hit, seed, mob.getId() % 2, first);
                    mob.discard();
                }
            }
        }
        player.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);

        // 2. Two guardians on one player, together and five ticks apart.
        for (int lag : new int[]{0, 5}) {
            rest(player);
            player.setPos(12.5, 80, 8.5);
            var a = reviewMob(world, G, 4.5, 80, 7.5, 43);
            var b = reviewMob(world, G, 4.5, 80, 9.5, 44);
            a.setTarget(player);
            for (int t = 1; t <= 110; t++) {
                if (t == 1 + lag) b.setTarget(player);
                a.tickCount = t; a.tick();
                b.tickCount = t; b.tick();
                if (t >= 85) dump.printf("rv multi %d %d %s%n", lag, t, player.getHealth());
            }
            a.discard(); b.discard();
        }

        // 3. A strafing target, then a target that leaves follow range mid-charge.
        rest(player);
        {
            var mob = reviewMob(world, G, 4.5, 80, 8.5, 43);
            player.setPos(12.5, 80, 8.5);
            mob.setTarget(player);
            for (int t = 1; t <= 100; t++) {
                player.setPos(12.5, 80, 8.5 + 3 * Math.sin(t * 0.3));
                mob.tickCount = t; mob.tick();
                dump.printf("rv strafe %d %b %b %s%n", t, beamId(mob) != 0, mob.getTarget() != null, player.getHealth());
            }
            mob.discard();
        }
        rest(player);
        {
            var mob = reviewMob(world, G, 4.5, 80, 8.5, 43);
            player.setPos(12.5, 80, 8.5);
            mob.setTarget(player);
            for (int t = 1; t <= 40; t++) {
                if (t == 30) player.setPos(24.5, 80, 8.5);
                mob.tickCount = t; mob.tick();
                if (t >= 28) dump.printf("rv away %d %b %b %s%n", t, beamId(mob) != 0, mob.getTarget() != null, player.getHealth());
            }
            mob.discard();
            player.setPos(12.5, 80, 8.5);
        }

        // 4. A squid target held still with NoAI.
        player.setGameMode(net.minecraft.world.level.GameType.CREATIVE);
        {
            var squid = reviewMob(world, EntityTypes.SQUID, 12.5, 80, 8.5, 1);
            squid.setNoAi(true);
            var mob = reviewMob(world, G, 4.5, 80, 8.5, 43);
            mob.setTarget(squid);
            for (int t = 1; t <= 100; t++) {
                mob.tickCount = t; mob.tick();
                dump.printf("rv squid %d %b %b %s%n", t, beamId(mob) == squid.getId(), mob.getTarget() == squid, squid.getHealth());
            }
            mob.discard(); squid.discard();
        }
        player.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);

        // How long the beam outlasts its hit, over many seeds. A new draw can find the same target again.
        for (String kind : List.of("strafe", "squid")) {
            boolean strafe = kind.equals("strafe");
            player.setGameMode(strafe ? net.minecraft.world.level.GameType.SURVIVAL : net.minecraft.world.level.GameType.CREATIVE);
            for (long seed = 0; seed < 30000; seed++) {
                player.setHealth(20);
                player.damageCooldownTime = 0;
                net.minecraft.world.entity.LivingEntity target = player;
                if (!strafe) {
                    var squid = reviewMob(world, EntityTypes.SQUID, 12.5, 80, 8.5, 1);
                    squid.setNoAi(true);
                    target = squid;
                }
                var mob = reviewMob(world, G, 4.5, 80, 8.5, seed);
                mob.setTarget(target);
                int linger = 0;
                for (int t = 1; t <= 140; t++) {
                    if (strafe) player.setPos(12.5, 80, 8.5 + 3 * Math.sin(t * 0.3));
                    mob.tickCount = t; mob.tick();
                    if (t <= 90) continue;
                    int beam = beamId(mob);
                    if (beam == 0) break;
                    // A switch to something else counts as never clearing.
                    linger = beam == target.getId() ? linger + 1 : 50;
                }
                dump.printf("rv linger %s %d %d %d%n", kind, seed, mob.getId() % 2, linger);
                mob.discard();
                if (!strafe) target.discard();
            }
        }
        player.setPos(12.5, 80, 8.5);
        player.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);

        // 5. Elder curse against stronger fatigue and spectators.
        var fatigueEffect = net.minecraft.world.effect.MobEffects.MINING_FATIGUE;
        for (String kind : List.of("amp3_100", "amp3_5000", "amp2_inf", "spectator")) {
            var elder = reviewMob(world, EntityTypes.ELDER_GUARDIAN, 4.5, 80, 8.5, 43);
            client.events.clear();
            player.removeAllEffects();
            player.setPos(12.5, 80, 8.5);
            switch (kind) {
                case "amp3_100" -> player.addEffect(new net.minecraft.world.effect.MobEffectInstance(fatigueEffect, 100, 3));
                case "amp3_5000" -> player.addEffect(new net.minecraft.world.effect.MobEffectInstance(fatigueEffect, 5000, 3));
                case "amp2_inf" -> player.addEffect(new net.minecraft.world.effect.MobEffectInstance(fatigueEffect, -1, 2));
                case "spectator" -> player.setGameMode(net.minecraft.world.level.GameType.SPECTATOR);
            }
            client.events.clear();
            elder.tickCount = 2400 - elder.getId() % 1200;
            elder.tick();
            var ef = player.getEffect(fatigueEffect);
            dump.printf("rv curse %s %d %d %s%n", kind, ef == null ? -9 : ef.getDuration(), ef == null ? -9 : ef.getAmplifier(),
                client.events.stream().filter(e -> e.startsWith("game:0a")).toList());
            player.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);
            player.removeAllEffects();
            elder.discard();
        }

        // 6. Thorns X armour against the beam and against the spikes.
        var enchantments = world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT);
        var chest = new ItemStack(Items.DIAMOND_CHESTPLATE);
        chest.enchant(enchantments.getOrThrow(Enchantments.THORNS), 10);
        player.setItemSlot(EquipmentSlot.CHEST, chest);
        rest(player);
        {
            var mob = reviewMob(world, G, 4.5, 80, 8.5, 43);
            player.setPos(12.5, 80, 8.5);
            mob.setTarget(player);
            for (int t = 1; t <= 100; t++) {
                mob.tickCount = t; mob.tick();
                if (player.getHealth() < 20) break;
            }
            dump.printf("rv thorns_beam %b %s%n", mob.getHealth() < 30, 20 - player.getHealth());
            mob.discard();
        }
        rest(player);
        {
            var mob = reviewMob(world, G, 4.5, 80, 8.5, 43);
            mob.hurtServer(world, world.damageSources().playerAttack(player), 1);
            dump.printf("rv thorns_spikes %b %s%n", mob.getHealth() < 29, 20 - player.getHealth());
            mob.discard();
        }
        player.setItemSlot(EquipmentSlot.CHEST, ItemStack.EMPTY);

        // 7. Flopping on land in rain.
        world.setRainLevel(1);
        {
            var lander = reviewMob(world, G, 4.5, 89, 8.5, 43);
            lander.setDeltaMovement(Vec3.ZERO);
            lander.setOnGround(true);
            dump.printf("rv rain_at %b%n", world.isRainingAt(lander.blockPosition()));
            for (int tick = 0; tick < 12; tick++) {
                lander.tickCount++;
                lander.tick();
                dump.printf("rv rain %d %s %s %d %b%n", tick, lander.getY(), lander.getDeltaMovement().y, lander.getAirSupply(), flag16(lander));
            }
            lander.discard();
        }
        world.setRainLevel(0);

        // 8. Two hits on a stationary guardian ten ticks apart: spikes on both?
        for (int gap : new int[]{3, 12}) {
            rest(player);
            var mob = reviewMob(world, G, 4.5, 80, 8.5, 43);
            player.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);
            mob.hurtServer(world, world.damageSources().playerAttack(player), 1);
            float first = 20 - player.getHealth();
            for (int t = 0; t < gap; t++) { mob.tickCount++; mob.tick(); player.tick(); player.doTick(); }
            boolean moving = flag16(mob);
            float before = player.getHealth();
            mob.hurtServer(world, world.damageSources().playerAttack(player), 1);
            dump.printf("rv rehit %d %s %b %s %s%n", gap, first, moving, before - player.getHealth(), mob.getHealth());
            mob.discard();
        }
        server.getPlayerList().remove(player);

        // 9. Sky through water with more blocks in the column.
        var oceanView = (ServerLevelAccessor) Proxy.newProxyInstance(ServerLevelAccessor.class.getClassLoader(),
            new Class<?>[] {ServerLevelAccessor.class}, (self, method, values) -> {
                if (method.getName().equals("getSeaLevel")) return 63;
                return method.isDefault()
                    ? java.lang.reflect.InvocationHandler.invokeDefault(self, method, values)
                    : method.invoke(world, values);
            });
        var cases = new java.util.LinkedHashMap<String, net.minecraft.world.level.block.state.BlockState>();
        cases.put("bubble_55", Blocks.BUBBLE_COLUMN.defaultBlockState());
        cases.put("seagrass_55", Blocks.SEAGRASS.defaultBlockState());
        cases.put("kelp_top_55", Blocks.KELP.defaultBlockState());
        cases.put("pickle_55", Blocks.SEA_PICKLE.defaultBlockState());
        cases.put("packed_ice_62", Blocks.PACKED_ICE.defaultBlockState());
        cases.put("blue_ice_62", Blocks.BLUE_ICE.defaultBlockState());
        cases.put("frosted_ice_62", Blocks.FROSTED_ICE.defaultBlockState());
        cases.put("leaves_55", Blocks.OAK_LEAVES.defaultBlockState().setValue(net.minecraft.world.level.block.state.properties.BlockStateProperties.WATERLOGGED, true));
        cases.put("prismarine_55", Blocks.PRISMARINE.defaultBlockState());
        cases.put("glass_pane_55", Blocks.GLASS_PANE.defaultBlockState());
        for (var entry : cases.entrySet()) {
            for (int y = 48; y <= 90; y++) world.setBlock(new BlockPos(8, y, 8), Blocks.AIR.defaultBlockState(), 2);
            for (int y = 49; y <= 62; y++) world.setBlock(new BlockPos(8, y, 8), Blocks.WATER.defaultBlockState(), 2);
            int y = Integer.parseInt(entry.getKey().substring(entry.getKey().length() - 2));
            world.setBlock(new BlockPos(8, y, 8), entry.getValue(), 2 | 16);
            awaitRoofLight(world);
            var actual = world.getBlockState(new BlockPos(8, y, 8));
            dump.printf("rv sky %s %b %s%n", entry.getKey(), oceanView.canSeeSkyFromBelowWater(new BlockPos(8, 50, 8)), actual);
        }
    }

    static void guardianSpawns(ServerLevel world) throws Exception {
        var type = EntityTypes.GUARDIAN;
        var category = type.getCategory();
        dump.printf("cap %s %d %d%n", category, category.getMaxInstancesPerChunk(),
            type.create(world, EntitySpawnReason.NATURAL).getMaxSpawnClusterSize());
        var point = new BlockPos(8, 50, 8);
        for (var difficulty : Difficulty.values()) {
            for (boolean sky : new boolean[]{false, true}) {
                for (String column : List.of("www", "wwa", "wws", "sww", "waw", "wpw", "pww", "wpp")) {
                    var level = (ServerLevelAccessor) Proxy.newProxyInstance(ServerLevelAccessor.class.getClassLoader(),
                        new Class<?>[] {ServerLevelAccessor.class}, (self, method, values) -> {
                            return switch (method.getName()) {
                                case "getBlockState", "getFluidState" -> {
                                    int i = ((BlockPos)values[0]).getY() - point.getY() + 1;
                                    var block = switch (i < 0 || i > 2 ? 'a' : column.charAt(i)) {
                                        case 'w' -> Blocks.WATER;
                                        case 's' -> Blocks.STONE;
                                        case 'p' -> Blocks.SEAGRASS;
                                        default -> Blocks.AIR;
                                    };
                                    var state = block.defaultBlockState();
                                    yield method.getName().equals("getBlockState") ? state : state.getFluidState();
                                }
                                case "getDifficulty" -> difficulty;
                                case "canSeeSky", "canSeeSkyFromBelowWater" -> sky;
                                default -> method.isDefault()
                                    ? java.lang.reflect.InvocationHandler.invokeDefault(self, method, values)
                                    : method.invoke(world, values);
                            };
                        });
                    int count = 0;
                    if (SpawnPlacements.isSpawnPositionOk(type, level, point)) {
                        for (int seed = 0; seed < 512; seed++)
                            if (SpawnPlacements.checkSpawnRules(type, level, EntitySpawnReason.NATURAL, point,
                                    new LegacyRandomSource(seed * 7919L))) count++;
                    }
                    dump.printf("placement %s %b %s %d%n", difficulty, sky, column, count);
                }
            }
        }
        // Real-world sky-from-below-water cases (with normal overworld sea level 63).
        forceArea(world, 0);
        var oceanView = (ServerLevelAccessor) Proxy.newProxyInstance(ServerLevelAccessor.class.getClassLoader(),
            new Class<?>[] {ServerLevelAccessor.class}, (self, method, values) -> {
                if (method.getName().equals("getSeaLevel")) return 63;
                return method.isDefault()
                    ? java.lang.reflect.InvocationHandler.invokeDefault(self, method, values)
                    : method.invoke(world, values);
            });
        for (String scenario : List.of(
            "open_50", "stone_55", "stone_62", "stone_63", "stone_70",
            "glass_55", "ice_62", "kelp_55", "wslab_55", "above_sea_open", "above_sea_stone"
        )) {
            for (int y = 48; y <= 80; y++) world.setBlockAndUpdate(new BlockPos(8, y, 8), Blocks.AIR.defaultBlockState());
            BlockPos sample;
            if (scenario.startsWith("above_sea")) {
                sample = new BlockPos(8, 70, 8);
                for (int y = 69; y <= 71; y++) world.setBlockAndUpdate(new BlockPos(8, y, 8), Blocks.WATER.defaultBlockState());
                if (scenario.equals("above_sea_stone")) world.setBlockAndUpdate(new BlockPos(8, 75, 8), Blocks.STONE.defaultBlockState());
            } else {
                sample = new BlockPos(8, 50, 8);
                for (int y = 49; y <= 62; y++) world.setBlockAndUpdate(new BlockPos(8, y, 8), Blocks.WATER.defaultBlockState());
                switch (scenario) {
                    case "stone_55" -> world.setBlockAndUpdate(new BlockPos(8, 55, 8), Blocks.STONE.defaultBlockState());
                    case "stone_62" -> world.setBlockAndUpdate(new BlockPos(8, 62, 8), Blocks.STONE.defaultBlockState());
                    case "stone_63" -> world.setBlockAndUpdate(new BlockPos(8, 63, 8), Blocks.STONE.defaultBlockState());
                    case "stone_70" -> world.setBlockAndUpdate(new BlockPos(8, 70, 8), Blocks.STONE.defaultBlockState());
                    case "glass_55" -> world.setBlockAndUpdate(new BlockPos(8, 55, 8), Blocks.GLASS.defaultBlockState());
                    case "ice_62" -> world.setBlockAndUpdate(new BlockPos(8, 62, 8), Blocks.ICE.defaultBlockState());
                    case "kelp_55" -> world.setBlockAndUpdate(new BlockPos(8, 55, 8), Blocks.KELP_PLANT.defaultBlockState());
                    case "wslab_55" -> world.setBlockAndUpdate(new BlockPos(8, 55, 8), Blocks.OAK_SLAB.defaultBlockState()
                        .setValue(net.minecraft.world.level.block.state.properties.BlockStateProperties.WATERLOGGED, true));
                }
            }
            awaitRoofLight(world);
            dump.printf("sky_water %s %b%n", scenario, oceanView.canSeeSkyFromBelowWater(sample));
        }
    }

    static void waterSpawns(ServerLevel world) {
        var attribute = net.minecraft.world.attribute.EnvironmentAttributes.NATURAL_MOB_SPAWNS;
        var biomes = world.registryAccess().lookupOrThrow(Registries.BIOME);
        for (var biome : biomes.listElements().toList()) {
            var settings = biome.value().getAttributes().get(attribute);
            if (settings == null) continue;
            var lists = settings.applyModifier(net.minecraft.world.level.biome.MobSpawnSettings.EMPTY);
            for (var category : List.of(MobCategory.AXOLOTLS, MobCategory.UNDERGROUND_WATER_CREATURE,
                    MobCategory.WATER_CREATURE, MobCategory.WATER_AMBIENT)) {
                for (var row : lists.getMobsToSpawn(category).unwrap()) {
                    var spawn = row.value();
                    dump.printf("pack %s %s %s %d %d %d%n", biome.getRegisteredName(), category,
                        BuiltInRegistries.ENTITY_TYPE.getKey(spawn.type()), row.weight(),
                        spawn.count().minInclusive(), spawn.count().maxInclusive());
                }
            }
        }
        for (var type : waterTypes()) {
            var cat = type.getCategory();
            var name = BuiltInRegistries.ENTITY_TYPE.getKey(type);
            dump.printf("type %s %s %d %d %d%n", name, cat, cat.getMaxInstancesPerChunk(),
                cat.getDespawnDistance(), type.create(world, EntitySpawnReason.NATURAL).getMaxSpawnClusterSize());
        }
        for (String biome : List.of("ocean", "lush_caves")) {
            var key = ResourceKey.create(Registries.BIOME, Identifier.parse(biome));
            var holder = biomes.getOrThrow(key);
            for (int y : new int[] {-40, 29, 30, 31, 32, 33, 34, 36, 37, 38, 39, 40, 44, 48, 49, 50, 51, 52, 53, 61, 62, 63, 64, 65, 100}) {
                var point = new BlockPos(8, y, 8);
                for (int light : new int[] {0, 1, 7, 15}) {
                    // Four blocks from two below the spawn to one above.
                    for (var column : List.of("cwww", "csww", "swww", "wwww", "cwwa", "cwws", "cwaa", "cwpw", "ccww", "scww", "cpww", "scwa", "cwwp")) {
                        var level = (ServerLevelAccessor) Proxy.newProxyInstance(ServerLevelAccessor.class.getClassLoader(),
                            new Class<?>[] {ServerLevelAccessor.class}, (self, method, values) -> {
                                return switch (method.getName()) {
                                    case "getBlockState", "getFluidState" -> {
                                        int i = ((BlockPos)values[0]).getY() - y + 2;
                                        var block = switch (i < 0 || i > 3 ? 'a' : column.charAt(i)) {
                                            case 'w' -> Blocks.WATER;
                                            case 's' -> Blocks.STONE;
                                            case 'c' -> Blocks.CLAY;
                                            case 'p' -> Blocks.SEAGRASS;
                                            default -> Blocks.AIR;
                                        };
                                        var state = block.defaultBlockState();
                                        yield method.getName().equals("getBlockState") ? state : state.getFluidState();
                                    }
                                    case "getBiome" -> holder;
                                    case "getSeaLevel" -> 63;
                                    case "getRawBrightness", "getLightEmission" -> light;
                                    case "canSeeSky" -> false;
                                    case "getBrightness", "getMaxLocalRawBrightness", "getEffectiveSkyBrightness" -> light;
                                    default -> method.isDefault()
                                        ? java.lang.reflect.InvocationHandler.invokeDefault(self, method, values)
                                        : method.invoke(world, values);
                                };
                            });
                        for (var type : waterTypes()) {
                            if (type == EntityTypes.TADPOLE) continue;
                            if (biome.equals("lush_caves") && type != EntityTypes.TROPICAL_FISH) continue;
                            int count = 0;
                            if (SpawnPlacements.isSpawnPositionOk(type, level, point)) {
                                for (int seed = 0; seed < 128; seed++)
                                    if (SpawnPlacements.checkSpawnRules(type, level, EntitySpawnReason.NATURAL, point,
                                            new LegacyRandomSource(seed * 7919L))) count++;
                            }
                            dump.printf("rule %s %d %d %s %d %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(type), y, light, column, count, holder.getRegisteredName());
                        }
                    }
                }
            }
        }
        for (var type : List.<net.minecraft.world.entity.EntityType<? extends Mob>>of(EntityTypes.FROG, EntityTypes.TURTLE)) {
            for (int y : new int[] {40, 58, 62, 63, 64, 65, 66, 67, 68, 80}) for (int light : new int[] {0, 7, 8, 9, 15}) {
                var point = new BlockPos(8, y, 8);
                for (var ground : List.of(Blocks.GRASS_BLOCK, Blocks.MUD, Blocks.SAND, Blocks.RED_SAND, Blocks.MANGROVE_ROOTS, Blocks.MUDDY_MANGROVE_ROOTS, Blocks.CLAY, Blocks.STONE)) {
                    var level = (ServerLevelAccessor) Proxy.newProxyInstance(ServerLevelAccessor.class.getClassLoader(),
                        new Class<?>[] {ServerLevelAccessor.class}, (self, method, values) -> switch (method.getName()) {
                            case "getBlockState", "getFluidState" -> {
                                var state = (((BlockPos)values[0]).getY() < y ? ground : Blocks.AIR).defaultBlockState();
                                yield method.getName().equals("getBlockState") ? state : state.getFluidState();
                            }
                            case "getSeaLevel" -> 63;
                            case "getRawBrightness", "getBrightness", "getMaxLocalRawBrightness" -> light;
                            default -> method.isDefault()
                                ? java.lang.reflect.InvocationHandler.invokeDefault(self, method, values)
                                : method.invoke(world, values);
                        });
                    int count = 0;
                    if (SpawnPlacements.isSpawnPositionOk(type, level, point))
                        for (int seed = 0; seed < 128; seed++)
                            if (SpawnPlacements.checkSpawnRules(type, level, EntitySpawnReason.NATURAL, point, new LegacyRandomSource(seed * 7919L))) count++;
                    dump.printf("land %s %d %d %s %d%n", BuiltInRegistries.ENTITY_TYPE.getKey(type), y, light, BuiltInRegistries.BLOCK.getKey(ground), count);
                }
            }
            int young = 0;
            for (int seed = 0; seed < 512; seed++) {
                net.minecraft.world.entity.SpawnGroupData group = null;
                for (int i = 0; i < 5; i++) {
                    var mob = type.create(world, EntitySpawnReason.NATURAL);
                    mob.setPos(8.5, 64, 8.5);
                    mob.getRandom().setSeed(seed * 7919L + i * 17);
                    group = mob.finalizeSpawn(world, world.getCurrentDifficultyAt(new BlockPos(8, 64, 8)), EntitySpawnReason.NATURAL, group);
                    if (mob.isBaby()) young++;
                    if (seed == 0 && i == 0) dump.printf("first %s %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(type), saveMob(world, mob));
                }
            }
            dump.printf("young %s %d%n", BuiltInRegistries.ENTITY_TYPE.getKey(type), young);
        }
        var at = new BlockPos(8, 50, 8);
        for (var type : waterTypes()) {
            String name = BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
            for (int seed = 0; seed < 256; seed++) {
                net.minecraft.world.entity.SpawnGroupData group = null;
                for (int i = 0; i < 4; i++) {
                    var mob = type.create(world, EntitySpawnReason.NATURAL);
                    mob.setPos(8.5, 50, 8.5);
                    mob.getRandom().setSeed(seed * 7919L + i * 17);
                    group = mob.finalizeSpawn(world, world.getCurrentDifficultyAt(at), EntitySpawnReason.NATURAL, group);
                    dump.printf("group %s %d %d %s %s %s%n", name, seed, i, mob.isBaby(), mob.getBbWidth(), waterData(mob));
                }
            }
        }
    }

    static String batDraws(ServerLevel world, BlockPos pos, EntitySpawnReason reason) {
        var rng = new LegacyRandomSource(1);
        long bits = 0;
        for (int i = 0; i < 64; i++)
            if (SpawnPlacements.checkSpawnRules(EntityTypes.BAT, world, reason, pos, rng)) bits |= 1L << i;
        return "bits=" + bits + " next=" + rng.nextInt();
    }

    static void batCase(ServerLevel world, String label, BlockPos pos) throws InterruptedException {
        awaitRoofLight(world);
        for (String time : List.of("noon", "midnight")) {
            cmd(world, "time set " + time);
            world.updateSkyBrightness();
            dump.printf("case %s %s y=%d sea=%d ws=%d mb=%d below=%s sky=%d block=%d darken=%d maxlocal=%d %s%n", label, time, pos.getY(),
                world.getSeaLevel(), world.getHeight(net.minecraft.world.level.levelgen.Heightmap.Types.WORLD_SURFACE, pos.getX(), pos.getZ()),
                world.getHeight(net.minecraft.world.level.levelgen.Heightmap.Types.MOTION_BLOCKING, pos.getX(), pos.getZ()),
                world.getBlockState(pos.below()).getBlock(),
                world.getBrightness(LightLayer.SKY, pos), world.getBrightness(LightLayer.BLOCK, pos), world.getSkyDarken(),
                world.getMaxLocalRawBrightness(pos), batDraws(world, pos, EntitySpawnReason.NATURAL));
        }
    }

    static void batFill(ServerLevel world, int x0, int y0, int z0, int x1, int y1, int z1, net.minecraft.world.level.block.state.BlockState state) {
        for (int x = x0; x <= x1; x++) for (int y = y0; y <= y1; y++) for (int z = z0; z <= z1; z++)
            world.setBlockAndUpdate(new BlockPos(x, y, z), state);
    }

    static void batRoom(ServerLevel world, String label, int cx, int floorY, net.minecraft.world.level.block.state.BlockState floor) throws InterruptedException {
        var stone = Blocks.STONE.defaultBlockState();
        var air = Blocks.AIR.defaultBlockState();
        batFill(world, cx - 2, floorY, 6, cx + 2, floorY + 4, 10, stone);
        batFill(world, cx - 1, floorY + 1, 7, cx + 1, floorY + 3, 9, air);
        if (floor != null) world.setBlockAndUpdate(new BlockPos(cx, floorY, 8), floor);
        batCase(world, label, new BlockPos(cx, floorY + 1, 8));
    }

    static void batDark(ServerLevel world) throws InterruptedException {
        var stone = Blocks.STONE.defaultBlockState();
        var air = Blocks.AIR.defaultBlockState();
        world.setBlockAndUpdate(new BlockPos(8, -1, 8), stone);
        for (int half : new int[] {3, 7, 8, 9, 10, 11}) {
            batFill(world, 8 - half, 2, 8 - half, 8 + half, 2, 8 + half, stone);
            awaitRoofLight(world);
            var pos = new BlockPos(8, 0, 8);
            for (String time : List.of("noon", "sunset", "midnight")) {
                cmd(world, "time set " + (time.equals("sunset") ? "12500" : time));
                world.updateSkyBrightness();
                for (var reason : List.of(EntitySpawnReason.NATURAL, EntitySpawnReason.SPAWNER)) {
                    dump.printf("dark %s %s sky=%d darken=%d maxlocal=%d %s%n", time, reason,
                        world.getBrightness(LightLayer.SKY, pos), world.getSkyDarken(), world.getMaxLocalRawBrightness(pos), batDraws(world, pos, reason));
                }
            }
            batFill(world, 8 - half, 2, 8 - half, 8 + half, 2, 8 + half, air);
        }
    }

    static void batFloor(ServerLevel world) throws InterruptedException {
        int cx = 40;
        var stone = Blocks.STONE.defaultBlockState();
        var air = Blocks.AIR.defaultBlockState();
        for (var floor : List.of(Blocks.STONE, Blocks.DEEPSLATE, Blocks.TUFF, Blocks.GRANITE, Blocks.COBBLESTONE, Blocks.GRAVEL,
                Blocks.GRASS_BLOCK, Blocks.DIRT, Blocks.NETHERRACK, Blocks.MOSS_BLOCK)) {
            batFill(world, cx - 2, -1, 6, cx + 2, 3, 10, stone);
            batFill(world, cx - 1, 0, 7, cx + 1, 2, 9, air);
            world.setBlockAndUpdate(new BlockPos(cx, -1, 8), floor.defaultBlockState());
            awaitRoofLight(world);
            var pos = new BlockPos(cx, 0, 8);
            for (var reason : List.of(EntitySpawnReason.NATURAL, EntitySpawnReason.SPAWNER)) {
                dump.printf("floor %s %s light=%d %s%n", BuiltInRegistries.BLOCK.getKey(floor), reason,
                    world.getMaxLocalRawBrightness(pos), batDraws(world, pos, reason));
            }
            cx += 16;
        }
    }

    static void batNight3(ServerLevel world) throws InterruptedException {
        batRoom(world, "y0-stone", 40, -1, null);
        batRoom(world, "y0-grass", 56, -1, Blocks.GRASS_BLOCK.defaultBlockState());
        batRoom(world, "y0-dirt", 72, -1, Blocks.DIRT.defaultBlockState());
        batRoom(world, "ground-stone", 88, -61, null);
        batRoom(world, "ground-grass", 104, -61, Blocks.GRASS_BLOCK.defaultBlockState());
        batRoom(world, "y-50-stone", 120, -51, null);
        batRoom(world, "y-56-stone", 136, -57, null);
        batRoom(world, "y-60air-stone", 152, -61, null);
        // overhang over a stone floor at ground level, sky 7 at the bat
        var stone = Blocks.STONE.defaultBlockState();
        batFill(world, 168 - 7, -58, 8 - 7, 168 + 7, -58, 8 + 7, stone);
        world.setBlockAndUpdate(new BlockPos(168, -61, 8), stone);
        batCase(world, "ground-roof7-stone", new BlockPos(168, -60, 8));
        batFill(world, 200 - 7, 2, 8 - 7, 200 + 7, 2, 8 + 7, stone);
        world.setBlockAndUpdate(new BlockPos(200, -1, 8), Blocks.GRASS_BLOCK.defaultBlockState());
        batCase(world, "y0-roof7-grass", new BlockPos(200, 0, 8));
    }

    static void wildlifeSpawns(ServerLevel world) throws Exception {
        var floors = List.of(Blocks.GRASS_BLOCK, Blocks.SNOW, Blocks.SNOW_BLOCK, Blocks.POWDER_SNOW, Blocks.STONE, Blocks.PACKED_ICE, Blocks.GRAVEL,
            Blocks.PODZOL, Blocks.COARSE_DIRT, Blocks.DIRT, Blocks.MYCELIUM, Blocks.MOSS_BLOCK, Blocks.SAND, Blocks.RED_SAND, Blocks.TERRACOTTA, Blocks.ICE, Blocks.BLUE_ICE);
        for (var type : List.of(EntityTypes.GOAT, EntityTypes.FOX, EntityTypes.ARMADILLO, EntityTypes.PANDA, EntityTypes.POLAR_BEAR)) {
            dump.printf("mob %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(type));
            var point = new BlockPos(8, 80, 8);
            world.setBlock(point.below(), Blocks.GRASS_BLOCK.defaultBlockState(), 2);
            for (int up = 0; up < 2; up++)
                for (var block : List.of(Blocks.AIR, Blocks.SNOW, Blocks.SHORT_GRASS, Blocks.SWEET_BERRY_BUSH, Blocks.FIRE, Blocks.WITHER_ROSE, Blocks.WATER,
                        Blocks.POWDER_SNOW, Blocks.REDSTONE_WIRE, Blocks.RAIL, Blocks.LEVER, Blocks.OAK_LEAVES, Blocks.STONE_SLAB, Blocks.STONE)) {
                    world.setBlock(point.above(up), block.defaultBlockState(), 18);
                    // Some go out as soon as they are placed without support.
                    if (world.getBlockState(point.above(up)).is(block))
                        dump.printf("cell %s %d %b%n", BuiltInRegistries.BLOCK.getKey(block), up, SpawnPlacements.isSpawnPositionOk(type, world, point));
                    world.setBlock(point.above(up), Blocks.AIR.defaultBlockState(), 18);
                }
            groups(world, type, floors, tag -> type == EntityTypes.GOAT ? "" + tag.getBooleanOr("IsScreamingGoat", false)
                : type == EntityTypes.PANDA ? tag.getStringOr("MainGene", "-") + ":" + tag.getStringOr("HiddenGene", "-") + ":" + tag.getFloatOr("Health", 0)
                    + ":" + bases(tag)
                : tag.getStringOr("Type", "-") + ":" + tag.getCompoundOrEmpty("equipment").getCompoundOrEmpty("mainhand").getStringOr("id", ""));
        }
    }

    /** The attribute bases a mob saves, by name. The order it saves them in changes from run to run. */
    static String bases(CompoundTag tag) {
        return tag.getListOrEmpty("attributes").stream().map(entry -> (CompoundTag) entry)
            .map(entry -> entry.getStringOr("id", "").replace("minecraft:", "") + "=" + entry.getDoubleOr("base", 0) + ";")
            .sorted().collect(java.util.stream.Collectors.joining());
    }

    /** Where a mob may spawn, its packs in every biome and 32 of its largest groups in each. */
    static void groups(ServerLevel world, net.minecraft.world.entity.EntityType<? extends Mob> type, List<net.minecraft.world.level.block.Block> floors,
            java.util.function.Function<CompoundTag, String> traits) throws Exception {
        var point = new BlockPos(8, 80, 8);
        var field = Level.class.getDeclaredField("random");
        field.setAccessible(true);
        var rng = new LegacyRandomSource(0);
        field.set(world, rng);
        world.getChunk(0, 0);
        java.util.function.IntPredicate allowed = light -> {
            var level = (ServerLevelAccessor) Proxy.newProxyInstance(ServerLevelAccessor.class.getClassLoader(),
                new Class<?>[]{ServerLevelAccessor.class}, (self, method, args) -> switch (method.getName()) {
                    case "getRawBrightness", "getMaxLocalRawBrightness", "getBrightness" -> light;
                    default -> method.invoke(world, args);
                });
            return SpawnPlacements.isSpawnPositionOk(type, level, point)
                && SpawnPlacements.checkSpawnRules(type, level, EntitySpawnReason.NATURAL, point, RandomSource.create(42));
        };
        // Bears take ice for ground in some biomes.
        for (String biome : type == EntityTypes.POLAR_BEAR ? List.of("snowy_plains", "ice_spikes", "frozen_ocean", "deep_frozen_ocean") : List.of("")) {
            if (!biome.isEmpty()) {
                world.getServer().getCommands().performPrefixedCommand(world.getServer().createCommandSourceStack().withSuppressedOutput(),
                    "fillbiome 0 76 0 15 83 15 " + biome);
                dump.printf("in minecraft:%s%n", biome);
            }
            for (var floor : floors) {
                world.setBlockAndUpdate(point.below(), floor.defaultBlockState());
                for (int light : new int[]{0, 8, 9, 15})
                    dump.printf("floor %s %d %b%n", BuiltInRegistries.BLOCK.getKey(floor), light, allowed.test(light));
            }
        }
        for (var biome : world.registryAccess().lookupOrThrow(Registries.BIOME).listElements().toList()) {
            var attr = biome.value().getAttributes().get(net.minecraft.world.attribute.EnvironmentAttributes.NATURAL_MOB_SPAWNS);
            var packs = attr == null ? net.minecraft.world.level.biome.MobSpawnSettings.EMPTY
                : attr.applyModifier(net.minecraft.world.level.biome.MobSpawnSettings.EMPTY);
            dump.printf("biome %s%n", biome.getRegisteredName());
            for (var row : packs.getMobsToSpawn(MobCategory.CREATURE).unwrap()) {
                var pack = row.value();
                if (pack.type() != type) continue;
                dump.printf("pack %d %d %d%n", row.weight(), pack.count().minInclusive(), pack.count().maxInclusive());
                world.getServer().getCommands().performPrefixedCommand(world.getServer().createCommandSourceStack().withSuppressedOutput(),
                    "fillbiome 0 76 0 15 83 15 " + biome.getRegisteredName());
                for (int seed = 0; seed < 32; seed++) {
                    net.minecraft.world.entity.SpawnGroupData group = null;
                    rng.setSeed(seed * 7919L);
                    for (int member = 0; member < pack.count().maxInclusive(); member++) {
                        var mob = type.create(world, EntitySpawnReason.NATURAL);
                        mob.setPos(Vec3.atBottomCenterOf(point));
                        mob.getRandom().setSeed(seed * 179L + member);
                        group = mob.finalizeSpawn(world, world.getCurrentDifficultyAt(point), EntitySpawnReason.NATURAL, group);
                        var tag = saveMob(world, mob);
                        dump.printf("member %d %d %d %s %b %s %d%n", seed * 7919, member, ((net.minecraft.world.entity.AgeableMob) mob).getAge(), traits.apply(tag),
                            mob.isLeftHanded(), mob.getAttributeValue(Attributes.FOLLOW_RANGE), rng.nextInt());
                    }
                }
            }
        }
    }

    static class Farmer extends CombatClient {
        final HashSet<Integer> tracking = new HashSet<>();

        @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                io.netty.channel.ChannelFutureListener listener, boolean flush) {
            if (packet instanceof ClientboundBundlePacket bundle)
                bundle.subPackets().forEach(this::send);
            else if (packet instanceof ClientboundAddEntityPacket add)
                tracking.add(add.getId());
            else if (packet instanceof ClientboundRemoveEntitiesPacket remove)
                tracking.removeAll(remove.entityIds());
            else if (packet instanceof net.minecraft.network.protocol.game.ClientboundLevelEventPacket e)
                events.add("level:" + e.getType() + ":" + e.getData() + ":" + e.getPos().asLong());
            else if (packet instanceof ClientboundSoundPacket || packet instanceof ClientboundEntityEventPacket)
                super.send(packet, listener, flush);
        }

        ServerPlayer watch(ServerLevel world) {
            var player = join(world, "Farmer");
            player.setGameMode(GameType.CREATIVE);
            player.setPos(8.5, 80, 13.5);
            for (int i = 0; i < 5; i++) world.tick(() -> true);
            player.connection.chunkSender.sendNextChunks(player);
            world.getChunkSource().move(player);
            return player;
        }
    }

    static void rabbitFlight(ServerLevel world, ServerPlayer player) {
        for (String threat : List.of("player", "wolf", "husk", "cow")) {
            for (int distance : new int[]{3, 6, 9, 11}) {
                player.setGameMode(threat.equals("player") ? GameType.SURVIVAL : GameType.CREATIVE);
                player.setPos(8.5, 80, 20.5);
                Mob other = switch (threat) {
                    case "wolf" -> EntityTypes.WOLF.create(world, EntitySpawnReason.COMMAND);
                    case "husk" -> EntityTypes.HUSK.create(world, EntitySpawnReason.COMMAND);
                    case "cow" -> EntityTypes.COW.create(world, EntitySpawnReason.COMMAND);
                    default -> null;
                };
                if (other != null) {
                    other.setPos(8.5, 80, 8.5 + distance);
                    other.setNoAi(true);
                    world.addFreshEntity(other);
                }
                var mob = EntityTypes.RABBIT.create(world, EntitySpawnReason.NATURAL);
                mob.setPos(8.5, 80, 8.5);
                mob.setOnGround(true);
                world.addFreshEntity(mob);
                mob.getRandom().setSeed(42);
                for (int t = 0; t < 40; t++) {
                    if (other == null) player.setPos(8.5, 80, 8.5 + Math.max(distance, 12 - t * 0.5));
                    world.tick(() -> true);
                }
                dump.printf("flee %s %d %s %s%n", threat, distance, mob.getX(), mob.getZ());
                mob.discard();
                if (other != null) other.discard();
            }
        }
        player.setGameMode(GameType.CREATIVE);
        player.setPos(8.5, 80, 13.5);
    }

    record Plot(String name, double x, double z, float yaw, int ticks, int seed, BlockPos... crops) {
        Plot(String name, double x, double z, float yaw, int ticks, BlockPos... crops) {
            this(name, x, z, yaw, ticks, 42, crops);
        }
    }

    static List<Plot> gardenPlots(BlockPos centre) {
        var plots = new ArrayList<Plot>();
        plots.add(new Plot("diagonal", 3.5, 2.5, 180, 1200, centre));
        for (double z : new double[]{7.75, 7.65, 7.6, 7.5, 7.25, 7, 6.5, 6, 5.5, 4.5, 3.5})
            plots.add(new Plot("z" + z, 8.5, z, 0, 1200, centre));
        plots.add(new Plot("killer", 8.5, 5.5, 0, 80, centre));
        plots.add(new Plot("choice", 8.5, 8.5, 0, 1200, centre.north(4), centre.offset(3, 0, 3)));
        plots.add(new Plot("south", 8.5, 8.5, 0, 100, centre.west(3), centre.east(3), centre.north(3), centre.south(3)));
        plots.add(new Plot("north", 8.5, 8.5, 0, 100, centre.west(3), centre.east(3), centre.north(3)));
        plots.add(new Plot("east", 8.5, 8.5, 0, 100, centre.west(3), centre.east(3)));
        for (int seed : new int[]{0, 5})
            plots.add(new Plot("seed" + seed, 7.5, 7.5, 0, 450, seed, centre));
        for (int dy : new int[]{-1, -2, 2})
            plots.add(new Plot("height" + dy, 8.5, 3.5, 0, 3, centre.above(dy)));
        for (int seed = 0; seed < 100; seed++) {
            plots.add(new Plot("straight" + seed, 8.5, 5.0, 0, 1200, seed, centre));
            plots.add(new Plot("diagonal" + seed, 12.5, 12.5, 135, 1200, seed, centre));
        }
        plots.add(new Plot("patchPair", 8.5, 7.9, 0, 1200, centre, centre.north()));
        plots.add(new Plot("patchThree", 8.5, 7.9, 0, 1200, centre, centre.north(), centre.east()));
        plots.add(new Plot("patchWide", 8.5, 7.9, 0, 1200, centre.north(), centre.east(2)));
        plots.add(new Plot("patchRegrow", 8.5, 7.9, 0, 1200, centre.north()));
        plots.add(new Plot("patchGap", 8.5, 7.9, 0, 1200, centre.north(), centre.south(2)));
        plots.add(new Plot("patchClose", 8.5, 7.9, 0, 1200, centre, centre.north()));
        plots.add(new Plot("levelBelow", 8.5, 3.5, 0, 60, new BlockPos(11, 80, 3), new BlockPos(8, 79, 4)));
        plots.add(new Plot("aboveBelow", 8.5, 3.5, 0, 60, new BlockPos(5, 81, 3), new BlockPos(6, 79, 3)));
        plots.add(new Plot("levelAbove", 8.5, 3.5, 0, 60, new BlockPos(8, 81, 4), new BlockPos(11, 80, 3)));
        for (double x : new double[]{3.5, 5.5, 6.5, 7.0, 7.3, 9.7, 10.5, 12.5})
            plots.add(new Plot("x" + x, x, 8.5, x < 8 ? 270 : 90, 1200, centre));
        plots.add(new Plot("diagNE", 13.5, 3.5, 0, 1200, centre));
        plots.add(new Plot("diagSW", 4.5, 12.5, 90, 1200, centre));
        plots.add(new Plot("diagSE", 12.5, 12.5, 135, 1200, centre));
        plots.add(new Plot("offc", 9.2, 4.0, 0, 1200, centre));
        plots.add(new Plot("near", 7.9, 7.2, 200, 1200, centre));
        plots.add(new Plot("choice2", 8.5, 8.5, 0, 1200, centre.west(3), centre.south(4)));
        plots.add(new Plot("choice3", 8.5, 8.5, 0, 1200, centre.offset(-2, 0, -2), centre.offset(2, 0, 2), centre.north(5)));
        plots.add(new Plot("choice4", 5.5, 11.5, 0, 1200, centre.offset(-1, 0, -4), centre.offset(4, 0, 0)));
        plots.add(new Plot("pairN", 8.5, 6.5, 0, 1200, centre, centre.east()));
        plots.add(new Plot("pairX", 8.5, 9.6, 180, 1200, centre, centre.north()));
        plots.add(new Plot("step", 8.5, 3.8, 0, 90, centre.above()));
        return plots;
    }

    static List<Plot> farmPlots(BlockPos centre) {
        var plots = new ArrayList<Plot>();
        for (int seed = 1000; seed < 1100; seed++) {
            plots.add(new Plot("seedp" + seed, 6.0, 3.5, 30, 1200, seed, centre));
            plots.add(new Plot("seedq" + seed, 13.5, 9.5, 100, 1200, seed, centre));
            plots.add(new Plot("seedr" + seed, 3.5, 12.0, 250, 1200, seed, centre));
        }
        plots.add(new Plot("patchFour", 7.5, 6.5, 0, 2400, 77, centre, centre.north(), centre.east(), centre.west()));
        plots.add(new Plot("patchFive", 10.5, 10.5, 180, 2400, 123, centre, centre.offset(1, 0, 1), centre.offset(-1, 0, 1), centre.north(2), centre.east(2)));
        plots.add(new Plot("patchSpread", 8.5, 8.5, 90, 2400, 9, centre.west(3), centre.east(4), centre.south(5)));
        plots.add(new Plot("patchRow", 4.5, 8.5, 270, 2400, 31, centre, centre.east(), centre.east(2), centre.east(3), centre.east(4)));
        plots.add(new Plot("patchFar", 2.5, 2.5, 0, 2400, 55, centre, centre.offset(5, 0, 5)));
        plots.add(new Plot("patchSix", 9.5, 5.5, 45, 2400, 3, centre.offset(-1, 0, 0), centre, centre.offset(1, 0, 0), centre.offset(-1, 0, 1), centre.offset(0, 0, 1), centre.offset(1, 0, 1)));
        plots.add(new Plot("patchLevels", 8.5, 4.5, 0, 2400, 88, centre, new BlockPos(9, 81, 8), new BlockPos(7, 79, 8)));
        plots.add(new Plot("patchVprio", 3.5, 8.5, 270, 400, 5, new BlockPos(7, 79, 9), new BlockPos(9, 81, 8), new BlockPos(8, 80, 12)));
        for (int seed = 300; seed < 330; seed++)
            plots.add(new Plot("patchS" + seed, 8.0, 6.2, 0, 2400, seed, centre, centre.north(), centre.east()));

        var field = new ArrayList<BlockPos>();
        for (int dx = -2; dx <= 2; dx++)
            for (int dz = -2; dz <= 2; dz++)
                field.add(centre.offset(dx, 0, dz));
        for (int seed = 500; seed < 530; seed++) {
            double x = 8.5 + (seed % 5) * 0.37 - 0.7;
            double z = 8.5 + (seed % 7) * 0.29 - 0.9;
            plots.add(new Plot("patchF" + seed, x, z, seed * 37 % 360, 2400, seed, field.toArray(BlockPos[]::new)));
        }
        return plots;
    }

    static void walkEdges(ServerLevel world) throws Exception {
        forceArea(world, 1);
        cmd(world, "time set midnight");
        cmd(world, "fill -4 78 -4 20 78 20 stone");
        var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, 80, 8.5);
        for (String floor : List.of("stone", "snow[layers=8]", "scaffolding[distance=0]", "lily_pad", "big_dripleaf")) {
            cmd(world, "fill -4 79 -4 20 79 20 " + floor + " strict");
            int chosen = 0;
            for (int seed = 0; seed < 1024; seed++) {
                pig.getRandom().setSeed(100003L * seed);
                var point = net.minecraft.world.entity.ai.util.LandRandomPos.getPos(pig, 10, 0);
                if (point != null) chosen++;
            }
            dump.printf("floor %s %d%n", floor, chosen);
        }
        pig.discard();
        cmd(world, "fill -4 79 -4 20 79 20 stone");
        for (String mode : List.of("zero", "cooldown", "invulnerable", "absorbed")) {
            var mob = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, 80, 8.5);
            var source = world.damageSources().generic();
            if (mode.equals("cooldown")) mob.hurtServer(world, source, 2);
            if (mode.equals("invulnerable")) {
                var saved = saveMob(world, mob);
                saved.putBoolean("Invulnerable", true);
                mob.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), saved));
            }
            if (mode.equals("absorbed")) mob.addEffect(new MobEffectInstance(MobEffects.ABSORPTION, 100));
            mob.setNoActionTime(120);
            float before = mob.getHealth();
            boolean hit = mob.hurtServer(world, source, mode.equals("zero") ? 0 : 1);
            dump.printf("hit %s %b %s %d%n", mode, hit, before - mob.getHealth(), mob.getNoActionTime());
            mob.discard();
        }
        for (int seed = 0; seed < 32; seed++) {
            var mount = placeMob(world, EntityTypes.FOX.create(world, EntitySpawnReason.COMMAND), 8.5, 80, 8.5);
            var rider = placeMob(world, EntityTypes.CHICKEN.create(world, EntitySpawnReason.COMMAND), 8.5, 81, 8.5);
            if (!rider.startRiding(mount, true, false)) throw new IllegalStateException();
            mount.getRandom().setSeed(100003L * seed);
            var start = mount.position();
            var seat = rider.position();
            new ItemStack(Items.CHORUS_FRUIT).finishUsingItem(world, mount);
            dump.printf("ride %b %b %b ", !start.equals(mount.position()), rider.isPassenger(), !seat.equals(rider.position()));
            tickN(world, 1);
            dump.printf("%b %b%n", rider.isPassenger(), rider.distanceTo(mount) < 2);
            rider.discard();
            mount.discard();
        }
    }

    static void walkSurfaces(ServerLevel world) throws Exception {
        for (var rule : List.of(GameRules.SPAWN_MOBS, GameRules.ADVANCE_TIME, GameRules.MOB_GRIEFING))
            world.getGameRules().set(rule, false, world.getServer());
        forceArea(world, 1);
        world.getServer().setDifficulty(Difficulty.NORMAL, true);
        var player = anchor(world, 57, 8.5, 80, 28.5, true);
        var time = world.getServer().getWorldData().overworldData();
        cmd(world, "time set midnight");
        world.updateSkyBrightness();
        cmd(world, "fill -8 72 -8 24 79 24 stone");
        cmd(world, "fill 9 79 -8 24 79 24 lava");
        for (int x : new int[]{6, 11}) {
            int dry = 0, lava = 0;
            for (int seed = 0; seed < 384; seed++) {
                var mob = EntityTypes.STRIDER.create(world, EntitySpawnReason.COMMAND);
                mob.setPos(x + 0.5, x < 9 ? 80 : 79.5, 8.5);
                mob.setOnGround(true);
                mob.getRandom().setSeed(100003L * seed);
                world.addFreshEntity(mob);
                for (int t = 0; t < 400; t++) {
                    time.setGameTime(world.getGameTime() + 1);
                    mob.checkDespawn();
                    world.tickNonPassenger(mob);
                    var path = mob.getNavigation().getPath();
                    if (path != null) {
                        if (path.getTarget().getX() >= 9) lava++;
                        else dry++;
                        break;
                    }
                }
                mob.discard();
            }
            dump.printf("lava %d 384 %d %d%n", x, dry, lava);
        }
        cmd(world, "fill 9 79 -8 24 79 24 stone");
        cmd(world, "fill -8 82 -8 5 82 24 stone");
        for (int z = -8; z <= 24; z += 2) cmd(world, "fill 11 80 " + z + " 11 82 " + z + " stone");
        for (String kind : List.of("pig", "horse", "iron_golem")) {
            var type = BuiltInRegistries.ENTITY_TYPE.getOptional(Identifier.parse(kind)).orElseThrow();
            int moved = 0;
            for (int seed = 0; seed < 384; seed++) {
                var mob = (Mob)type.create(world, EntitySpawnReason.COMMAND);
                mob.setPos(8.5, 80, 8.5);
                mob.setOnGround(true);
                mob.getRandom().setSeed(100003L * seed);
                world.addFreshEntity(mob);
                for (int t = 0; t < 400; t++) {
                    time.setGameTime(world.getGameTime() + 1);
                    mob.checkDespawn();
                    world.tickNonPassenger(mob);
                    if (Math.hypot(mob.getX() - 8.5, mob.getZ() - 8.5) > 0.01) {
                        moved++;
                        break;
                    }
                }
                mob.discard();
            }
            dump.printf("room %s 384 %d%n", kind, moved);
        }
        cmd(world, "fill -8 80 -8 24 82 24 air");
        cmd(world, "fill 12 79 -8 24 79 24 water");
        cmd(world, "time set noon");
        world.updateSkyBrightness();
        for (int idle : new int[]{0, 100}) {
            int early = 0, late = 0;
            for (int seed = 0; seed < 384; seed++) {
                var mob = EntityTypes.DROWNED.create(world, EntitySpawnReason.COMMAND);
                mob.setPos(8.5, 80, 8.5);
                mob.setOnGround(true);
                mob.setNoActionTime(idle);
                mob.getRandom().setSeed(100003L * seed);
                world.addFreshEntity(mob);
                for (int t = 1; t <= 120 && mob.isAlive(); t++) {
                    time.setGameTime(world.getGameTime() + 1);
                    mob.checkDespawn();
                    world.tickNonPassenger(mob);
                    if (mob.getX() >= 12) {
                        if (t <= 34) early++;
                        else late++;
                        break;
                    }
                }
                mob.discard();
            }
            dump.printf("pool %d 384 %d %d%n", idle, early, late);
        }
    }

    static void idleWalks(ServerLevel world, String[] args) throws Exception {
        // Keep the plot bare. In particular a silverfish can otherwise enter the floor.
        for (var rule : List.of(GameRules.SPAWN_MOBS, GameRules.ADVANCE_TIME, GameRules.MOB_GRIEFING))
            world.getGameRules().set(rule, false, world.getServer());
        forceArea(world, 1);
        world.getServer().setDifficulty(Difficulty.NORMAL, true);
        cmd(world, "time set midnight");
        world.updateSkyBrightness();
        var player = anchor(world, 57, 8.5, 80, 28.5, true);
        var time = world.getServer().getWorldData().overworldData();
        String kinds = """
            pig cow mooshroom sheep chicken horse donkey mule skeleton_horse zombie_horse llama trader_llama
            camel camel_husk frostbite zombified_piglin wither_skeleton drowned witch vindicator pillager
            evoker illusioner ravager silverfish endermite villager wandering_trader iron_golem snow_golem
            wolf cat ocelot parrot strider goat fox sniffer panda polar_bear armadillo copper_golem rabbit
            turtle axolotl bee allay frog piglin piglin_brute hoglin zoglin breeze blaze creaking warden giant
            zombie husk zombie_villager skeleton stray bogged parched spider cave_spider enderman creeper
            """;
        var selected = args.length == 1 ? kinds.strip().split("\\s+") : java.util.Arrays.copyOfRange(args, 1, args.length);
        for (int depth : new int[]{1, 8}) {
            cmd(world, "fill -8 " + (80 - depth) + " -8 24 79 24 stone");
            for (String name : selected) {
                var type = BuiltInRegistries.ENTITY_TYPE.getOptional(Identifier.parse(name)).orElseThrow();
                if (depth == 1) {
                    var clock = placeMob(world, (Mob) type.create(world, EntitySpawnReason.COMMAND), 8.5, 80, 8.5);
                    player.setGameMode(GameType.SPECTATOR);
                    for (int t = 0; t < 4; t++) {
                        clock.checkDespawn();
                        world.tickNonPassenger(clock);
                    }
                    dump.printf("clock %s %d", name, clock.getNoActionTime());
                    clock.setNoActionTime(0);
                    clock.setNoAi(true);
                    for (int t = 0; t < 4; t++) world.tickNonPassenger(clock);
                    dump.printf(" %d%n", clock.getNoActionTime());
                    clock.discard();
                }
                for (String mode : List.of("alone", "near", "idle")) {
                    player.setGameMode(mode.equals("near") ? GameType.CREATIVE : GameType.SPECTATOR);
                    int early = 0, late = 0;
                    for (int seed = 0; seed < 192; seed++) {
                        var mob = (Mob) type.create(world, EntitySpawnReason.COMMAND);
                        // Keep the turtle at home and the warden above ground.
                        if (type == EntityTypes.TURTLE || type == EntityTypes.WARDEN) {
                            var data = saveMob(world, mob);
                            if (type == EntityTypes.TURTLE) data.putIntArray("home_pos", new int[]{8, 80, 8});
                            else data.merge(net.minecraft.nbt.TagParser.parseCompoundFully(
                                "{Brain:{memories:{'minecraft:dig_cooldown':{value:{},ttl:1200L}}}}"));
                            mob.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), data));
                        }
                        mob.setPos(8.5, 80, 8.5);
                        mob.setOnGround(true);
                        mob.getRandom().setSeed(seed * 100003L);
                        if (!world.addFreshEntity(mob)) throw new IllegalStateException(name);
                        if (mode.equals("idle")) mob.setNoActionTime(100);
                        for (int t = 1; t <= 400 && !mob.isRemoved(); t++) {
                            time.setGameTime(world.getGameTime() + 1);
                            mob.checkDespawn();
                            world.tickNonPassenger(mob);
                            if (Math.hypot(mob.getX() - 8.5, mob.getZ() - 8.5) > 0.01) {
                                if (t <= 100) early++;
                                else late++;
                                break;
                            }
                        }
                        mob.discard();
                        // A conversion or a summoned companion must not push the next animal.
                        for (var other : com.google.common.collect.ImmutableList.copyOf(world.getAllEntities()))
                            if (other != player) other.discard();
                    }
                    dump.printf("walk %s %d %s 192 %d %d%n", name, depth, mode, early, late);
                    dump.flush();
                }
            }
        }
        cmd(world, "time set noon");
        world.updateSkyBrightness();
        for (var type : List.of(EntityTypes.ZOMBIE, EntityTypes.WITCH, EntityTypes.PILLAGER, EntityTypes.BLAZE)) {
            var mob = placeMob(world, type.create(world, EntitySpawnReason.COMMAND), 8.5, 80, 8.5);
            // A zombie that catches fire in the sun starts its clock again.
            mob.setItemSlot(EquipmentSlot.HEAD, new ItemStack(Items.IRON_HELMET));
            for (int t = 0; t < 4; t++) world.tickNonPassenger(mob);
            dump.printf("noon %s %d%n", BuiltInRegistries.ENTITY_TYPE.getKey(type), mob.getNoActionTime());
            mob.discard();
        }
        player.setGameMode(GameType.CREATIVE);
        for (var type : List.of(EntityTypes.PIG, EntityTypes.ZOMBIE)) {
            var mob = placeMob(world, type.create(world, EntitySpawnReason.COMMAND), 8.5, 80, 8.5);
            for (int distance : new int[]{31, 32, 33}) {
                player.setPos(8.5, 80, 8.5 + distance);
                mob.setNoActionTime(150);
                mob.checkDespawn();
                dump.printf("distance %s %d %d%n", BuiltInRegistries.ENTITY_TYPE.getKey(type), distance, mob.getNoActionTime());
            }
            mob.setNoActionTime(150);
            if (type == EntityTypes.PIG) {
                player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.CARROT));
                mob.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
                dump.println("feed " + mob.getNoActionTime());
            }
            mob.setNoActionTime(150);
            mob.hurtServer(world, world.damageSources().generic(), 1);
            dump.printf("hurt %s %d%n", BuiltInRegistries.ENTITY_TYPE.getKey(type), mob.getNoActionTime());
            mob.setNoActionTime(150);
            dump.printf("saved %s %b%n", BuiltInRegistries.ENTITY_TYPE.getKey(type), saveMob(world, mob).contains("NoActionTime"));
            mob.setPersistenceRequired();
            for (int distance : new int[]{33, 31}) {
                player.setPos(8.5, 80, 8.5 + distance);
                mob.setNoActionTime(150);
                mob.checkDespawn();
                dump.printf("persistent %s %d %d%n", BuiltInRegistries.ENTITY_TYPE.getKey(type), distance, mob.getNoActionTime());
            }
            mob.discard();
        }
    }

    static void gardens(ServerLevel world, String[] options) throws Exception {
        flatGround(world);
        var client = new Farmer();
        var player = client.watch(world);
        var centre = new BlockPos(8, 80, 8);
        var plots = options.length == 1 ? gardenPlots(centre) : farmPlots(centre);
        if (options.length == 1) rabbitFlight(world, player);
        // A distant creative player keeps strolls active without scaring the rabbit.
        if (options.length == 1 || options[1].equals("spectator")) {
            player.setGameMode(GameType.SPECTATOR);
        } else if (options[1].equals("creative")) {
            player.setGameMode(GameType.CREATIVE);
            player.setPos(8.5, 80, 30.5);
        } else {
            throw new IllegalArgumentException("Expected spectator or creative");
        }
        for (var plot : plots) {
            if (plot.name().equals("step"))
                for (int x = 0; x < 16; x++)
                    for (int z = 6; z < 16; z++)
                        world.setBlockAndUpdate(new BlockPos(x, 80, z), Blocks.GRASS_BLOCK.defaultBlockState());
            dump.printf("garden %s %s %s %s %d", plot.name(), plot.x(), plot.z(), plot.yaw(), plot.ticks());
            for (var crop : plot.crops()) {
                dump.printf(" %d %d %d", crop.getX(), crop.getY(), crop.getZ());
                if (crop.getY() == 78) world.setBlockAndUpdate(crop.above(), Blocks.AIR.defaultBlockState());
                world.setBlockAndUpdate(crop.below(), Blocks.FARMLAND.defaultBlockState());
                world.setBlockAndUpdate(crop, Blocks.CARROTS.defaultBlockState().setValue(BlockStateProperties.AGE_7, 7));
            }
            dump.println();
            var mob = EntityTypes.RABBIT.create(world, EntitySpawnReason.NATURAL);
            if (plot.name().equals("killer")) {
                var saved = saveMob(world, mob);
                saved.putInt("RabbitType", 99);
                mob.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), saved));
            }
            mob.setPos(plot.x(), 80, plot.z());
            mob.setYRot(plot.yaw());
            mob.setYHeadRot(plot.yaw());
            mob.setYBodyRot(plot.yaw());
            mob.setOnGround(true);
            world.addFreshEntity(mob);
            var rng = mob.getRandom();
            rng.setSeed(plot.seed());
            // Record the private stream's draw sizes. The replay regenerates
            // the values from the seed, including draws unrelated to movement.
            var draws = new StringBuilder();
            var random = Entity.class.getDeclaredField("random");
            random.setAccessible(true);
            random.set(mob, Proxy.newProxyInstance(RandomSource.class.getClassLoader(),
                new Class<?>[]{RandomSource.class}, (self, method, args) -> {
                    switch (method.getName()) {
                        case "nextInt" -> draws.append(' ').append(args[0]);
                        case "nextFloat" -> draws.append(" 0");
                        default -> throw new AssertionError(method);
                    }
                    return method.invoke(rng, args);
                }));
            client.drain();
            boolean tracked = true;
            for (int t = 0; t < plot.ticks(); t++) {
                draws.setLength(0);
                if (plot.name().equals("patchRegrow") && t % 100 == 0)
                    world.setBlockAndUpdate(centre.north(), Blocks.CARROTS.defaultBlockState().setValue(BlockStateProperties.AGE_7, 7));
                // Silence only the random ambient clock on both sides of the replay.
                mob.ambientSoundTime = -100;
                world.tick(() -> true);
                var path = mob.getNavigation().getPath();
                if (t == 0) dump.printf("destination %d %d %s%n", mob.getId(), plot.seed(),
                    path == null ? "-" : path.getTarget().asLong());
                var v = mob.getDeltaMovement();
                var ages = new StringBuilder();
                for (var crop : plot.crops()) ages.append(world.getBlockState(crop).getValue(BlockStateProperties.AGE_7));
                // Strolls can take the rabbit outside the chunks sent to the watcher.
                if (tracked != client.tracking.contains(mob.getId())) {
                    tracked = !tracked;
                    dump.println("tracking " + tracked);
                }
                dump.printf("rr %s %d %s %s %s %s %s %s %s %s %d %s%s%n", plot.name(), t, mob.getX(), mob.getY(), mob.getZ(),
                    v.x, v.y, v.z, mob.getYRot(), ages, saveMob(world, mob).getIntOr("MoreCarrotTicks", -1), client.drain(), draws);
                if (!plot.name().startsWith("patch") && ages.indexOf("6") >= 0) break;
            }
            mob.discard();
            for (var crop : plot.crops()) {
                world.setBlockAndUpdate(crop, Blocks.AIR.defaultBlockState());
                world.setBlockAndUpdate(crop.below(), Blocks.AIR.defaultBlockState());
                var floor = new BlockPos(crop.getX(), 79, crop.getZ());
                world.setBlockAndUpdate(floor.below(), Blocks.DIRT.defaultBlockState());
                world.setBlockAndUpdate(floor, Blocks.GRASS_BLOCK.defaultBlockState());
            }
        }
        world.getServer().getPlayerList().remove(player);
    }

    static void rabbits(ServerLevel world) throws Exception {
        flatGround(world);
        var crop = new BlockPos(8, 80, 8);
        world.setBlockAndUpdate(crop.below(), Blocks.FARMLAND.defaultBlockState());
        var client = new Farmer();
        var player = client.watch(world);
        player.setGameMode(GameType.SURVIVAL);
        player.setPos(8.5, 80, 16.5);
        for (String plot : List.of("approach", "young", "protected", "ripe")) {
            int age = plot.equals("young") ? 6 : 7;
            world.getGameRules().set(GameRules.MOB_GRIEFING, !plot.equals("protected"), world.getServer());
            world.setBlockAndUpdate(crop, Blocks.CARROTS.defaultBlockState().setValue(BlockStateProperties.AGE_7, age));
            var mob = EntityTypes.RABBIT.create(world, EntitySpawnReason.NATURAL);
            mob.setPos(8.5, 80, plot.equals("approach") ? 3.5 : 7.75);
            mob.setYRot(0);
            mob.setOnGround(true);
            world.addFreshEntity(mob);
            mob.getRandom().setSeed(42);
            client.drain();
            for (int t = 0; t < (plot.equals("approach") ? 84 : 12); t++) {
                mob.ambientSoundTime = -100;
                // Isolate the approach from idle strolls in this single-mob plot.
                mob.setNoActionTime(100);
                mob.tick();
                var v = mob.getDeltaMovement();
                var tag = saveMob(world, mob);
                int now = world.getBlockState(crop).getValue(BlockStateProperties.AGE_7);
                dump.printf("hop %s %d %s %s %s %s %s %s %s %d %d %s%n", plot, t, mob.getX(), mob.getY(), mob.getZ(),
                    v.x, v.y, v.z, mob.getYRot(), now, tag.getIntOr("MoreCarrotTicks", -1), client.drain());
            }
            mob.discard();
        }
        for (boolean baby : new boolean[]{false, true}) {
            for (int trial = 0; trial < 128; trial++) {
                var mob = EntityTypes.RABBIT.create(world, EntitySpawnReason.NATURAL);
                mob.setPos(8.5, 80, 8.5);
                mob.setBaby(baby);
                world.addFreshEntity(mob);
                mob.hurtServer(world, world.damageSources().generic(), 40);
                var drops = world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, PLOT);
                var items = new java.util.TreeMap<String, Integer>();
                for (var drop : drops) {
                    items.merge(drop.getItem().getItem().toString(), drop.getItem().getCount(), Integer::sum);
                    drop.discard();
                }
                dump.printf("loot %b %s%n", baby, items.toString().replace(" ", ""));
                mob.discard();
            }
        }
        player.setPos(8.5, 80, 5.5);
        for (var item : List.of(Items.CARROT, Items.GOLDEN_CARROT, Items.DANDELION, Items.WHEAT)) {
            for (boolean baby : new boolean[]{false, true}) {
                var mob = EntityTypes.RABBIT.create(world, EntitySpawnReason.NATURAL);
                mob.setPos(8.5, 80, 3.5);
                mob.setBaby(baby);
                world.addFreshEntity(mob);
                player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(item));
                client.drain();
                player.interactOn(mob, InteractionHand.MAIN_HAND, Vec3.ZERO);
                dump.printf("feed %s %b %s %s %s %s %s %s %s %d %d %b %s%n", item, baby, mob.getBbWidth(), mob.getBbHeight(),
                    mob.getEyeHeight(), mob.getMaxHealth(), mob.getAttributeValue(Attributes.MOVEMENT_SPEED),
                    mob.getAttributeValue(Attributes.FOLLOW_RANGE), mob.getAttributeValue(Attributes.JUMP_STRENGTH),
                    mob.getAge(), saveMob(world, mob).getIntOr("InLove", 0), player.getMainHandItem().isEmpty(), client.drain());
                mob.discard();
            }
        }
        var parents = new ArrayList<net.minecraft.world.entity.animal.rabbit.Rabbit>();
        for (int coat : new int[]{1, 4, 0, 2, 3, 5, 99, 42}) {
            var mob = EntityTypes.RABBIT.create(world, EntitySpawnReason.COMMAND);
            mob.setPos(8.5, 80, 8.5);
            var saved = saveMob(world, mob);
            saved.putInt("RabbitType", coat);
            saved.putInt("MoreCarrotTicks", coat == 42 ? -12 : coat == 99 ? 12345 : 33);
            mob.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), saved));
            var tag = saveMob(world, mob);
            dump.printf("coat %d %d %d %s %s %s %d %d%n", coat, tag.getIntOr("RabbitType", -1),
                tag.getIntOr("MoreCarrotTicks", -1), waterData(mob), mob.getAttributeValue(Attributes.ATTACK_DAMAGE),
                mob.getAttributeValue(Attributes.ARMOR), mob.getMaxSpawnClusterSize(), EntityTypes.RABBIT.clientTrackingRange());
            parents.add(mob);
        }
        var counts = new int[6];
        for (int seed = 0; seed < 4096; seed++) {
            var parent = parents.getFirst();
            parent.getRandom().setSeed(seed * 7919L);
            world.getRandom().setSeed(seed * 3571L);
            var child = parent.getBreedOffspring(world, parents.get(1));
            counts[saveMob(world, child).getIntOr("RabbitType", -1)]++;
        }
        dump.print("offspring");
        for (int count : counts) dump.print(" " + count);
        dump.println();
        world.getServer().getPlayerList().remove(player);
    }

    static void batFlight(ServerLevel world) {
        for (int seed = 0; seed < 4; seed++) {
            var bat = EntityTypes.BAT.create(world, EntitySpawnReason.NATURAL);
            bat.setPos(8.5, 100, 8.5);
            bat.setResting(false);
            bat.setYRot(0);
            world.addFreshEntity(bat);
            bat.getRandom().setSeed(seed);
            for (int t = 0; t < 300; t++) {
                bat.tick();
                var v = bat.getDeltaMovement();
                dump.printf("fly %d %d %s %s %s %s %s %s %s%n", seed, t, bat.getX(), bat.getY(), bat.getZ(),
                    v.x, v.y, v.z, bat.getYRot());
            }
            bat.discard();
        }
    }

    static void bats(ServerLevel world) {
        var ceiling = new BlockPos(8, 81, 8);
        var slab = Blocks.STONE_SLAB.defaultBlockState();
        for (var state : List.of(Blocks.STONE.defaultBlockState(), Blocks.GLASS.defaultBlockState(),
                Blocks.ICE.defaultBlockState(), Blocks.OAK_LEAVES.defaultBlockState(), slab,
                slab.setValue(BlockStateProperties.SLAB_TYPE, SlabType.TOP),
                Blocks.REDSTONE_BLOCK.defaultBlockState(), Blocks.OBSERVER.defaultBlockState(), Blocks.HOPPER.defaultBlockState(),
                Blocks.OAK_FENCE.defaultBlockState(), Blocks.WATER.defaultBlockState(), Blocks.SOUL_SAND.defaultBlockState(),
                Blocks.SLIME_BLOCK.defaultBlockState(), Blocks.AIR.defaultBlockState())) {
            world.setBlockAndUpdate(ceiling, state);
            var bat = EntityTypes.BAT.create(world, EntitySpawnReason.NATURAL);
            bat.setPos(8.5, 80, 8.5);
            bat.setResting(true);
            world.addFreshEntity(bat);
            bat.tick();
            dump.printf("ceiling %d %s%n", Block.getId(state), bat.isResting());
            bat.discard();
        }
        for (String mode : List.of("noai", "dying", "riding")) for (double speed : new double[]{0, 0.002, 0.004}) {
            var bat = EntityTypes.BAT.create(world, EntitySpawnReason.NATURAL);
            bat.setPos(8.5, 80, 8.5);
            bat.setResting(false);
            world.addFreshEntity(bat);
            var pig = EntityTypes.PIG.create(world, EntitySpawnReason.NATURAL);
            if (mode.equals("noai")) bat.setNoAi(true);
            if (mode.equals("dying")) bat.setHealth(0);
            if (mode.equals("riding")) {
                pig.setPos(8.5, 80, 8.5);
                world.addFreshEntity(pig);
                if (!bat.startRiding(pig, true, false)) throw new IllegalStateException(mode);
            }
            bat.getRandom().setSeed(42);
            bat.setDeltaMovement(speed, -speed, speed);
            if (bat.isPassenger()) bat.rideTick();
            else bat.tick();
            var v = bat.getDeltaMovement();
            dump.printf("drift %s %s %s %s %s %s %s %s%n", mode, speed, bat.getX(), bat.getY(), bat.getZ(), v.x, v.y, v.z);
            bat.discard();
            pig.discard();
        }

        var client = new CombatClient() {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                    io.netty.channel.ChannelFutureListener listener, boolean flush) {
                if (packet instanceof net.minecraft.network.protocol.game.ClientboundLevelEventPacket e)
                    events.add("event:" + e.getType() + ":" + e.getPos().getX() + ":" + e.getPos().getY()
                        + ":" + e.getPos().getZ() + ":" + e.getData());
                else if (packet instanceof ClientboundSoundPacket p)
                    events.add(p.getSound().value().location().getPath());
                else if (packet instanceof net.minecraft.network.protocol.game.ClientboundSoundEntityPacket p)
                    events.add(p.getSound().value().location().getPath());
                else if (packet instanceof ClientboundBundlePacket b) b.subPackets().forEach(this::send);
            }
        };
        var player = client.join(world, "Listener");
        var roof = new BlockPos(8, 81, 8);
        for (String cause : List.of("roof", "player", "hit")) {
            world.setBlockAndUpdate(roof, Blocks.STONE.defaultBlockState());
            player.setPos(8.5, 80, 18.5);
            var bat = EntityTypes.BAT.create(world, EntitySpawnReason.NATURAL);
            bat.setPos(8.5, 80, 8.5);
            bat.finalizeSpawn(world, world.getCurrentDifficultyAt(roof), EntitySpawnReason.NATURAL, null);
            world.addFreshEntity(bat);
            dump.printf("stats %s %s %s %s %s %s %s %s%n", bat.getBbWidth(), bat.getBbHeight(), bat.getEyeHeight(),
                bat.getMaxSpawnClusterSize(), bat.isBaby(), bat.getHealth(), EntityTypes.BAT.clientTrackingRange(),
                bat.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO).consumesAction());
            bat.getRandom().setSeed(42);
            for (int t = 0; t < 5; t++) {
                client.events.clear();
                if (t == 1) player.setPos(8.5, 80, 12.5);
                if (t == 2) switch (cause) {
                    case "player" -> player.setPos(8.5, 80, 11.5);
                    case "roof" -> world.setBlockAndUpdate(roof, Blocks.AIR.defaultBlockState());
                    case "hit" -> bat.hurtServer(world, bat.damageSources().generic(), 1);
                }
                bat.tick();
                var nbt = saveMob(world, bat);
                dump.printf("frame %s %d %s %s %s %s %s %s %s %s %s %s%n", cause, t, bat.getX(), bat.getY(), bat.getZ(),
                    bat.getDeltaMovement().x, bat.getDeltaMovement().y, bat.getDeltaMovement().z,
                    nbt.getByteOr("BatFlags", (byte)-1), waterData(bat), bat.getHealth(), client.drain());
            }
            bat.hurtServer(world, bat.damageSources().playerAttack(player), 40);
            dump.printf("loot %d %d%n", world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, PLOT).size(),
                world.getEntitiesOfClass(net.minecraft.world.entity.ExperienceOrb.class, PLOT).size());
            bat.discard();
        }
        world.getServer().getPlayerList().remove(player);
    }

    static void awaitRoofLight(ServerLevel world) throws InterruptedException {
        var light = world.getChunkSource().getLightEngine();
        var ready = light.waitForPendingTasks(0, 0);
        for (int i = 0; i < 30000 && !ready.isDone(); i++) {
            light.tryScheduleUpdate();
            world.getChunkSource().pollTask();
            Thread.sleep(1);
        }
        if (!ready.isDone()) throw new IllegalStateException("Roof light did not settle");
    }

    static void batSpawns(ServerLevel world) throws InterruptedException {
        dump.printf("date %s %s%n", net.minecraft.util.SpecialDates.dayNow(), net.minecraft.util.SpecialDates.isHalloween());
        var attribute = net.minecraft.world.attribute.EnvironmentAttributes.NATURAL_MOB_SPAWNS;
        for (var biome : world.registryAccess().lookupOrThrow(Registries.BIOME).listElements().toList()) {
            var settings = biome.value().getAttributes().get(attribute);
            dump.printf("pack %s", biome.getRegisteredName());
            if (settings != null) {
                var lists = settings.applyModifier(net.minecraft.world.level.biome.MobSpawnSettings.EMPTY);
                for (var row : lists.getMobsToSpawn(MobCategory.AMBIENT).unwrap()) {
                    var spawn = row.value();
                    dump.printf(" %s %d %d %d", BuiltInRegistries.ENTITY_TYPE.getKey(spawn.type()), row.weight(),
                        spawn.count().minInclusive(), spawn.count().maxInclusive());
                }
            }
            dump.println();
        }
        for (int y : new int[]{-40, 0, 24, 58, 59, 60, 61, 62, 63, 64, 65}) for (int light = 0; light <= 8; light++) {
            var point = new BlockPos(8, y, 8);
            int brightness = light;
            var level = (ServerLevelAccessor) Proxy.newProxyInstance(ServerLevelAccessor.class.getClassLoader(),
                new Class<?>[]{ServerLevelAccessor.class}, (self, method, args) -> switch (method.getName()) {
                    case "getBlockState" -> point.below().equals(args[0]) ? Blocks.STONE.defaultBlockState() : Blocks.AIR.defaultBlockState();
                    case "getHeightmapPos" -> {
                        if (!args[0].toString().equals("WORLD_SURFACE")) throw new AssertionError(args[0]);
                        yield new BlockPos(8, 64, 8);
                    }
                    case "getMaxLocalRawBrightness", "getRawBrightness", "getBrightness" -> brightness;
                    default -> method.invoke(world, args);
                });
            for (var reason : List.of(EntitySpawnReason.NATURAL, EntitySpawnReason.SPAWNER)) {
                var rng = new LegacyRandomSource(1);
                long bits = 0;
                for (int i = 0; i < 64; i++)
                    if (SpawnPlacements.checkSpawnRules(EntityTypes.BAT, level, reason, point, rng)) bits |= 1L << i;
                dump.printf("roll %s %s %d %d %s %d %d%n", java.time.LocalDate.now(), reason, y, light,
                    SpawnPlacements.isSpawnPositionOk(EntityTypes.BAT, level, point), bits, rng.nextInt());
            }
        }

        cmd(world, "time set midnight");
        world.updateSkyBrightness();
        for (int x = 0; x < 16; x++) for (int z = 0; z < 16; z++)
            world.setBlockAndUpdate(new BlockPos(x, -58, z), Blocks.STONE.defaultBlockState());
        awaitRoofLight(world);
        var pos = new BlockPos(8, -60, 8);
        var rng = new LegacyRandomSource(1);
        long bits = 0;
        for (int i = 0; i < 64; i++)
            if (SpawnPlacements.checkSpawnRules(EntityTypes.BAT, world, EntitySpawnReason.NATURAL, pos, rng))
                bits |= 1L << i;
        dump.printf("night %d %d %d %d%n", world.getBrightness(LightLayer.SKY, pos), world.getSkyDarken(), bits, rng.nextInt());
    }

    static void slimes(ServerLevel world) {
        var server = world.getServer();
        server.setDifficulty(Difficulty.NORMAL, true);
        var source = server.createCommandSourceStack().withSuppressedOutput();
        for (int x = -8; x <= 8; x++) {
            for (int z = -8; z <= 8; z++) {
                slimeRolls(world, "plains", new BlockPos(x * 16 + 8, -60, z * 16 + 8), 15, 0, EntitySpawnReason.NATURAL);
            }
        }
        for (int x : new int[] {-1700000, -150, 150, 1700000}) {
            for (int z = -50; z <= 50; z++) {
                slimeRolls(world, "plains", new BlockPos(x * 16 + 8, 39, z * 16 + 8), 15, 0, EntitySpawnReason.NATURAL);
                slimeRolls(world, "plains", new BlockPos(z * 16 + 8, 39, x * 16 + 8), 15, 0, EntitySpawnReason.NATURAL);
            }
        }
        for (int phase = 0; phase < 8; phase++) {
            int time = 18000 + phase * 24000;
            server.getCommands().performPrefixedCommand(source, "time set " + time);
            world.environmentAttributes().invalidateTickCache();
            dump.println("moon " + time + " " + world.environmentAttributes().getDimensionValue(
                net.minecraft.world.attribute.EnvironmentAttributes.SURFACE_SLIME_SPAWN_CHANCE));
            for (String biome : List.of("swamp", "mangrove_swamp", "plains")) {
                for (int y : new int[] {39, 40, 50, 51, 64, 69, 70}) {
                    for (int light : new int[] {0, 4, 7, 8, 15}) {
                        slimeRolls(world, biome, new BlockPos(40, y, 8), light, time, EntitySpawnReason.NATURAL);
                    }
                }
            }
        }
        for (int y : new int[] {-60, 64, 100}) {
            slimeRolls(world, "plains", new BlockPos(8, y, 8), 15, 0, EntitySpawnReason.SPAWNER);
        }
        for (var difficulty : List.of(new net.minecraft.world.DifficultyInstance(Difficulty.NORMAL, 0, 0, 0),
                                        new net.minecraft.world.DifficultyInstance(Difficulty.HARD, 2000000, 4000000, 1))) {
            int[] sizes = new int[5];
            for (int i = 0; i < 1024; i++) {
                var mob = EntityTypes.SLIME.create(world, EntitySpawnReason.NATURAL);
                mob.finalizeSpawn(world, difficulty, EntitySpawnReason.NATURAL, null);
                sizes[mob.getSize()]++;
            }
            dump.printf("sizes %s %d %d %d%n", difficulty.getSpecialMultiplier(), sizes[1], sizes[2], sizes[4]);
        }
        for (int size : new int[] {1, 2, 4}) {
            var mob = EntityTypes.SLIME.create(world, EntitySpawnReason.NATURAL);
            mob.setSize(size, true);
            var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
            mob.save(output);
            dump.printf("stats %d %s %s %s %s%n", size, mob.getBbWidth(), mob.getEyeHeight(), mob.getMaxSpawnClusterSize(), output.buildResult());
        }
    }

    // Hold the floor, biome and light fixed, while vanilla supplies the world seed and clock.
    static void slimeRolls(ServerLevel world, String name, BlockPos point, int light, int time, EntitySpawnReason reason) {
        var key = ResourceKey.create(Registries.BIOME, Identifier.parse(name));
        var biome = world.registryAccess().lookupOrThrow(Registries.BIOME).getOrThrow(key);
        var probe = (ServerLevelAccessor) Proxy.newProxyInstance(ServerLevelAccessor.class.getClassLoader(),
            new Class<?>[] {net.minecraft.world.level.WorldGenLevel.class}, (self, method, values) -> {
                return switch (method.getName()) {
                    case "getBlockState" -> point.below().equals(values[0])
                        ? Blocks.GRASS_BLOCK.defaultBlockState() : Blocks.AIR.defaultBlockState();
                    case "getBiome" -> biome;
                    case "getMaxLocalRawBrightness" -> light;
                    default -> method.invoke(world, values);
                };
            });
        var rng = new LegacyRandomSource(1);
        int accepted = 0;
        for (int i = 0; i < 256; i++) {
            if (SpawnPlacements.checkSpawnRules(EntityTypes.SLIME, probe, reason, point, rng)) accepted++;
        }
        dump.printf("slime %s %s %d %d %d %d %d %d %d%n", reason, name, point.getX(), point.getY(),
            point.getZ(), light, time, accepted, rng.nextInt());
    }

    static void natural(ServerLevel world, String[] args) throws Exception {
        int anchors = Integer.parseInt(args[1]), spacing = Integer.parseInt(args[2]);
        int ticks = Integer.parseInt(args[3]), simulation = Integer.parseInt(args[4]);
        String scenario = args.length > 5 ? args[5] : "night";
        boolean sample = scenario.startsWith("sample-");
        boolean day = scenario.endsWith("day");
        var server = world.getServer();
        var rules = world.getGameRules();
        var chunks = world.getChunkSource();
        chunks.setViewDistance(10);
        chunks.setSimulationDistance(simulation);
        world.setRespawnData(RespawnData.of(Level.OVERWORLD, new BlockPos(-1024, 64, -1024), 0, 0));
        rules.set(GameRules.SPAWN_MOBS, false, server);
        rules.set(GameRules.SPAWN_PHANTOMS, false, server);
        rules.set(GameRules.SPAWN_PATROLS, false, server);
        rules.set(GameRules.SPAWN_WANDERING_TRADERS, false, server);
        rules.set(GameRules.ADVANCE_WEATHER, false, server);
        rules.set(GameRules.RANDOM_TICK_SPEED, 0, server);
        server.setDifficulty(scenario.equals("peaceful") ? Difficulty.PEACEFUL : Difficulty.NORMAL, true);
        world.setSpawnSettings(!scenario.equals("peaceful"));
        world.getRandom().setSeed(42);
        double anchorX = Double.parseDouble(System.getenv().getOrDefault("MOB_PROBE_ANCHOR_X", "8"));
        double anchorZ = Double.parseDouble(System.getenv().getOrDefault("MOB_PROBE_ANCHOR_Z", "8"));
        var origin = world.getChunk((int) anchorX >> 4, (int) anchorZ >> 4);
        int y = origin.getHeight(Heightmap.Types.WORLD_SURFACE, (int) anchorX, (int) anchorZ) + 1;
        var first = anchor(world, 0, anchorX, y, anchorZ, scenario.equals("spectator"));
        for (int i = 1; i < anchors; ++i) anchor(world, i, anchorX + spacing * i, y, anchorZ, false);
        // Load the inner chunks before observing the spawning cycle.
        for (var player : world.players()) {
            var centre = player.chunkPosition();
            for (int z = centre.z() - simulation; z <= centre.z() + simulation; ++z)
                for (int x = centre.x() - simulation; x <= centre.x() + simulation; ++x)
                    world.getChunk(x, z);
        }
        for (int t = 0; t < 40; ++t) world.tick(() -> true);
        if (!scenario.equals("disabled")) rules.set(GameRules.SPAWN_MOBS, true, server);
        if (scenario.equals("no-monsters")) rules.set(GameRules.SPAWN_MONSTERS, false, server);
        var source = server.createCommandSourceStack().withSuppressedOutput();
        server.getCommands().performPrefixedCommand(source, "time set " + (day ? "noon" : "midnight"));
        rules.set(GameRules.ADVANCE_TIME, false, server);
        dump.printf("anchor %s, scenario %s, surface %d, simulation %d%n", first.position(), scenario, y, simulation);
        dump.printf("ranges %d %d %d%n", NaturalSpawner.SPAWN_DISTANCE_CHUNK,
            NaturalSpawner.SPAWN_DISTANCE_BLOCK, NaturalSpawner.INSCRIBED_SQUARE_SPAWN_DISTANCE_CHUNK);
        for (var category : MobCategory.values()) {
            dump.printf("category %s %d %s %s %d %d%n", category, category.getMaxInstancesPerChunk(),
                category.isFriendly(), category.isPersistent(), category.getNoDespawnDistance(), category.getDespawnDistance());
        }
        var eligible = new ArrayList<LevelChunk>();
        chunks.chunkMap.collectSpawningChunks(eligible);
        dump.printf("eligible %d %s%n", eligible.size(), eligible.stream().map(c -> c.getPos().toString()).sorted().toList());
        if (scenario.equals("despawn")) {
            rules.set(GameRules.SPAWN_MOBS, false, server);
            world.updateSkyBrightness();
            despawn(world, first);
            return;
        }
        world.updateSkyBrightness();
        dark(world, new BlockPos((int) anchorX, y, (int) anchorZ));
        if (scenario.equals("powder")) {
            powder(world, new BlockPos(70, y, 7));
            return;
        }
        if (scenario.equals("passes")) {
            passes(world, new BlockPos(70, y, 7));
            return;
        }
        if (scenario.equals("aborts")) {
            aborts(world);
            return;
        }
        if (scenario.equals("caps")) {
            capLayouts(world, spacing);
            return;
        }
        if (scenario.equals("placement")) {
            placementTrace(world, first);
            return;
        }
        var known = new HashSet<Integer>();
        for (int t = 0; t < ticks; ++t) {
            if (sample && day) server.getWorldData().overworldData().setGameTime(399L + 400L * t);
            if (t == 0) {
                var stack = new ArrayDeque<String>();
                var seen = new HashSet<String>();
                var profile = (ProfilerFiller) Proxy.newProxyInstance(ProfilerFiller.class.getClassLoader(),
                    new Class<?>[] {ProfilerFiller.class}, (self, method, values) -> {
                        String name = method.getName();
                        if (name.equals("pop") || name.equals("popPush")) stack.removeLast();
                        if (name.equals("push") || name.equals("popPush")) {
                            var part = values[0];
                            stack.addLast(part instanceof Supplier<?> supplier ? supplier.get().toString() : part.toString());
                            String path = String.join("/", stack);
                            if (seen.add(path)) dump.println("phase " + path);
                        }
                        return null;
                    });
                try (var scope = Profiler.use(profile)) { world.tick(() -> true); }
            } else world.tick(() -> true);
            var state = chunks.getLastSpawnState();
            if (state != null && (t < 5 || t % 20 == 0))
                dump.printf("caps %d %d %s%n", world.getGameTime(), state.getSpawnableChunkCount(), state.getMobCategoryCounts());
            var spawned = new ArrayList<Mob>();
            for (Entity entity : world.getAllEntities()) {
                if (entity instanceof Mob mob && (sample || known.add(mob.getId()))) {
                    dump.printf("spawn %d %s %s %.2f %s %d %d%n", world.getGameTime(), mob.getType(),
                        mob.position(), first.distanceTo(mob), mob.isPersistenceRequired(), mob.tickCount,
                        world.getMaxLocalRawBrightness(mob.blockPosition()));
                    if (sample) spawned.add(mob);
                }
            }
            if (sample) {
                dump.printf("sample %d %d%n", world.getGameTime(), spawned.size());
                for (Mob mob : spawned) {
                    var held = BuiltInRegistries.ITEM.getKey(mob.getMainHandItem().getItem());
                    dump.printf("gear %s %s %s%n", mob.getType(), mob.isBaby(), held);
                    mob.discard();
                }
            }
        }
    }

    static void powder(ServerLevel world, BlockPos point) {
        var light = world.getChunkSource().getLightEngine();
        for (var cover : List.of(Blocks.AIR, Blocks.STONE, Blocks.POWDER_SNOW)) {
            var pos = cover == Blocks.STONE ? point.above(2) : point.above();
            world.setBlockAndUpdate(pos, cover.defaultBlockState());
            var ready = light.waitForPendingTasks(pos.getX() >> 4, pos.getZ() >> 4);
            for (int attempt = 0; attempt < 2000 && !ready.isDone(); ++attempt) {
                light.tryScheduleUpdate();
                world.getChunkSource().pollTask();
                java.util.concurrent.locks.LockSupport.parkNanos(1_000_000L);
            }
            if (!ready.isDone()) throw new IllegalStateException("Powder snow light did not settle");
            int accepted = 0;
            var random = new LegacyRandomSource(1);
            for (int i = 0; i < 1_000; ++i) {
                if (SpawnPlacements.isSpawnPositionOk(EntityTypes.STRAY, world, point)
                    && SpawnPlacements.checkSpawnRules(EntityTypes.STRAY, world, EntitySpawnReason.NATURAL, point, random)) ++accepted;
            }
            dump.printf("powder-actual %s %s %d %d %s %s %d%n", cover, ready.isDone(),
                world.getBrightness(LightLayer.SKY, point), world.getBrightness(LightLayer.SKY, point.above()),
                world.canSeeSky(point), world.canSeeSky(point.above()), accepted);
            world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
        }
    }

    static void discardPlotEntities(ServerLevel world) {
        var old = new ArrayList<Entity>();
        for (var entity : world.getAllEntities()) if (!(entity instanceof ServerPlayer)) old.add(entity);
        old.forEach(Entity::discard);
    }

    static void passes(ServerLevel world, BlockPos point) throws Exception {
        var field = Level.class.getDeclaredField("random");
        field.setAccessible(true);
        var rng = new LegacyRandomSource(0);
        var draws = new StringBuilder();
        var trace = (RandomSource) Proxy.newProxyInstance(RandomSource.class.getClassLoader(),
            new Class<?>[] {RandomSource.class}, (self, method, values) -> {
                if (method.isDefault()) return java.lang.reflect.InvocationHandler.invokeDefault(self, method, values);
                draws.append(method.getName().substring(4, 5));
                if (values != null) draws.append(values[0]);
                return method.invoke(rng, values);
            });
        field.set(world, trace);
        var species = new java.util.LinkedHashSet<net.minecraft.world.entity.EntityType<?>>();
        for (var biome : world.registryAccess().lookupOrThrow(Registries.BIOME).listElements().toList()) {
            var settings = biome.value().getAttributes().get(net.minecraft.world.attribute.EnvironmentAttributes.NATURAL_MOB_SPAWNS);
            if (settings == null) continue;
            var lists = settings.applyModifier(net.minecraft.world.level.biome.MobSpawnSettings.EMPTY);
            for (var category : MobCategory.values())
                for (var row : lists.getMobsToSpawn(category).unwrap()) species.add(row.value().type());
        }
        species.addAll(List.of(EntityTypes.PILLAGER, EntityTypes.BLAZE, EntityTypes.WITHER_SKELETON));
        boolean regional = System.getenv("GLOWBERRY_REGIONAL_SETUP") != null;
        if (regional) {
            for (var type : BuiltInRegistries.ENTITY_TYPE) {
                var entity = type.create(world, EntitySpawnReason.NATURAL);
                if (entity instanceof Mob) species.add(type);
                if (entity != null) entity.discard();
            }
        }
        for (int plot = 0; plot < (regional ? 11 : 1); plot++) {
            int setupSeeds = !regional ? 8 : plot == 1 ? 150 : 32;
            // The final plot includes a full diamond upgrade from seed 6809.
            long seedBase = !regional ? 0 : plot == 1 ? 900 : plot == 10 ? 6800 : 2000 + plot * 32;
            if (regional) {
                int time = 18000 + (plot < 2 ? 0 : (62 + plot) * 24000);
                int inhabited = plot == 0 ? 0 : plot == 1 || plot == 10 ? 3600000 : (plot - 2) * 500000;
                world.getServer().getCommands().performPrefixedCommand(world.getServer().createCommandSourceStack().withSuppressedOutput(), "time set " + time);
                world.getChunk(point).setInhabitedTime(inhabited);
                dump.printf("region %d %d%n", time, inhabited);
            }
            for (var difficulty : List.of(Difficulty.EASY, Difficulty.HARD, Difficulty.NORMAL)) {
                world.getServer().setDifficulty(difficulty, true);
                for (var type : species) for (int seed = 0; seed < setupSeeds; seed++) {
                    net.minecraft.world.entity.SpawnGroupData group = null;
                    for (int member = 0; member < 2; member++) {
                        var sample = (Mob)type.create(world, EntitySpawnReason.NATURAL);
                        sample.setPos(Vec3.atBottomCenterOf(point));
                        sample.getRandom().setSeed(100 + seed + seedBase);
                        rng.setSeed((seed + seedBase) * 7919L);
                        draws.setLength(0);
                        group = sample.finalizeSpawn(world, world.getCurrentDifficultyAt(point), EntitySpawnReason.NATURAL, group);
                        dump.printf("setup %s %s %d %d %s %s %s %s %d %s %s%n", difficulty, BuiltInRegistries.ENTITY_TYPE.getKey(type),
                            (seed + seedBase) * 7919L, member, sample.isBaby(), sample.isLeftHanded(), sample.canPickUpLoot(),
                            BuiltInRegistries.ITEM.getKey(sample.getMainHandItem().getItem()), rng.nextInt(),
                            sample.getAttributeValue(Attributes.FOLLOW_RANGE) / sample.getAttributeBaseValue(Attributes.FOLLOW_RANGE) - 1, draws);
                        var gear = new StringBuilder();
                        for (var slot : net.minecraft.world.entity.EquipmentSlot.values()) {
                            var stack = sample.getItemBySlot(slot);
                            if (stack.isEmpty()) continue;
                            gear.append(slot.getName()).append('=').append(BuiltInRegistries.ITEM.getKey(stack.getItem()));
                            var ench = stack.get(net.minecraft.core.component.DataComponents.ENCHANTMENTS);
                            if (ench != null) for (var e : ench.entrySet()) gear.append('+').append(e.getKey().getRegisteredName()).append(':').append(e.getIntValue());
                            gear.append(';');
                        }
                        boolean doors = switch (BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath()) {
                            case "zombie", "zombie_villager", "husk", "frostbite", "drowned", "zombified_piglin" ->
                                saveMob(world, sample).getBooleanOr("CanBreakDoors", false);
                            default -> false;
                        };
                        dump.printf("gear-setup %s %s %d %d %s %s%n", difficulty, BuiltInRegistries.ENTITY_TYPE.getKey(type),
                            (seed + seedBase) * 7919L, member, gear.length() == 0 ? "-" : gear, doors);
                        dump.printf("attr-setup %s %s %d %d health=%s effects=%s", difficulty,
                            BuiltInRegistries.ENTITY_TYPE.getKey(type), (seed + seedBase) * 7919L, member,
                            sample.getHealth(), effects(sample.getActiveEffects()));
                        for (var attribute : List.of(Attributes.MAX_HEALTH, Attributes.FOLLOW_RANGE,
                                Attributes.KNOCKBACK_RESISTANCE, Attributes.SPAWN_REINFORCEMENTS_CHANCE, Attributes.MOVEMENT_SPEED)) {
                            var value = sample.getAttribute(attribute);
                            dump.printf(" %s=%s", attribute.getRegisteredName(), value == null ? "-" : value.getValue());
                        }
                        dump.println();
                        sample.discard();
                    }
                }
            }
        }
        field.set(world, rng);
        if (regional) return;
        for (var biome : List.of("plains", "birch_forest", "soul_sand_valley", "warped_forest", "river", "lush_caves")) {
            paintBiome(world, biome);
            if (biome.equals("river")) {
                var src = world.getServer().createCommandSourceStack().withSuppressedOutput();
                world.getServer().getCommands().performPrefixedCommand(src, "fill 16 -61 -48 127 -61 63 clay");
                world.getServer().getCommands().performPrefixedCommand(src, "fill 16 -60 -48 127 -59 63 water");
            }
            dump.printf("plot %s%n", world.getBiome(point).getRegisteredName());
            for (var category : MobCategory.values()) {
                if (category == MobCategory.MISC) continue;
                spawnPasses(world, category, rng, category == MobCategory.MONSTER && !biome.equals("river") && !biome.equals("lush_caves") ? 400 : 64);
            }
        }
    }

    static void paintBiome(ServerLevel world, String biome) {
        var src = world.getServer().createCommandSourceStack().withSuppressedOutput();
        for (int cx = 1; cx <= 7; cx++) for (int cz = -3; cz <= 3; cz++)
            world.getServer().getCommands().performPrefixedCommand(src, "fillbiome " + (cx * 16) + " -64 " + (cz * 16)
                + " " + (cx * 16 + 15) + " -33 " + (cz * 16 + 15) + " " + biome);
    }

    /** Every pack of every biome over ground that changes from one block to the next, so most of them fail part way. */
    static void aborts(ServerLevel world) throws Exception {
        var field = Level.class.getDeclaredField("random");
        field.setAccessible(true);
        var rng = new LegacyRandomSource(0);
        field.set(world, rng);
        for (int x = 16; x < 128; x++) for (int z = -48; z < 64; z++) {
            var at = new BlockPos(x, -61, z);
            switch (Math.floorMod(x * 3 + z * 5, 7)) {
                case 0, 1 -> {
                    world.setBlock(at, Blocks.WATER.defaultBlockState(), 2);
                    world.setBlock(at.above(), Blocks.WATER.defaultBlockState(), 2);
                }
                case 2 -> world.setBlock(at.above(), Blocks.GLASS.defaultBlockState(), 2);
                case 3 -> world.setBlock(at, Blocks.SAND.defaultBlockState(), 2);
                default -> {}
            }
        }
        for (var biome : world.registryAccess().lookupOrThrow(Registries.BIOME).listElements().toList()) {
            var settings = biome.value().getAttributes().get(net.minecraft.world.attribute.EnvironmentAttributes.NATURAL_MOB_SPAWNS);
            if (settings == null) continue;
            var lists = settings.applyModifier(net.minecraft.world.level.biome.MobSpawnSettings.EMPTY);
            paintBiome(world, biome.getRegisteredName());
            dump.printf("plot %s mosaic%n", biome.getRegisteredName());
            for (var category : MobCategory.values())
                if (category != MobCategory.MISC && !lists.getMobsToSpawn(category).isEmpty()) spawnPasses(world, category, rng, 48);
        }
        footing(world, rng);
    }

    /** Mobs on each floor they may stand on, as the sky goes dark. */
    static void footing(ServerLevel world, RandomSource rng) throws Exception {
        var source = world.getServer().createCommandSourceStack().withSuppressedOutput();
        for (var plot : new String[] {"desert sand", "snowy_plains snow_block", "snowy_slopes stone", "snowy_slopes grass_block",
                "grove coarse_dirt", "taiga podzol", "swamp grass_block", "mangrove_swamp mud", "mushroom_fields mycelium",
                "windswept_hills gravel", "beach sand", "sparse_jungle oak_leaves", "sparse_jungle oak_log", "frozen_ocean ice",
                "nether_wastes netherrack", "crimson_forest crimson_nylium"}) {
            var f = plot.split(" ");
            var floor = BuiltInRegistries.BLOCK.getValue(net.minecraft.resources.Identifier.withDefaultNamespace(f[1])).defaultBlockState();
            for (int x = 16; x < 128; x++) for (int z = -48; z < 64; z++) {
                world.setBlock(new BlockPos(x, -60, z), Blocks.AIR.defaultBlockState(), 2);
                world.setBlock(new BlockPos(x, -61, z), floor, 2);
            }
            paintBiome(world, "minecraft:" + f[0]);
            int last = -1;
            for (int time = 11800; time < 14000; time += 20) {
                world.getServer().getCommands().performPrefixedCommand(source, "time set " + time);
                world.updateSkyBrightness();
                int shade = world.getSkyDarken();
                if (shade == last) continue;
                last = shade;
                dump.printf("plot minecraft:%s footing %s %d%n", f[0], f[1], shade);
                var nether = f[0].startsWith("nether") || f[0].startsWith("crimson");
                spawnPasses(world, nether ? MobCategory.MONSTER : MobCategory.CREATURE, rng, 12);
            }
        }
    }

    /** What one chunk's attempts at a category look at and place, and the draw that comes after them. */
    static void spawnPasses(ServerLevel world, MobCategory category, RandomSource rng, int trials) throws Exception {
        var chunk = world.getChunk(4, 0);
        var stateClass = Class.forName("net.minecraft.world.level.NaturalSpawner$SpawnState");
        var can = stateClass.getDeclaredMethod("canSpawn", net.minecraft.world.entity.EntityType.class, Level.class, BlockPos.class,
            net.minecraft.world.level.chunk.ChunkAccess.class);
        can.setAccessible(true);
        var after = stateClass.getDeclaredMethod("afterSpawn", Mob.class, net.minecraft.world.level.chunk.ChunkAccess.class);
        after.setAccessible(true);
        NaturalSpawner.ChunkGetter all = (pos, consume) -> {
            var c = world.getChunkSource().getChunkNow(ChunkPos.getX(pos), ChunkPos.getZ(pos));
            if (c != null) consume.accept(c);
        };
        for (int seed = 0; seed < trials; seed++) {
            discardPlotEntities(world);
            var state = NaturalSpawner.createState(289, world, all,
                new LocalMobCapCalculator(world.getChunkSource().chunkMap));
            rng.setSeed(seed);
            dump.printf("pass %d %d%n", category.ordinal(), seed);
            NaturalSpawner.spawnCategoryForChunk(category, world, chunk,
                (type, level, pos, c) -> {
                    try {
                        boolean ok = (boolean) can.invoke(state, type, level, pos, c);
                        dump.printf("candidate %s %d %d %d %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(type),
                            pos.getX(), pos.getY(), pos.getZ(), ok);
                        return ok;
                    } catch (Exception ex) { throw new RuntimeException(ex); }
                }, (spawned, c) -> {
                    try { after.invoke(state, spawned, c); } catch (Exception ex) { throw new RuntimeException(ex); }
                    dump.printf("placed %s %s %s %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(spawned.getType()),
                        spawned.getX(), spawned.getY(), spawned.getZ());
                });
            dump.printf("next %d%n", rng.nextInt());
        }
    }

    static void capLayouts(ServerLevel world, int spacing) throws Exception {
        var chunks = world.getChunkSource();
        int area = chunks.getLastSpawnState().getSpawnableChunkCount();
        var rng = new LegacyRandomSource(0);
        var field = Level.class.getDeclaredField("random");
        field.setAccessible(true);
        field.set(world, rng);
        for (var type : List.of(EntityTypes.ZOMBIE, EntityTypes.PIG, EntityTypes.BAT, EntityTypes.AXOLOTL,
                EntityTypes.GLOW_SQUID, EntityTypes.SQUID, EntityTypes.COD)) {
            var category = type.getCategory();
            int local = category.getMaxInstancesPerChunk();
            int global = local * area / 289;
            for (int count : new int[] {local - 1, local, global - 1, global}) {
                for (int target : new int[] {2, 5, 8}) {
                    discardPlotEntities(world);
                    for (int i = 0; i < count; i++) {
                        var existing = type.create(world, EntitySpawnReason.COMMAND);
                        existing.setPos(8, -60, 8);
                        world.addFreshEntity(existing);
                    }
                    var caps = new LocalMobCapCalculator(chunks.chunkMap);
                    var state = NaturalSpawner.createState(area, world, (key, accept) ->
                        accept.accept(world.getChunk(ChunkPos.getX(key), ChunkPos.getZ(key))), caps);
                    var chunk = world.getChunk(target, 0);
                    boolean open = NaturalSpawner.getFilteredSpawningCategories(state, true, true).contains(category);
                    boolean near = caps.canSpawn(category, chunk.getPos());
                    rng.setSeed(0);
                    if (open) NaturalSpawner.spawnForChunk(world, chunk, state, List.of(category));
                    dump.printf("layout %d %d %s %d %d %d %s %s %d %d%n", spacing, area,
                        BuiltInRegistries.ENTITY_TYPE.getKey(type), category.ordinal(), count, target, open, near,
                        state.getMobCategoryCounts().getInt(category) - count, rng.nextInt());
                }
            }
        }
    }

    static void placementTrace(ServerLevel world, ServerPlayer player) throws Exception {
        var local = new LocalMobCapCalculator(world.getChunkSource().chunkMap);
        var chunk = world.getChunk(4, 0);
        NaturalSpawner.ChunkGetter loaded = (pos, consume) -> {
            if (pos == chunk.getPos().pack()) consume.accept(chunk);
        };
        for (var type : BuiltInRegistries.ENTITY_TYPE) {
            var category = type.getCategory();
            if (category != MobCategory.MISC) {
                var mob = type.create(world, EntitySpawnReason.COMMAND);
                dump.printf("type %s %s %s %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(type),
                    category.getSerializedName(), mob instanceof Mob m ? m.getMaxSpawnClusterSize() : "-",
                    type.canSpawnFarFromPlayer());
            }
        }
        var point = new BlockPos(70, chunk.getHeight(Heightmap.Types.WORLD_SURFACE, 70, 7) + 1, 7);
        dump.printf("ground %s %s %s%n", point, world.getBlockState(point.below()), world.getBiome(point).getRegisteredName());
        for (String kind : new String[] {"plain", "named", "persistent", "leashed", "riding"}) {
            var mob = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
            mob.setPos(Vec3.atBottomCenterOf(point));
            if (kind.equals("named")) mob.setCustomName(Component.literal("Probe"));
            if (kind.equals("persistent")) mob.setPersistenceRequired();
            if (kind.equals("leashed")) mob.setLeashedTo(player, false);
            world.addFreshEntity(mob);
            Mob mount = null;
            if (kind.equals("riding")) {
                mount = EntityTypes.CHICKEN.create(world, EntitySpawnReason.COMMAND);
                mount.setPos(mob.position());
                world.addFreshEntity(mount);
                if (!mob.startRiding(mount, true, false)) throw new IllegalStateException("Could not mount chicken");
            }
            var state = NaturalSpawner.createState(289, world, loaded, local);
            dump.printf("counted %s %s %s%n", kind, mob.isPersistenceRequired(), state.getMobCategoryCounts());
            mob.discard();
            if (mount != null) mount.discard();
        }
        var mob = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
        mob.setPos(Vec3.atBottomCenterOf(point));
        world.addFreshEntity(mob);
        for (int n : new int[] {0, 1, 4, 5, 288, 289, 290}) {
            var state = NaturalSpawner.createState(n, world, loaded, local);
            dump.printf("filter %d %s %s%n", n, NaturalSpawner.getFilteredSpawningCategories(state, true, true),
                NaturalSpawner.getFilteredSpawningCategories(state, true, false));
        }
        mob.discard();
        var localOnly = new LocalMobCapCalculator(world.getChunkSource().chunkMap);
        for (int i = 0; i < 70; ++i) localOnly.addMob(chunk.getPos(), MobCategory.MONSTER);
        dump.printf("local-cap %s %s%n", chunk.getPos(), localOnly.canSpawn(MobCategory.MONSTER, chunk.getPos()));

        var field = Level.class.getDeclaredField("random");
        field.setAccessible(true);
        var rng = new LegacyRandomSource(16);
        var trace = (RandomSource) Proxy.newProxyInstance(RandomSource.class.getClassLoader(),
            new Class<?>[] {RandomSource.class}, (self, method, values) -> {
                if (method.isDefault()) return java.lang.reflect.InvocationHandler.invokeDefault(self, method, values);
                var result = method.invoke(rng, values);
                dump.println("draw " + method.getName() + " " + java.util.Arrays.toString(values) + " -> " + result);
                return result;
            });
        field.set(world, trace);
        for (int seed = 15; seed < 21; ++seed) {
            rng.setSeed(seed);
            dump.printf("attempt %d %s%n", seed, point);
            NaturalSpawner.spawnCategoryForPosition(MobCategory.MONSTER, world, chunk, point,
                (type, level, pos, origin) -> {
                    dump.printf("candidate %s %s%n", type, pos);
                    return true;
                }, (placed, origin) -> dump.printf("placed %s %s%n", placed.getType(), placed.position()));
        }
        for (int seed : new int[] {1, 2, 3, 4, 5, 385}) {
            rng.setSeed(seed);
            dump.printf("column %d%n", seed);
            NaturalSpawner.spawnCategoryForChunk(MobCategory.MONSTER, world, chunk,
                (type, level, pos, original) -> {
                    dump.printf("column-candidate %s %s%n", type, pos);
                    return false;
                }, (placed, original) -> {});

        }
        for (int seed = 0; seed < 32; seed++) {
            rng.setSeed(seed);
            NaturalSpawner.spawnCategoryForChunk(MobCategory.AMBIENT, world, chunk,
                (type, level, pos, original) -> false, (placed, original) -> {
                    throw new AssertionError("Rejected ambient candidate was placed");
                });
            dump.printf("ambient-abort %d %d%n", seed, rng.nextInt());
        }
        int[] floats = {0};
        var scripted = (RandomSource) Proxy.newProxyInstance(RandomSource.class.getClassLoader(),
            new Class<?>[] {RandomSource.class}, (self, method, values) -> {
                if (method.isDefault()) return java.lang.reflect.InvocationHandler.invokeDefault(self, method, values);
                if (method.getName().equals("nextFloat")) {
                    ++floats[0];
                    return 0.5f;
                }
                if (method.getName().equals("nextInt")) return switch ((int) values[0]) {
                    case 515 -> 100;
                    case 32 -> 31;
                    case 8 -> 7;
                    default -> 0;
                };
                return method.invoke(rng, values);
            });
        field.set(world, scripted);
        for (var start : List.of(Blocks.AIR, Blocks.STONE, Blocks.GLASS, Blocks.POWDER_SNOW)) {
            world.setBlockAndUpdate(point, start.defaultBlockState());
            floats[0] = 0;
            NaturalSpawner.spawnCategoryForPosition(MobCategory.MONSTER, world, chunk, point,
                (type, level, pos, original) -> false, (placed, original) -> {});
            dump.printf("column-start %s %d%n", start, floats[0]);
        }
        world.setBlockAndUpdate(point, Blocks.AIR.defaultBlockState());
        var savedPosition = player.position();
        for (double distance : new double[] {23.5, 24, 24.5, 127.5, 128, 128.5}) {
            player.setPos(Vec3.atBottomCenterOf(point).add(-distance, 0, 0));
            int[] hits = {0};
            NaturalSpawner.spawnCategoryForPosition(MobCategory.MONSTER, world, chunk, point,
                (type, level, pos, original) -> { ++hits[0]; return false; }, (placed, original) -> {});
            dump.printf("distance %.1f %d%n", distance, hits[0]);
        }
        player.setPos(savedPosition);
        var respawn = world.getRespawnData();
        for (int dx : new int[] {23, 24, 25}) {
            world.setRespawnData(RespawnData.of(Level.OVERWORLD, point.offset(-dx, 0, 0), 0, 0));
            int[] hits = {0};
            NaturalSpawner.spawnCategoryForPosition(MobCategory.MONSTER, world, chunk, point,
                (type, level, pos, original) -> { ++hits[0]; return false; }, (placed, original) -> {});
            dump.printf("world-spawn-distance %d %d%n", dx, hits[0]);
        }
        world.setRespawnData(respawn);
        structureSpawns(world, chunk, point);
        var top = point.atY(world.getMaxY() + 1);
        world.setBlockAndUpdate(top.below(), Blocks.STONE.defaultBlockState());
        player.setPos(Vec3.atBottomCenterOf(top).add(-60, 0, 0));
        int[] hits = {0};
        NaturalSpawner.spawnCategoryForPosition(MobCategory.MONSTER, world, chunk, top,
            (type, level, pos, original) -> { ++hits[0]; return false; }, (placed, original) -> {});
        dump.printf("above-build-height %d %d%n", top.getY(), hits[0]);
        player.setPos(savedPosition);
        field.set(world, rng);
        var source = world.getServer().createCommandSourceStack().withSuppressedOutput();
        for (int time : new int[] {6000, 11910, 12000, 12500, 13000, 13500, 18000, 22500, 23000}) {
            world.getServer().getCommands().performPrefixedCommand(source, "time set " + time);
            world.updateSkyBrightness();
            dump.printf("shade %d %d%n", time, world.getSkyDarken());
        }
        var gameRules = world.getGameRules();
        gameRules.set(GameRules.SPAWN_MOBS, false, world.getServer());
        gameRules.set(GameRules.ADVANCE_WEATHER, true, world.getServer());
        for (String weather : new String[] {"clear", "rain", "thunder"}) {
            world.getServer().getCommands().performPrefixedCommand(source, "weather " + weather);
            for (int i = 0; i < 120; ++i) world.tick(() -> true);
            for (int time : new int[] {6000, 12500, 18000}) {
                world.getServer().getCommands().performPrefixedCommand(source, "time set " + time);
                world.updateSkyBrightness();
                dump.printf("weather %s %d %.2f %.2f %d %s%n", weather, time,
                    world.getRainLevel(1), world.getThunderLevel(1), world.getSkyDarken(), world.isThundering());
                dark(world, point);
            }
        }
        var supported = List.of(EntityTypes.PIG, EntityTypes.COW, EntityTypes.SHEEP, EntityTypes.CHICKEN,
            EntityTypes.ZOMBIE, EntityTypes.CREEPER, EntityTypes.SKELETON, EntityTypes.STRAY);
        int checked = 0, differing = 0;
        for (var state : Block.BLOCK_STATE_REGISTRY) {
            var empty = EmptyBlockGetter.INSTANCE;
            var fluid = state.getFluidState();
            boolean ground = state.isValidSpawn(empty, BlockPos.ZERO, EntityTypes.ZOMBIE);
            boolean space = NaturalSpawner.isValidEmptySpawnBlock(empty, BlockPos.ZERO, state, fluid, EntityTypes.ZOMBIE);
            for (var type : supported) {
                ++checked;
                boolean sameGround = ground == state.isValidSpawn(empty, BlockPos.ZERO, type);
                boolean sameSpace = space == NaturalSpawner.isValidEmptySpawnBlock(empty, BlockPos.ZERO, state, fluid, type);
                if (!sameGround || !sameSpace) {
                    ++differing;
                    dump.printf("block-state-exception %s %s %s %s%n", type, state, sameGround, sameSpace);
                }
            }
        }
        dump.printf("block-state-agreement %d %d%n", checked, differing);
        for (var ground : List.of(Blocks.GRASS_BLOCK, Blocks.STONE, Blocks.GLASS, Blocks.OAK_LEAVES,
            Blocks.BEDROCK, Blocks.SLIME_BLOCK, Blocks.STONE_SLAB, Blocks.ICE)) {
            for (int light : new int[] {0, 7, 8, 9, 15}) {
                var probe = (ServerLevelAccessor) Proxy.newProxyInstance(ServerLevelAccessor.class.getClassLoader(),
                    new Class<?>[] {ServerLevelAccessor.class}, (self, method, values) -> {
                        var name = method.getName();
                        if (name.equals("getBlockState")) return point.below().equals(values[0])
                            ? ground.defaultBlockState() : Blocks.AIR.defaultBlockState();
                        if (name.equals("getBrightness")) return values[0] == LightLayer.SKY ? light : 0;
                        if (name.equals("getSkyDarken")) return 11;
                        if (name.equals("getMaxLocalRawBrightness") || name.equals("getEffectiveSkyBrightness")) {
                            dump.printf("query %s %s%n", name, java.util.Arrays.toString(values));
                            return light;
                        }
                        if (method.isDefault()) return java.lang.reflect.InvocationHandler.invokeDefault(self, method, values);
                        return method.invoke(world, values);
                    });
                dump.printf("ground-light %s %d pig %s %s zombie %s%n", ground, light,
                    SpawnPlacements.isSpawnPositionOk(EntityTypes.PIG, probe, point),
                    SpawnPlacements.checkSpawnRules(EntityTypes.PIG, probe, EntitySpawnReason.NATURAL, point, rng),
                    SpawnPlacements.isSpawnPositionOk(EntityTypes.ZOMBIE, probe, point));
                if (light == 0) {
                    for (var type : supported)
                        dump.printf("ground-type %s %s %s%n", ground, BuiltInRegistries.ENTITY_TYPE.getKey(type),
                            SpawnPlacements.isSpawnPositionOk(type, probe, point));
                }
            }
        }
        for (boolean sky : new boolean[] {false, true}) {
            for (int powder : new int[] {0, 1, 2}) {
                var probe = (ServerLevelAccessor) Proxy.newProxyInstance(ServerLevelAccessor.class.getClassLoader(),
                    new Class<?>[] {ServerLevelAccessor.class}, (self, method, values) -> {
                        return switch (method.getName()) {
                            case "getBlockState" -> {
                                int dy = ((BlockPos) values[0]).getY() - point.getY();
                                yield (dy < 0 ? Blocks.GRASS_BLOCK : dy < powder ? Blocks.POWDER_SNOW : Blocks.AIR)
                                    .defaultBlockState();
                            }
                            case "canSeeSky" -> {
                                dump.printf("sky-query %d%n", ((BlockPos) values[0]).getY() - point.getY());
                                yield sky;
                            }
                            case "getBrightness", "getMaxLocalRawBrightness", "getEffectiveSkyBrightness" -> 0;
                            default -> method.isDefault()
                                ? java.lang.reflect.InvocationHandler.invokeDefault(self, method, values)
                                : method.invoke(world, values);
                        };
                    });
                dump.printf("stray-cover %s %d %s %s%n", sky, powder,
                    SpawnPlacements.isSpawnPositionOk(EntityTypes.STRAY, probe, point),
                    SpawnPlacements.checkSpawnRules(EntityTypes.STRAY, probe, EntitySpawnReason.NATURAL, point, rng));
            }
        }
        var oldMobs = new ArrayList<Mob>();
        for (var entity : world.getAllEntities()) if (entity instanceof Mob oldMob) oldMobs.add(oldMob);
        oldMobs.forEach(Mob::discard);
        var existing = EntityTypes.COW.create(world, EntitySpawnReason.COMMAND);
        existing.setPos(Vec3.atBottomCenterOf(point));
        var zombie = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.NATURAL);
        zombie.setPos(existing.position());
        boolean empty = zombie.checkSpawnObstruction(world);
        world.addFreshEntity(existing);
        dump.printf("entity-obstruction %s %s%n", empty, zombie.checkSpawnObstruction(world));
        existing.discard();

        var second = anchor(world, 1, 264, player.getY(), player.getZ(), false);
        var origin = world.getChunk(7, 0);
        var landing = world.getChunk(9, 0);
        for (int i = 0; i < 40; ++i) world.tick(() -> true);
        var twoCaps = new LocalMobCapCalculator(world.getChunkSource().chunkMap);
        for (int i = 0; i < 69; ++i) {
            twoCaps.addMob(origin.getPos(), MobCategory.MONSTER);
            twoCaps.addMob(landing.getPos(), MobCategory.MONSTER);
        }
        var twoPlayerState = NaturalSpawner.createState(578, world, loaded, twoCaps);
        var recordSpawn = twoPlayerState.getClass().getDeclaredMethod("afterSpawn", Mob.class,
            net.minecraft.world.level.chunk.ChunkAccess.class);
        recordSpawn.setAccessible(true);
        zombie.setPos(145.5, player.getY(), player.getZ());
        dump.printf("before-cross-chunk-cap %s %s%n", twoCaps.canSpawn(MobCategory.MONSTER, origin.getPos()),
            twoCaps.canSpawn(MobCategory.MONSTER, landing.getPos()));
        recordSpawn.invoke(twoPlayerState, zombie, origin);
        dump.printf("cross-chunk-cap %s %s%n", twoCaps.canSpawn(MobCategory.MONSTER, origin.getPos()),
            twoCaps.canSpawn(MobCategory.MONSTER, landing.getPos()));
        second.discard();
    }

    static void structureSpawns(ServerLevel world, LevelChunk chunk, BlockPos point) {
        var registry = world.registryAccess().lookupOrThrow(Registries.STRUCTURE);
        for (var name : List.of("minecraft:trial_chambers", "minecraft:swamp_hut", "minecraft:pillager_outpost")) {
            var structure = registry.getOrThrow(ResourceKey.create(Registries.STRUCTURE, Identifier.parse(name))).value();
            var box = new BoundingBox(point.getX() - 1, point.getY() - 1, point.getZ() - 1,
                point.getX() + 1, point.getY() + 1, point.getZ() + 1);
            var piece = new StructurePiece(StructurePieceType.JIGSAW, 0, box) {
                @Override protected void addAdditionalSaveData(StructurePieceSerializationContext context, CompoundTag tag) {}
                @Override public void postProcess(net.minecraft.world.level.WorldGenLevel level,
                    net.minecraft.world.level.StructureManager manager, net.minecraft.world.level.chunk.ChunkGenerator generator,
                    RandomSource random, BoundingBox area, ChunkPos chunk, BlockPos pivot) {}
            };
            chunk.setStartForStructure(structure, new StructureStart(structure, chunk.getPos(), 0, new PiecesContainer(List.of(piece))));
            chunk.addReferenceForStructure(structure, chunk.getPos().pack());
            for (int dx : new int[] {0, 3}) {
                var types = new java.util.TreeSet<String>();
                NaturalSpawner.spawnCategoryForPosition(MobCategory.MONSTER, world, chunk, point.offset(dx, 0, 0),
                    (type, level, position, original) -> {
                        types.add(BuiltInRegistries.ENTITY_TYPE.getKey(type).toString());
                        return false;
                    }, (placed, original) -> {});
                dump.printf("structure-spawns %s %d %s%n", name, dx, types);
            }
            chunk.setAllReferences(new java.util.HashMap<>());
            var starts = new java.util.HashMap<>(chunk.getAllStarts());
            starts.remove(structure);
            chunk.setAllStarts(starts);
        }
    }

    static void dark(ServerLevel world, BlockPos pos) {
        int sky = world.getBrightness(LightLayer.SKY, pos);
        int block = world.getBrightness(LightLayer.BLOCK, pos);
        int raw = world.getMaxLocalRawBrightness(pos);
        var rng = new LegacyRandomSource(1);
        int allowed = 0;
        for (int i = 0; i < 1000; ++i) if (Monster.isDarkEnoughToSpawn(world, pos, rng)) ++allowed;
        dump.printf("light %d %d %d %d/1000%n", sky, block, raw, allowed);
    }

    static void despawn(ServerLevel world, ServerPlayer player) throws Exception {
        var random = Entity.class.getDeclaredField("random");
        random.setAccessible(true);
        for (var type : List.of(EntityTypes.ZOMBIE, EntityTypes.COD, EntityTypes.SQUID, EntityTypes.PILLAGER, EntityTypes.BAT)) {
            for (int distance : new int[] {31, 32, 33, 64, 65, 128, 129}) {
                for (int idle : new int[] {600, 601}) {
                    for (int roll : new int[] {0, 1}) {
                        var mob = type.create(world, EntitySpawnReason.COMMAND);
                        mob.setPos(player.position().add(distance, 0, 0));
                        world.addFreshEntity(mob);
                        if (type == EntityTypes.PILLAGER) ((net.minecraft.world.entity.monster.illager.Pillager)mob).setPatrolTarget(player.blockPosition());
                        mob.setNoActionTime(idle);
                        int[] bound = {0};
                        var original = mob.getRandom();
                        random.set(mob, Proxy.newProxyInstance(RandomSource.class.getClassLoader(),
                            new Class<?>[] {RandomSource.class}, (self, method, values) -> {
                                if (method.getName().equals("nextInt") && values != null) {
                                    bound[0] = (int) values[0];
                                    return roll;
                                }
                                return method.invoke(original, values);
                            }));
                        mob.checkDespawn();
                        dump.printf("idle-roll %s %d %d %d %d %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(type),
                            distance, idle, roll, bound[0], mob.isRemoved());
                        mob.discard();
                    }
                }
            }
        }
        for (var type : List.of(EntityTypes.PIG, EntityTypes.COW, EntityTypes.SHEEP, EntityTypes.CHICKEN,
            EntityTypes.ZOMBIE, EntityTypes.CREEPER, EntityTypes.SKELETON, EntityTypes.STRAY, EntityTypes.BAT)) {
            for (int distance : new int[] {32, 129}) {
                var mob = type.create(world, EntitySpawnReason.COMMAND);
                mob.setPos(player.position().add(distance, 0, 0));
                world.addFreshEntity(mob);
                mob.checkDespawn();
                dump.printf("despawn-type %s %d %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(type),
                    distance, mob.isRemoved());
                mob.discard();
            }
        }
        for (int distance : new int[] {31, 32, 33, 127, 128, 129}) {
            for (String kind : new String[] {"plain", "named", "persistent"}) {
                var zombie = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
                var pos = player.position().add(distance, 0, 0);
                zombie.setPos(pos);
                if (kind.equals("named")) zombie.setCustomName(Component.literal("Probe"));
                if (kind.equals("persistent")) zombie.setPersistenceRequired();
                world.addFreshEntity(zombie);
                for (int t = 0; t <= 6000; ++t) {
                    zombie.checkDespawn();
                    if (zombie.isRemoved() || t == 6000) {
                        dump.printf("despawn %d %s %d %s %d%n", distance, kind, t, zombie.isRemoved(), zombie.getNoActionTime());
                        break;
                    }
                    world.tickNonPassenger(zombie);
                    zombie.setPos(pos);
                    zombie.setDeltaMovement(Vec3.ZERO);
                }
                zombie.discard();
            }
        }
        var server = world.getServer();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        for (int time : new int[] {6000, 12500, 18000}) {
            server.getCommands().performPrefixedCommand(source, "time set " + time);
            world.updateSkyBrightness();
            for (var type : List.of(EntityTypes.ZOMBIE, EntityTypes.CREEPER, EntityTypes.SKELETON, EntityTypes.STRAY)) {
                for (boolean noAi : new boolean[] {false, true}) {
                    var mob = type.create(world, EntitySpawnReason.COMMAND);
                    mob.setNoAi(noAi);
                    mob.setPos(player.position().add(40, 0, 0));
                    world.addFreshEntity(mob);
                    int light = world.getMaxLocalRawBrightness(mob.blockPosition());
                    float brightness = mob.getLightLevelDependentMagicValue();
                    for (int tick = 0; tick < 4; ++tick) world.tickNonPassenger(mob);
                    dump.printf("idle-time %d %s %s %d %.4f %d%n", time, type, noAi, light, brightness, mob.getNoActionTime());
                    mob.discard();
                }
            }
        }
    }

    static void survey(ServerLevel world, String[] args) {
        int radius = Integer.parseInt(args[2]);
        var nearest = new java.util.HashMap<String, ChunkPos>();
        var source = world.getChunkSource();
        var biomes = source.getGenerator().getBiomeSource().createUncachedResolver(source.randomState());
        for (int z = -radius; z <= radius; z += 8) {
            for (int x = -radius; x <= radius; x += 8) {
                var biome = biomes.getNoiseBiome(x * 4, 79, z * 4).getRegisteredName();
                var pos = new ChunkPos(x, z);
                nearest.merge(biome, pos, (a, b) -> a.x()*a.x()+a.z()*a.z() <= b.x()*b.x()+b.z()*b.z() ? a : b);
            }
        }
        nearest.forEach((biome, pos) -> dump.printf("%s %d %d%n", biome, pos.x(), pos.z()));
    }

    static void normal(ServerLevel world, String[] args) throws Exception {
        boolean snapshots = System.getenv("MOB_PROBE_TERRAIN") != null;
        if (snapshots) Files.createDirectory(Path.of("terrain"));
        if (world.getSeed() != Long.parseLong(args[1])) throw new IllegalStateException("Wrong world seed " + world.getSeed());
        for (int i = 2; i < args.length; i += 4) {
            int minX = Integer.parseInt(args[i]), minZ = Integer.parseInt(args[i + 1]);
            int maxX = Integer.parseInt(args[i + 2]), maxZ = Integer.parseInt(args[i + 3]);
            for (int z = minZ; z <= maxZ; z++) {
                for (int x = minX; x <= maxX; x++) {
                    var chunk = (ProtoChunk) world.getChunk(x, z, ChunkStatus.SPAWN, true);
                    if (chunk instanceof net.minecraft.world.level.chunk.ImposterProtoChunk) {
                        throw new IllegalStateException("Chunk was already promoted: " + chunk.getPos());
                    }
                    var corner = new BlockPos(x * 16, world.getMaxY(), z * 16);
                    var biome = world.getBiome(corner);
                    String snapshot = "-";
                    if (snapshots) {
                        snapshot = "terrain/" + x + "." + z + ".nbt";
                        try (var output = new DataOutputStream(Files.newOutputStream(Path.of(snapshot)))) {
                            NbtIo.write(SerializableChunkData.copyOf(world, chunk).write(), output);
                        }
                    }
                    dump.printf("normal %d %d %d %s %s%n", world.getSeed(), x, z, biome.getRegisteredName(), snapshot);
                    for (var tag : chunk.getEntities()) entity(tag);
                }
            }
        }
    }

    /**
     * Records which light levels and floors vanilla's spawn rules accept for
     * the fortress mobs and others, as a natural spawn and as a monster spawner's. Each
     * line is the mob, the ground below it, the block light at the point and
     * the difficulty, with how many of 400 draws passed the rule and whether
     * the position itself is acceptable.
     */
    static void rules(ServerLevel world) {
        var point = new BlockPos(8, 70, 8);
        var types = List.of(EntityTypes.ZOMBIE, EntityTypes.SKELETON, EntityTypes.BLAZE,
            EntityTypes.WITHER_SKELETON, EntityTypes.MAGMA_CUBE, EntityTypes.PIGLIN,
            EntityTypes.ZOMBIFIED_PIGLIN, EntityTypes.HOGLIN, EntityTypes.GHAST,
            EntityTypes.SPIDER, EntityTypes.CAVE_SPIDER, EntityTypes.ENDERMAN);
        var grounds = List.of(Blocks.STONE, Blocks.NETHERRACK, Blocks.GLASS, Blocks.AIR,
            Blocks.NETHER_WART_BLOCK, Blocks.WARPED_WART_BLOCK, Blocks.CRIMSON_NYLIUM,
            Blocks.NETHER_BRICKS, Blocks.MAGMA_BLOCK, Blocks.BEDROCK);
        for (var reason : List.of(EntitySpawnReason.NATURAL, EntitySpawnReason.SPAWNER)) {
            for (var difficulty : List.of(net.minecraft.world.Difficulty.NORMAL, net.minecraft.world.Difficulty.PEACEFUL)) {
                for (var ground : grounds) {
                    for (int light : new int[] {0, 1, 7, 8, 11, 12, 15}) {
                        for (var type : types) {
                            var probe = (ServerLevelAccessor) Proxy.newProxyInstance(ServerLevelAccessor.class.getClassLoader(),
                                new Class<?>[] {ServerLevelAccessor.class}, (self, method, values) -> {
                                    return switch (method.getName()) {
                                        case "getBlockState" -> point.below().equals(values[0])
                                            ? ground.defaultBlockState() : Blocks.AIR.defaultBlockState();
                                        case "getBrightness" -> values[0] == LightLayer.SKY ? 0 : light;
                                        case "getMaxLocalRawBrightness", "getEffectiveSkyBrightness" -> light;
                                        case "getSkyDarken" -> 0;
                                        case "getDifficulty" -> difficulty;
                                        default -> method.isDefault()
                                            ? java.lang.reflect.InvocationHandler.invokeDefault(self, method, values)
                                            : method.invoke(world, values);
                                    };
                                });
                            var rng = new LegacyRandomSource(1);
                            int accepted = 0;
                            for (int i = 0; i < 400; ++i) {
                                if (SpawnPlacements.checkSpawnRules(type, probe, reason, point, rng)) ++accepted;
                            }
                            dump.printf("rule %s %s %s ground=%s block-light=%d position-ok=%s accepted=%d/400%n",
                                reason, BuiltInRegistries.ENTITY_TYPE.getKey(type), difficulty,
                                BuiltInRegistries.BLOCK.getKey(ground), light,
                                SpawnPlacements.isSpawnPositionOk(type, probe, point), accepted);
                        }
                    }
                }
            }
        }
    }

    static void netherSpawnGroups(ServerLevel world) {
        var point = new BlockPos(8, 70, 8);
        var difficulty = new net.minecraft.world.DifficultyInstance(Difficulty.NORMAL, 0, 0, 0);
        for (var type : List.of(EntityTypes.PIGLIN, EntityTypes.ZOMBIFIED_PIGLIN, EntityTypes.HOGLIN)) {
            int babies = 0, mixedGroups = 0;
            var gear = new java.util.TreeMap<String, Integer>();
            for (int i = 0; i < 500; ++i) {
                net.minecraft.world.entity.SpawnGroupData group = null;
                int young = 0;
                for (int j = 0; j < 4; ++j) {
                    var mob = type.create(world, EntitySpawnReason.NATURAL);
                    mob.setPos(Vec3.atBottomCenterOf(point));
                    group = mob.finalizeSpawn(world, difficulty, EntitySpawnReason.NATURAL, group);
                    if (mob.isBaby()) ++young;
                    for (var slot : EquipmentSlot.values()) {
                        var item = mob.getItemBySlot(slot);
                        if (!item.isEmpty()) {
                            gear.merge(BuiltInRegistries.ITEM.getKey(item.getItem()).toString(), 1, Integer::sum);
                        }
                    }
                }
                babies += young;
                if (young > 0 && young < 4) ++mixedGroups;
            }
            dump.printf("group %s babies=%d/2000 mixed=%d/500 gear=%s%n",
                BuiltInRegistries.ENTITY_TYPE.getKey(type), babies, mixedGroups, gear);
        }
    }

    static void placements(String[] args) {
        for (int i = 1; i < args.length; i++) {
            var type = BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(args[i]));
            var placement = SpawnPlacements.getPlacementType(type);
            String location = placement == SpawnPlacementTypes.ON_GROUND ? "ground"
                : placement == SpawnPlacementTypes.IN_WATER ? "water"
                : placement == SpawnPlacementTypes.IN_LAVA ? "lava"
                : placement == SpawnPlacementTypes.NO_RESTRICTIONS ? "unrestricted" : "custom";
            dump.printf("%s %s %s %s %s%n", args[i], SpawnPlacements.getHeightmapType(type),
                type.getWidth(), type.getHeight(), location);
        }
    }

    static void farmSpawns(ServerLevel world) {
        placements(new String[]{"placements", "mooshroom"});
        world.getServer().getCommands().performPrefixedCommand(world.getServer().createCommandSourceStack(), "time set midnight");
        var point = new BlockPos(8, 80, 8);
        var cat = EntityTypes.OCELOT.create(world, EntitySpawnReason.NATURAL);
        for (var ground : List.of(Blocks.GRASS_BLOCK, Blocks.MYCELIUM, Blocks.STONE, Blocks.OAK_LEAVES)) {
            world.setBlockAndUpdate(point.below(), ground.defaultBlockState());
            cat.setPos(8.5, 80, 8.5);
            for (int light : new int[]{0, 8, 9, 15}) {
                var level = (ServerLevelAccessor) Proxy.newProxyInstance(ServerLevelAccessor.class.getClassLoader(),
                    new Class<?>[]{ServerLevelAccessor.class}, (self, method, args) -> switch (method.getName()) {
                        case "getBlockState" -> point.below().equals(args[0]) ? ground.defaultBlockState() : Blocks.AIR.defaultBlockState();
                        case "getRawBrightness" -> {
                            if (!point.equals(args[0])) throw new AssertionError(args[0]);
                            if (!args[1].equals(0)) throw new AssertionError("unexpected sky darkening " + args[1]);
                            yield light;
                        }
                        case "getMaxLocalRawBrightness", "getEffectiveSkyBrightness", "getBrightness" -> light;
                        default -> method.invoke(world, args);
                    });
                for (var animal : List.of(EntityTypes.MOOSHROOM, EntityTypes.COW, EntityTypes.SHEEP, EntityTypes.PIG, EntityTypes.CHICKEN,
                        EntityTypes.OCELOT, EntityTypes.CAT, EntityTypes.WOLF, EntityTypes.PARROT)) {
                    dump.printf("floor %s %s %d %b%n", BuiltInRegistries.ENTITY_TYPE.getKey(animal), BuiltInRegistries.BLOCK.getKey(ground), light,
                        SpawnPlacements.isSpawnPositionOk(animal, level, point)
                        && SpawnPlacements.checkSpawnRules(animal, level, EntitySpawnReason.NATURAL, point, RandomSource.create(42))
                        && (animal != EntityTypes.OCELOT || cat.checkSpawnObstruction(world)));
                }
            }
        }
        for (int y : new int[]{world.getSeaLevel() - 1, world.getSeaLevel()}) {
            var pos = new BlockPos(8, y, 8);
            world.setBlockAndUpdate(pos.below(), Blocks.GRASS_BLOCK.defaultBlockState());
            world.setBlockAndUpdate(pos, Blocks.AIR.defaultBlockState());
            world.setBlockAndUpdate(pos.above(), Blocks.AIR.defaultBlockState());
            cat.setPos(8.5, y, 8.5);
            for (int seed = 0; seed < 32; seed++) {
                dump.printf("ocelot %d %d %b%n", y - world.getSeaLevel(), seed,
                    SpawnPlacements.checkSpawnRules(EntityTypes.OCELOT, world, EntitySpawnReason.NATURAL, pos, RandomSource.create(seed))
                    && cat.checkSpawnObstruction(world));
            }
        }
        var biomes = world.registryAccess().lookupOrThrow(Registries.BIOME);
        for (var biome : biomes.listElements().toList()) {
            var entry = biome.value().getAttributes().get(net.minecraft.world.attribute.EnvironmentAttributes.NATURAL_MOB_SPAWNS);
            if (entry == null) continue;
            for (var row : entry.applyModifier(net.minecraft.world.level.biome.MobSpawnSettings.EMPTY)
                    .getMobsToSpawn(MobCategory.CREATURE).unwrap()) {
                var pack = row.value();
                if (pack.type() != EntityTypes.MOOSHROOM) continue;
                world.getChunk(0, 0);
                world.getServer().getCommands().performPrefixedCommand(world.getServer().createCommandSourceStack(),
                    "fillbiome 0 76 0 15 83 15 " + biome.getRegisteredName());
                var mob = EntityTypes.MOOSHROOM.create(world, EntitySpawnReason.NATURAL);
                mob.setPos(8.5, 80, 8.5);
                mob.finalizeSpawn(world, world.getCurrentDifficultyAt(mob.blockPosition()), EntitySpawnReason.NATURAL, null);
                dump.printf("herd %s %d %d %d %s%n", biome.getRegisteredName(), row.weight(),
                    pack.count().minInclusive(), pack.count().maxInclusive(), saveMob(world, mob).getStringOr("Type", "-"));
            }
        }
    }

    static void farmAnimals(ServerLevel world) throws Exception {
        flatGround(world);
        var server = world.getServer();
        var source = server.createCommandSourceStack().withSuppressedOutput();
        java.util.function.Consumer<String> run = cmd -> server.getCommands().performPrefixedCommand(source, cmd);
        class FarmClient extends CombatClient {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                    io.netty.channel.ChannelFutureListener listener, boolean flush) {
                if (packet instanceof net.minecraft.network.protocol.game.ClientboundSoundEntityPacket p) {
                    events.add("attached:" + p.getSound().value().location().getPath() + ":" + p.getSource());
                } else if (packet instanceof ClientboundLevelParticlesPacket p) {
                    var buffer = new RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), world.registryAccess());
                    try {
                        ClientboundLevelParticlesPacket.STREAM_CODEC.encode(buffer, p);
                        events.add("particles:" + io.netty.buffer.ByteBufUtil.hexDump(buffer));
                    } finally {
                        buffer.release();
                    }
                } else super.send(packet, listener, flush);
            }
        }
        var client = new FarmClient();
        var watcher = new FarmClient();
        var observer = watcher.join(world, "Watcher");
        observer.setPos(8.5, 80, 12.5);
        var player = client.join(world, "Farmer");
        player.setPos(8.5, 80, 10.5);
        var hand = InteractionHand.MAIN_HAND;
        var items = net.minecraft.world.entity.item.ItemEntity.class;
        var red = BuiltInRegistries.ITEM.getValue(Identifier.parse("red_dye"));
        var blue = BuiltInRegistries.ITEM.getValue(Identifier.parse("blue_dye"));
        var trigger = net.minecraft.advancements.triggers.CriteriaTriggers.FILLED_BUCKET;
        var criterion = trigger.createCriterion(new net.minecraft.advancements.triggers.FilledBucketTrigger.TriggerInstance(
            java.util.Optional.empty(), java.util.Optional.empty()));
        var check = net.minecraft.advancements.Advancement.Builder.advancement()
            .addCriterion("fill", criterion).build(Identifier.parse("probe:milk"));
        var progress = player.getAdvancements();
        progress.getTriggerMapForType(trigger).put(new net.minecraft.server.PlayerAdvancements.TriggerInstanceKey(check, "fill"),
            criterion.triggerInstance());
        for (String spec : List.of("cow {}", "cow {Age:-24000}", "sheep {}", "sheep {Age:-24000}",
                "bogged {}", "mooshroom {}", "mooshroom {Type:brown}", "mooshroom {Type:brown,Age:-24000}")) {
            var name = spec.split(" ")[0];
            run.accept("summon " + name + " 8.5 80 8.5 " + spec.split(" ")[1]);
            var mob = world.getEntitiesOfClass(Mob.class, PLOT).getFirst();
            var tools = switch (name) {
                case "cow" -> List.of(Items.BUCKET, Items.WHEAT);
                case "sheep" -> List.of(red, red, Items.SHEARS, blue);
                case "bogged" -> List.of(Items.SHEARS);
                default -> List.of(Items.BUCKET, Items.BOWL, Items.POPPY, Items.ALLIUM, Items.BOWL, Items.BOWL, Items.SHEARS);
            };
            for (var item : tools) {
                player.setItemInHand(hand, new ItemStack(item));
                client.drain();
                watcher.drain();
                player.interactOn(mob, hand, Vec3.ZERO);
                var stack = player.getMainHandItem();
                var tag = saveMob(world, mob);
                var drops = world.getEntitiesOfClass(items, PLOT);
                dump.printf("use %s %s %s %d %d %d %b %d %s %s %s %s%n", spec.replace(" ", ""), item,
                    stack.isEmpty() ? "-" : stack.getItem(), stack.getCount(), stack.getDamageValue(),
                    tag.getByteOr("Color", (byte)0), tag.getBooleanOr("Sheared", false), tag.getIntOr("Age", 0),
                    mob.isRemoved() ? world.getEntitiesOfClass(Mob.class, PLOT).getFirst().getType() : "-",
                    drops.isEmpty() ? "-" : drops.getFirst().getItem().getItem() + ":" + drops.size(),
                    client.drain(), watcher.drain());
                if (!drops.isEmpty()) dump.printf("height %.5f%n", drops.getFirst().getY() - mob.getY());
                if (item == Items.BUCKET || item == Items.BOWL || item == red || item == Items.POPPY)
                    dump.printf("used %s %d%n", item, player.getStats().getValue(net.minecraft.stats.Stats.ITEM_USED.get(item)));
                drops.forEach(Entity::discard);
                if (item == Items.POPPY) {
                    dump.println("stored " + tag.getListOrEmpty("stew_effects"));
                    mob.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), tag));
                }
            }
            world.getEntitiesOfClass(Mob.class, PLOT).forEach(Entity::discard);
        }
        dump.println("filled " + progress.getOrStartProgress(check).isDone());
        trigger.trigger(player, new ItemStack(Items.MILK_BUCKET));
        if (!progress.getOrStartProgress(check).isDone()) throw new AssertionError("inactive bucket listener");

        player.setGameMode(GameType.CREATIVE);
        for (var item : List.of(Items.BUCKET, Items.BOWL)) {
            player.getInventory().clearContent();
            run.accept("summon mooshroom 8.5 80 8.5 {NoAI:1b}");
            var animal = world.getEntitiesOfClass(Mob.class, PLOT).getFirst();
            player.setItemInHand(hand, new ItemStack(item));
            var result = item == Items.BUCKET ? Items.MILK_BUCKET : Items.MUSHROOM_STEW;
            for (int click = 1; click <= 2; click++) {
                player.interactOn(animal, hand, Vec3.ZERO);
                int count = 0;
                for (var stack : player.getInventory()) if (stack.is(result)) count += stack.getCount();
                dump.printf("creative %s %d %s %d%n", item, click, result, count);
            }
            animal.discard();
        }
        player.setGameMode(GameType.SURVIVAL);
        player.getInventory().clearContent();
        run.accept("summon mooshroom 8.5 80 8.5 {NoAI:1b}");
        run.accept("setblock 8 80 7 dispenser[facing=south]");
        run.accept("item replace block 8 80 7 container.0 with shears");
        var dispenser = new BlockPos(8, 80, 7);
        observer.setPos(40.5, 80 + EntityTypes.MOOSHROOM.getHeight() * .5, 8.5);
        watcher.drain();
        client.drain();
        world.getBlockState(dispenser).tick(world, dispenser, world.getRandom());
        var mushrooms = world.getEntitiesOfClass(items, PLOT);
        dump.printf("dispenser %.5f %d %s%n", mushrooms.getFirst().getY() - 80, mushrooms.size(), client.drain());
        dump.println("range " + watcher.drain());
        observer.setPos(8.5, 80, 12.5);
        mushrooms.forEach(Entity::discard);
        world.getEntitiesOfClass(Mob.class, PLOT).forEach(Entity::discard);
        run.accept("setblock 8 80 7 air");
        for (var flower : BuiltInRegistries.ITEM.getTagOrEmpty(net.minecraft.tags.TagKey.create(Registries.ITEM, Identifier.parse("small_flowers")))) {
            run.accept("summon mooshroom 8.5 80 8.5 {Type:brown}");
            var subject = world.getEntitiesOfClass(Mob.class, PLOT).getFirst();
            player.setItemInHand(hand, new ItemStack(flower.value()));
            player.interactOn(subject, hand, Vec3.ZERO);
            var effect = saveMob(world, subject).getListOrEmpty("stew_effects").getCompoundOrEmpty(0);
            dump.printf("flower %s %s %d%n", flower.value(), effect.getStringOr("id", "-"), effect.getIntOr("duration", 160));
            subject.discard();
        }
        var mushroom = EntityTypes.MOOSHROOM.create(world, EntitySpawnReason.COMMAND);
        mushroom.setPos(8.5, 80, 8.5);
        var bolt = new net.minecraft.world.entity.LightningBolt(EntityTypes.LIGHTNING_BOLT, world);
        for (int i = 0; i < 3; i++) {
            client.drain();
            mushroom.thunderHit(world, i == 2 ? new net.minecraft.world.entity.LightningBolt(EntityTypes.LIGHTNING_BOLT, world) : bolt);
            dump.printf("bolt %s %s%n", saveMob(world, mushroom).getStringOr("Type", "-"), client.drain());
        }
        var mate = EntityTypes.MOOSHROOM.create(world, EntitySpawnReason.COMMAND);
        for (boolean mixed : List.of(false, true)) {
            if (mixed) mate.thunderHit(world, bolt);
            int brown = 0;
            for (int i = 0; i < 8192; i++) {
                var child = mushroom.getBreedOffspring(world, mate);
                if (saveMob(world, child).getStringOr("Type", "-").equals("brown")) brown++;
            }
            dump.printf("calves %b %d %d%n", mixed, brown, 8192);
        }
        var a = EntityTypes.SHEEP.create(world, EntitySpawnReason.COMMAND);
        var b = EntityTypes.SHEEP.create(world, EntitySpawnReason.COMMAND);
        for (var first : net.minecraft.world.item.DyeColor.values()) {
            a.setColor(first);
            for (var second : net.minecraft.world.item.DyeColor.values()) {
                b.setColor(second);
                int mask = 0;
                for (int i = 0; i < 24; i++) mask |= 1 << a.getBreedOffspring(world, b).getColor().ordinal();
                dump.printf("mix %d %d %d%n", first.ordinal(), second.ordinal(), mask);
            }
        }
        for (String variant : List.of("cold", "temperate", "warm")) {
            run.accept("summon chicken 8.5 80 8.5 {variant:'minecraft:" + variant + "',EggLayTime:2}");
            var hen = world.getEntitiesOfClass(Mob.class, PLOT).getFirst();
            hen.tick();
            var saved = saveMob(world, hen);
            hen.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), saved));
            client.drain();
            hen.tick();
            var drops = world.getEntitiesOfClass(items, PLOT);
            dump.printf("egg %s %d %d %s %s%n", variant, saved.getIntOr("EggLayTime", -1),
                saveMob(world, hen).getIntOr("EggLayTime", -1), drops.getFirst().getItem().getItem(), client.drain());
            drops.forEach(Entity::discard);
            hen.discard();
        }
        for (boolean grief : List.of(true, false)) for (String grass : List.of("air", "short_grass", "fern", "short_dry_grass", "tall_dry_grass")) {
            world.getGameRules().set(GameRules.MOB_GRIEFING, grief, server);
            run.accept("setblock 8 79 8 grass_block");
            run.accept("setblock 8 80 8 " + grass);
            run.accept("summon sheep 8.5 80 8.5 {Age:-24000,Sheared:1b,attributes:[{id:'minecraft:movement_speed',base:0.0d}]}");
            var sheep = world.getEntitiesOfClass(Mob.class, PLOT).getFirst();
            sheep.getRandom().setSeed(42);
            int ticks = 0;
            client.drain();
            while (saveMob(world, sheep).getBooleanOr("Sheared", true) && ticks < 3000) {
                world.tickNonPassenger(sheep);
                ticks++;
            }
            dump.printf("graze %b %s %d %d %s %s %s%n", grief, grass, ticks, saveMob(world, sheep).getIntOr("Age", 0),
                world.getBlockState(new BlockPos(8, 80, 8)).getBlock(), world.getBlockState(new BlockPos(8, 79, 8)).getBlock(), client.drain());
            sheep.discard();
        }
        server.getPlayerList().remove(observer);
        server.getPlayerList().remove(player);
    }

    static void winterData(ServerLevel world) {
        var attribute = net.minecraft.world.attribute.EnvironmentAttributes.NATURAL_MOB_SPAWNS;
        var biomes = world.registryAccess().lookupOrThrow(Registries.BIOME);
        for (var biome : biomes.listElements().toList()) {
            var entry = biome.value().getAttributes().get(attribute);
            if (entry == null) continue;
            var mobs = entry.applyModifier(net.minecraft.world.level.biome.MobSpawnSettings.EMPTY)
                .getMobsToSpawn(MobCategory.MONSTER).unwrap();
            if (mobs.stream().noneMatch(row -> row.value().type() == EntityTypes.FROSTBITE)) continue;
            for (var row : mobs) {
                var spawn = row.value();
                if (spawn.type() == EntityTypes.FROSTBITE || spawn.type() == EntityTypes.STRAY) {
                    dump.printf("pack %s %s %d %d %d%n", biome.getRegisteredName(),
                        spawn.type(), row.weight(), spawn.count().minInclusive(), spawn.count().maxInclusive());
                }
            }
        }
        var trades = world.registryAccess().lookupOrThrow(Registries.VILLAGER_TRADE);
        var ops = world.registryAccess().createSerializationContext(net.minecraft.nbt.NbtOps.INSTANCE);
        for (var name : List.of("farmer/4/emerald_cake", "weaponsmith/1/emerald_enchanted_iron_sword",
                "wandering_trader/emerald_ice_crystal", "wandering_trader/emerald_icicle")) {
            var id = ResourceKey.create(Registries.VILLAGER_TRADE, Identifier.parse(name));
            trades.get(id).ifPresent(row -> dump.printf("trade %s %s%n", name,
                net.minecraft.world.item.trading.VillagerTrade.CODEC.encodeStart(ops, row.value()).getOrThrow()));
        }
        var source = world.getServer().createCommandSourceStack();
        world.getChunk(0, 0);
        for (String biome : List.of("ice_caves", "snowy_plains", "plains", "desert")) {
            world.getServer().getCommands().performPrefixedCommand(source,
                "fillbiome 0 76 0 15 83 15 minecraft:" + biome);
            var at = new BlockPos(8, 80, 8);
            for (var type : List.of(EntityTypes.PIG, EntityTypes.COW, EntityTypes.CHICKEN, EntityTypes.SHEEP)) {
                var mob = type.create(world, EntitySpawnReason.NATURAL);
                mob.setPos(8.5, 80, 8.5);
                mob.finalizeSpawn(world, world.getCurrentDifficultyAt(at), EntitySpawnReason.NATURAL, null);
                var nbt = saveMob(world, mob);
                dump.printf("variant %s %s %s %s%n", biome, type,
                    nbt.getStringOr("variant", "-"), nbt.getStringOr("sound_variant", "-"));
            }
        }
    }

    static void prepareImpacts(ServerLevel world) throws Exception {
        var server = world.getServer();
        server.setDifficulty(Difficulty.NORMAL, true);
        forceArea(world, 0);
    }

    static void impacts(ServerLevel world, boolean spawns) throws Exception {
        prepareImpacts(world);
        var server = world.getServer();
        var profile = new GameProfile(UUID.randomUUID(), "Throw");
        var player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
        var connection = new Connection(PacketFlow.SERVERBOUND) {
            @Override public <T extends net.minecraft.network.PacketListener> void setupInboundProtocol(
                    net.minecraft.network.ProtocolInfo<T> protocol, T listener) {}
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                    io.netty.channel.ChannelFutureListener listener, boolean flush) {
                if (!spawns && packet instanceof net.minecraft.network.protocol.game.ClientboundLevelEventPacket event
                        && (event.getType() == 2002 || event.getType() == 1053))
                    dump.printf("event %d %d%n", event.getType(), event.getData());
            }
            @Override public boolean isConnected() { return true; }
            @Override public void flushChannel() {}
        };
        server.getPlayerList().placeNewPlayer(connection, player, CommonListenerCookie.createInitial(profile, false));
        player.setGameMode(GameType.CREATIVE);
        player.setPos(8.5, 100, 4.5);
        player.connection.handleAcceptPlayerLoad(new net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket());
        var area = player.getBoundingBox().inflate(12);
        var floor = new BlockPos(8, 99, 8);
        world.setBlockAndUpdate(floor, Blocks.STONE.defaultBlockState());
        if (!spawns) {
            var pos = new BlockPos(2, 100, 2);
            var state = Blocks.DISPENSER.defaultBlockState().setValue(BlockStateProperties.FACING, net.minecraft.core.Direction.SOUTH);
            world.setBlockAndUpdate(pos, state);
            var box = (net.minecraft.world.level.block.entity.DispenserBlockEntity)world.getBlockEntity(pos);
            for (boolean dispensed : new boolean[]{false, true}) {
                for (var item : List.of(Items.SNOWBALL, Items.EGG, Items.ENDER_PEARL, Items.EXPERIENCE_BOTTLE, Items.WIND_CHARGE)) {
                    if (dispensed && item == Items.ENDER_PEARL) continue;
                    boolean damaging = item == Items.SNOWBALL || item == Items.WIND_CHARGE;
                    var targets = !dispensed && damaging
                        ? List.of("blaze", "pig", "armour", "protected", "breach") : List.of("blaze", "pig");
                    for (var target : targets) {
                        var type = target.equals("pig") ? EntityTypes.PIG : EntityTypes.BLAZE;
                        var victim = placeMob(world, type.create(world, EntitySpawnReason.COMMAND), 8.5, 100, 8.5);
                        var enchantments = world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT);
                        if (!target.equals("blaze") && !target.equals("pig")) {
                            var chest = new ItemStack(Items.DIAMOND_CHESTPLATE);
                            if (target.equals("protected"))
                                chest.enchant(enchantments.getOrThrow(Enchantments.PROJECTILE_PROTECTION), 4);
                            victim.setItemSlot(EquipmentSlot.CHEST, chest);
                            victim.setNoAi(true);
                            world.tickNonPassenger(victim);
                        }
                        victim.setOnGround(true);
                        player.setPos(8.5, 100, 4.5);
                        Entity shot;
                        if (dispensed) {
                            box.setItem(0, new ItemStack(item, 3));
                            state.tick(world, pos, world.getRandom());
                            shot = world.getEntities(player, area, e -> e != victim).getFirst();
                        } else {
                            shot = throwItem(world, player, item);
                            if (target.equals("breach")) {
                                var mace = new ItemStack(Items.MACE);
                                mace.enchant(enchantments.getOrThrow(Enchantments.BREACH), 4);
                                player.setItemInHand(InteractionHand.MAIN_HAND, mace);
                            }
                        }
                        shot.setPos(8.5, 100.5, 5.5);
                        shot.setDeltaMovement(0, 0, 1.5);
                        int ticks = 0;
                        while (!shot.isRemoved() && ticks++ < 4) world.tickNonPassenger(shot);
                        dump.printf("%s %s %s %d %s %s %s %s %s%n", dispensed ? "dispenser" : "hit",
                            BuiltInRegistries.ITEM.getKey(item).getPath(),
                            target, ticks, shot.getZ(), victim.getHealth(),
                            victim.getDeltaMovement().y, victim.getDeltaMovement().z, player.getZ());
                        world.getEntities(player, area).forEach(Entity::discard);
                    }
                }
            }
            server.getPlayerList().remove(player);
            return;
        }
        for (var item : List.of(Items.EGG, Items.BLUE_EGG, Items.BROWN_EGG, Items.EXPERIENCE_BOTTLE, Items.ENDER_PEARL)) {
            int singles = 0, fours = 0, minimum = 100, maximum = 0;
            String variant = "-";
            int trials = 16384;
            for (int i = 0; i < trials; i++) {
                player.setPos(8.5, 100, 4.5);
                var shot = throwItem(world, player, item);
                shot.setPos(8.5, 100.5, 8.5);
                shot.setDeltaMovement(0, -1, 0);
                world.tickNonPassenger(shot);
                int count = 0;
                for (var entity : world.getEntities(player, area)) {
                    if (entity.getType() == EntityTypes.CHICKEN) {
                        var nbt = saveMob(world, (Mob)entity);
                        variant = nbt.getStringOr("variant", "-") + "/" + nbt.getIntOr("Age", 0);
                        count++;
                    } else if (entity.getType() == EntityTypes.ENDERMITE) {
                        var nbt = saveMob(world, (Mob)entity);
                        variant = nbt.getIntOr("Lifetime", -1) + "/" + entity.getZ();
                        count++;
                    } else if (entity instanceof net.minecraft.world.entity.ExperienceOrb orb) {
                        count += orb.getValue();
                    }
                    entity.discard();
                }
                if (count == 1) singles++;
                if (count == 4) fours++;
                minimum = Math.min(minimum, count);
                maximum = Math.max(maximum, count);
            }
            dump.printf("spawns %s %d %d %d %d %d %s%n", BuiltInRegistries.ITEM.getKey(item).getPath(),
                trials, singles, fours, minimum, maximum, variant);
        }
        server.getPlayerList().remove(player);
    }

    static Entity throwItem(ServerLevel world, ServerPlayer player, net.minecraft.world.item.Item item) {
        var stack = new ItemStack(item, 3);
        player.setItemInHand(InteractionHand.MAIN_HAND, stack);
        player.gameMode.useItem(player, world, stack, InteractionHand.MAIN_HAND);
        while (player.getCooldowns().isOnCooldown(stack)) player.getCooldowns().tick();
        return world.getEntities(player, player.getBoundingBox().inflate(2)).getFirst();
    }

    static String effects(Iterable<MobEffectInstance> effects) {
        var names = new ArrayList<String>();
        for (var effect : effects) {
            names.add(effect.getEffect().unwrapKey().orElseThrow().identifier().getPath()
                + ":" + effect.getDuration() + ":" + effect.getAmplifier());
        }
        names.sort(String::compareTo);
        return String.join(",", names);
    }

    static void recipes(ServerLevel world) {
        var player = new ServerPlayer(world.getServer(), world, new GameProfile(UUID.randomUUID(), "Brewer"),
            ClientInformation.createDefault());
        var stand = new net.minecraft.world.inventory.BrewingStandMenu(1, player.getInventory());
        var recipes = world.getServer().getRecipeManager();
        for (var item : BuiltInRegistries.ITEM) {
            var reagent = new ItemStack(item);
            if (!stand.getSlot(3).mayPlace(reagent)) continue;
            for (var bottle : List.of(Items.POTION, Items.SPLASH_POTION, Items.LINGERING_POTION)) {
                for (var id : BuiltInRegistries.POTION.keySet()) {
                    var potion = PotionContents.createItemStack(bottle, BuiltInRegistries.POTION.get(id).orElseThrow());
                    var input = new net.minecraft.world.item.crafting.BrewingInput(potion, reagent);
                    var recipe = recipes.getRecipeFor(net.minecraft.world.item.crafting.RecipeType.BREWING, input, world);
                    if (recipe.isEmpty()) continue;
                    var result = recipe.get().value().assemble(input);
                    var contents = result.get(DataComponents.POTION_CONTENTS).potion().orElseThrow();
                    dump.printf("brew %s %s %s %s %s%n", item, bottle, id, result.getItem(),
                        contents.unwrapKey().orElseThrow().identifier());
                }
            }
        }
    }

    static void standMoves(ServerLevel world) {
        var player = new ServerPlayer(world.getServer(), world, new GameProfile(UUID.randomUUID(), "Brewer"),
            ClientInformation.createDefault());
        record Move(net.minecraft.world.item.Item item, boolean bottles, boolean sugar, boolean fuel) {}
        for (var move : List.of(new Move(Items.POTION, true, false, false),
                new Move(Items.NETHER_WART, false, true, false),
                new Move(Items.BLAZE_POWDER, false, false, true),
                new Move(Items.BLAZE_POWDER, false, true, true),
                new Move(Items.BLAZE_POWDER, false, false, false),
                new Move(Items.DIRT, false, false, false))) {
            var inventory = new net.minecraft.world.SimpleContainer(5);
            var menu = new net.minecraft.world.inventory.BrewingStandMenu(1, player.getInventory(), inventory,
                new net.minecraft.world.inventory.SimpleContainerData(4));
            if (move.bottles()) for (int i = 0; i < 3; i++) {
                inventory.setItem(i, PotionContents.createItemStack(Items.POTION, Potions.WATER));
            }
            if (move.sugar()) inventory.setItem(3, new ItemStack(Items.SUGAR));
            if (move.fuel()) inventory.setItem(4, new ItemStack(Items.BLAZE_POWDER, 64));
            player.getInventory().clearContent();
            var stack = move.item() == Items.POTION ? PotionContents.createItemStack(Items.POTION, Potions.AWKWARD)
                : new ItemStack(move.item(), 5);
            player.getInventory().setItem(9, stack.copy());
            menu.quickMoveStack(player, 5);
            int destination = -1;
            for (int i = 0; i < menu.slots.size(); i++) {
                if (ItemStack.matches(menu.getSlot(i).getItem(), stack)) destination = i;
            }
            dump.printf("shift %s %s %s %s %d%n", move.item(), move.bottles(), move.sugar(), move.fuel(), destination);
        }
    }

    static void packBrews(ServerLevel world) {
        var ops = world.registryAccess().createSerializationContext(com.mojang.serialization.JsonOps.INSTANCE);
        for (var reagent : List.of("[\"minecraft:stick\",\"minecraft:paper\"]", "\"#minecraft:planks\"")) {
            var json = com.google.gson.JsonParser.parseString("""
                {"type":"minecraft:brewing","reagent":{"item":%s},
                 "input":{"item":["minecraft:potion","minecraft:splash_potion"],
                          "potion_contents":{"potions":["minecraft:water","minecraft:awkward"]}},
                 "output":{"id":"minecraft:potion","components":{"minecraft:custom_name":"Fizz",
                           "minecraft:potion_duration_scale":0.5,
                           "minecraft:potion_contents":{"potion":"minecraft:mundane"}}}}
                """.formatted(reagent));
            var holder = net.minecraft.world.item.crafting.Recipe.CODEC.parse(ops, json).getOrThrow();
            var bottle = PotionContents.createItemStack(Items.SPLASH_POTION, Potions.AWKWARD);
            var item = reagent.startsWith("[") ? Items.PAPER : Items.OAK_PLANKS;
            var input = new net.minecraft.world.item.crafting.BrewingInput(bottle, new ItemStack(item));
            if (!(holder.value() instanceof net.minecraft.world.item.crafting.BrewingRecipe recipe)
                    || !recipe.matches(input, world)) throw new AssertionError(json);
            var result = recipe.assemble(input);
            dump.printf("pack %s %s %s%n", item, result.get(DataComponents.CUSTOM_NAME).getString(),
                result.get(DataComponents.POTION_DURATION_SCALE));
        }
    }

    static void waterSplashes(ServerLevel world) throws Exception {
        var hit = net.minecraft.world.entity.projectile.throwableitemprojectile.AbstractThrownPotion.class
            .getDeclaredMethod("onHit", net.minecraft.world.phys.HitResult.class);
        hit.setAccessible(true);
        for (boolean custom : List.of(false, true)) {
            var targets = new ArrayList<Mob>();
            for (double x : new double[]{-4.5, -3.5, 3.5, 3.9, 4, 4.1, 4.3, 4.5}) {
                var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8 + x, 80, 8);
                pig.setRemainingFireTicks(200);
                targets.add(pig);
            }
            for (double z : new double[]{-3.7, 4.2}) {
                targets.add(placeMob(world, EntityTypes.BLAZE.create(world, EntitySpawnReason.COMMAND), 8, 80, 8 + z));
            }
            var stack = PotionContents.createItemStack(Items.SPLASH_POTION, Potions.WATER);
            if (custom) stack.set(DataComponents.POTION_CONTENTS,
                new PotionContents(Potions.WATER).withEffectAdded(new MobEffectInstance(MobEffects.SPEED, 2000)));
            var bottle = new net.minecraft.world.entity.projectile.throwableitemprojectile.ThrownSplashPotion(world, 8, 80, 8, stack);
            hit.invoke(bottle, new net.minecraft.world.phys.BlockHitResult(new Vec3(8, 80, 8),
                net.minecraft.core.Direction.UP, new BlockPos(8, 79, 8), false));
            for (var target : targets) {
                dump.printf("water %s %s %s %s %s %s %s%n", custom, target.getType().toShortString(),
                    target.getX() - 8, target.getZ() - 8, target.getRemainingFireTicks() > 0,
                    target.getHealth(), effects(target.getActiveEffects()));
                target.discard();
            }
        }
    }

    static void emptyClouds(ServerLevel world) throws Exception {
        var fixtures = new CompoundTag();
        for (var kind : List.of("empty", "timer", "particle")) {
            var cloud = new net.minecraft.world.entity.AreaEffectCloud(world, 8, 80, 8);
            var data = new CompoundTag();
            if (kind.equals("timer")) data.putInt("Duration", 7);
            cloud.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), data));
            if (kind.equals("particle")) cloud.setCustomParticle(net.minecraft.core.particles.ParticleTypes.FLAME);
            var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
            cloud.save(output);
            fixtures.put(kind, output.buildResult());
            if (kind.equals("particle")) continue;
            int ticks = 0;
            while (!cloud.isRemoved() && ticks < 1000) {
                world.tickNonPassenger(cloud);
                ticks++;
            }
            dump.printf("expiry %s %d %s%n", kind, ticks, cloud.isRemoved());
        }
        try (var file = new DataOutputStream(Files.newOutputStream(Path.of("clouds.nbt")))) {
            NbtIo.write(fixtures, file);
        }
    }

    static void arrowColour(ServerLevel world) {
        var floor = new BlockPos(8, 79, 8);
        world.setBlockAndUpdate(floor, Blocks.STONE.defaultBlockState());
        var stack = PotionContents.createItemStack(Items.TIPPED_ARROW, Potions.SWIFTNESS);
        var arrow = new net.minecraft.world.entity.projectile.arrow.Arrow(world, 8.5, 80.5, 8.5, stack, null);
        arrow.setDeltaMovement(0, -1, 0);
        arrow.tick();
        int ticks = 0;
        while (arrow.getColor() != -1 && ticks < 610) {
            arrow.tick();
            ticks++;
        }
        dump.printf("revert %d %d%n", ticks, arrow.getColor());
        world.removeBlock(floor, false);
    }

    static void potions(ServerLevel world) throws Exception {
        recipes(world);
        standMoves(world);
        packBrews(world);
        prepareImpacts(world);
        waterSplashes(world);
        emptyClouds(world);
        arrowColour(world);
        var target = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8, 80, 8);
        var custom = new PotionContents(Potions.SWIFTNESS).withEffectAdded(
            new MobEffectInstance(MobEffects.POISON, 333, 1));
        for (var id : BuiltInRegistries.POTION.keySet()) {
            var contents = new PotionContents(BuiltInRegistries.POTION.get(id).orElseThrow());
            var tipped = new ItemStack(Items.TIPPED_ARROW);
            tipped.set(DataComponents.POTION_CONTENTS, contents);
            var arrow = new net.minecraft.world.entity.projectile.arrow.Arrow(world, 7, 80, 8, tipped, null);
            dump.printf("base %s %d %d %s%n", id, contents.getColor(), arrow.getColor(), effects(contents.getAllEffects()));
            var scaled = new ArrayList<MobEffectInstance>();
            contents.forEachEffect(scaled::add, 0.125f);
            dump.printf("scale %s %s%n", id, effects(scaled));
        }
        for (var scale : List.of(0.125f, 0.25f, 0.75f)) {
            var stack = new ItemStack(Items.TIPPED_ARROW);
            stack.set(DataComponents.POTION_CONTENTS, custom);
            stack.set(DataComponents.POTION_DURATION_SCALE, scale);
            var arrow = new net.minecraft.world.entity.projectile.arrow.Arrow(world, 7, 80.4, 8, stack, null);
            arrow.setDeltaMovement(1, 0, 0);
            target.discard();
            target = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8, 80, 8);
            target.setHealth(10);
            arrow.tick();
            dump.printf("arrow %s %s%n", scale, effects(target.getActiveEffects()));
            target.removeAllEffects();
            arrow.discard();
        }
        var hit = new net.minecraft.world.phys.EntityHitResult(target);
        var owner = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 1, 80, 8);
        for (var distance : List.of(0.0, 1.0, 2.0, 3.75, 4.0, 4.5, 4.575, 5.0)) {
            var near = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8 + distance, 80, 8);
            var splash = new ItemStack(Items.SPLASH_POTION);
            splash.set(DataComponents.POTION_CONTENTS, custom.withEffectAdded(new MobEffectInstance(MobEffects.INSTANT_DAMAGE, 1)));
            splash.set(DataComponents.POTION_DURATION_SCALE, 0.75f);
            var bottle = new net.minecraft.world.entity.projectile.throwableitemprojectile.ThrownSplashPotion(world, owner, splash);
            bottle.setPos(8, 80, 8);
            bottle.onHitAsPotion(world, splash, hit);
            dump.printf("splash %s %s %s %s%n", distance, near.getHealth(), near.getLastHurtByMob() == owner,
                effects(near.getActiveEffects()));
            near.discard();
            target.removeAllEffects();
        }
        var lingering = new ItemStack(Items.LINGERING_POTION);
        lingering.set(DataComponents.POTION_CONTENTS, custom);
        var bottle = new net.minecraft.world.entity.projectile.throwableitemprojectile.ThrownLingeringPotion(world, owner, lingering);
        bottle.setPos(8, 80, 8);
        bottle.onHitAsPotion(world, lingering, hit);
        var area = target.getBoundingBox().inflate(4);
        var cloud = world.getEntitiesOfClass(net.minecraft.world.entity.AreaEffectCloud.class, area).getFirst();
        for (int tick = 0; tick <= 120; tick++) {
            if (tick > 0) world.tickNonPassenger(cloud);
            dump.printf("cloud %d %s %s %s %s %s%n", tick, cloud.getRadius(), cloud.isWaiting(),
                cloud.isRemoved(), cloud.getOwner() == owner, effects(target.getActiveEffects()));
            target.removeAllEffects();
            if (cloud.isRemoved()) break;
        }
        cloud.discard();
        target.discard();
        var creeper = placeMob(world, EntityTypes.CREEPER.create(world, EntitySpawnReason.COMMAND), 8, 80, 8);
        creeper.addEffect(new MobEffectInstance(MobEffects.POISON, 600, 1));
        creeper.ignite();
        for (int i = 0; i < 40 && !creeper.isRemoved(); i++) world.tickNonPassenger(creeper);
        var smoke = world.getEntitiesOfClass(net.minecraft.world.entity.AreaEffectCloud.class, area).getFirst();
        dump.printf("creeper %s %s %s %s %s %s%n", smoke.getRadius(), smoke.getWaitTime(),
            smoke.getDuration(), smoke.getRadiusOnUse(), smoke.getRadiusPerTick(), smoke.getOwner() == creeper);
        var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8, 80, 8);
        for (int i = 0; i < 11; i++) world.tickNonPassenger(smoke);
        dump.printf("smoke %s%n", effects(pig.getActiveEffects()));
    }

    static void variantSpawns(ServerLevel world) {
        world.getServer().setDifficulty(Difficulty.NORMAL, true);
        var biomes = world.registryAccess().lookupOrThrow(Registries.BIOME);
        for (var type : List.of(EntityTypes.HUSK, EntityTypes.BOGGED, EntityTypes.PARCHED, EntityTypes.DROWNED)) {
            var name = BuiltInRegistries.ENTITY_TYPE.getKey(type);
            for (String region : List.of("river", "ocean")) {
                var biome = biomes.getOrThrow(ResourceKey.create(Registries.BIOME, Identifier.parse(region)));
                for (int y : new int[]{50, 57, 58, 63}) for (boolean sky : List.of(false, true))
                for (int light : new int[]{0, 1}) for (String floor : List.of("dry", "pool", "deep")) {
                    var point = new BlockPos(8, y, 8);
                    var level = (ServerLevelAccessor) Proxy.newProxyInstance(ServerLevelAccessor.class.getClassLoader(),
                        new Class<?>[] {ServerLevelAccessor.class}, (self, method, values) -> {
                            return switch (method.getName()) {
                                case "getBlockState", "getFluidState" -> {
                                    int dy = ((BlockPos)values[0]).getY() - y;
                                    var state = (dy < 0 && !floor.equals("deep") ? Blocks.STONE :
                                        floor.equals("dry") ? Blocks.AIR : Blocks.WATER).defaultBlockState();
                                    yield method.getName().equals("getBlockState") ? state : state.getFluidState();
                                }
                                case "getBiome" -> biome;
                                case "getSeaLevel" -> 63;
                                case "canSeeSky" -> sky;
                                case "getBrightness", "getMaxLocalRawBrightness" -> light;
                                default -> method.isDefault()
                                    ? java.lang.reflect.InvocationHandler.invokeDefault(self, method, values)
                                    : method.invoke(world, values);
                            };
                        });
                    var rng = new LegacyRandomSource(1);
                    int accepted = 0;
                    if (SpawnPlacements.isSpawnPositionOk(type, level, point))
                        for (int i = 0; i < 1024; i++)
                            if (SpawnPlacements.checkSpawnRules(type, level, EntitySpawnReason.NATURAL, point, rng)) accepted++;
                    dump.printf("spawn %s %s %d %s %d %s %d%n", name, region, y, sky, light, floor, accepted);
                }
            }
            var counts = new java.util.TreeMap<String, Integer>();
            var mounts = new java.util.HashSet<Object>();
            for (int i = 0; i < 1024; i++) {
                var mob = type.create(world, EntitySpawnReason.NATURAL);
                mob.setPos(8.5, 50, 8.5);
                mob.finalizeSpawn(world, world.getCurrentDifficultyAt(mob.blockPosition()), EntitySpawnReason.NATURAL, null);
                if (mob.getVehicle() instanceof Mob vehicle && mounts.add(vehicle.getType()))
                    dump.println("mount " + saveMob(world, vehicle));
                counts.merge(mob.getMainHandItem() + " " + mob.getOffhandItem() + " " + (mob.isPassenger() ? mob.getVehicle().getType() : "-") + " " +
                    mob.getPassengers().stream().map(e -> e.getType().toString()).toList(), 1, Integer::sum);
                if (mob.getVehicle() != null) mob.getVehicle().discard();
                mob.getPassengers().forEach(Entity::discard);
                mob.discard();
            }
            dump.printf("equipment %s %s%n", name, counts);
        }
    }

    static void platform(ServerLevel world, int x0, int z0, int x1, int z1, int y) {
        for (var at : BlockPos.betweenClosed(x0, y, z0, x1, y, z1)) world.setBlock(at, Blocks.STONE.defaultBlockState(), Block.UPDATE_CLIENTS);
    }

    static void swimming(ServerLevel world) throws Exception {
        var server = world.getServer();
        server.setDifficulty(Difficulty.NORMAL, true);
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 3);
        var source = server.createCommandSourceStack().withSuppressedOutput();
        var player = new CombatClient().join(world, "Target");
        player.setGameMode(GameType.SPECTATOR);
        platform(world, -24, -24, 24, 24, 59);
        for (var at : BlockPos.betweenClosed(-24, 60, -24, 24, 70, 24)) {
            var block = at.getY() >= 63 ? Blocks.AIR : at.getX() < 0 ? Blocks.STONE : Blocks.WATER;
            world.setBlock(at, block.defaultBlockState(), Block.UPDATE_CLIENTS);
        }
        var walker = EntityTypes.DROWNED.create(world, EntitySpawnReason.COMMAND);
        walker.setPos(-8.5, 63, 0.5);
        world.tickNonPassenger(walker);
        dump.printf("land %b%n", walker.onGround());
        player.teleportTo(-3.5, 63, 0.5);
        for (int depth : new int[]{3, 1}) {
            if (depth == 1) platform(world, 0, -24, 24, 24, 61);
            for (String sky : List.of("day", "night", "storm")) {
                server.getCommands().performPrefixedCommand(source, "time set " + (sky.equals("night") ? "midnight" : "noon"));
                server.getCommands().performPrefixedCommand(source, "weather " + (sky.equals("storm") ? "thunder" : "clear"));
                for (int w = 0; w < 400; w++) world.tick(() -> true);
                world.environmentAttributes().invalidateTickCache();
                for (boolean chase : new boolean[]{false, true}) {
                    player.setGameMode(chase ? GameType.SURVIVAL : GameType.SPECTATOR);
                    for (double x : new double[]{3.5, 9.5}) {
                        var ticks = new ArrayList<Integer>();
                        for (int i = 0; i < 64; i++) {
                            var mob = EntityTypes.DROWNED.create(world, EntitySpawnReason.COMMAND);
                            mob.setPos(x, 62, 0.5);
                            mob.getRandom().setSeed(i * 123L);
                            for (int t = 1; t <= 400; t++) {
                                world.tickNonPassenger(mob);
                                if (mob.getX() < 0) { ticks.add(t); break; }
                            }
                        }
                        java.util.Collections.sort(ticks);
                        dump.printf("bank %d %s %b %.1f %d %d%n", depth, sky, chase, x, ticks.size(),
                            ticks.isEmpty() ? 0 : ticks.get(ticks.size() / 2));
                        dump.flush();
                    }
                }
            }
        }
        server.getPlayerList().remove(player);
        platform(world, -2, -2, 4, 2, 99);
        world.setBlock(new BlockPos(1, 100, 0), Blocks.STONE_SLAB.defaultBlockState(), Block.UPDATE_CLIENTS);
        world.setBlock(new BlockPos(2, 100, 0), Blocks.STONE.defaultBlockState(), Block.UPDATE_CLIENTS);
        var horse = EntityTypes.HORSE.create(world, EntitySpawnReason.COMMAND);
        horse.setPos(0.25, 100, 0.5);
        horse.setOnGround(true);
        horse.move(net.minecraft.world.entity.MoverType.SELF, new Vec3(1.5, -0.08, 0));
        dump.printf("step %s%n", vector(horse.position()));
        for (var at : BlockPos.betweenClosed(-12, 110, -12, 12, 130, 12)) {
            world.setBlock(at, Blocks.WATER.defaultBlockState(), Block.UPDATE_CLIENTS);
        }
        for (var type : List.of(EntityTypes.COD, EntityTypes.TADPOLE, EntityTypes.AXOLOTL)) {
            for (int i = 0; i < 256; i++) {
                var mob = type.create(world, EntitySpawnReason.COMMAND);
                mob.setPos(0.5, 120, 0.5);
                mob.getRandom().setSeed(i * 123L);
                for (int t = 1; t <= 400; t++) {
                    world.tickNonPassenger(mob);
                    var path = mob.getNavigation().getPath();
                    if (path == null) continue;
                    int diagonal = 0;
                    for (int j = 1; j < path.getNodeCount(); j++) {
                        var delta = path.getNodePos(j).subtract(path.getNodePos(j - 1));
                        if (delta.getX() != 0 && delta.getZ() != 0) diagonal++;
                    }
                    int gap = path.getNodePos(path.getNodeCount() - 1).distManhattan(path.getTarget());
                    var to = path.getTarget().subtract(path.getNodePos(0));
                    dump.printf("idle %s %d %d %d %d %d %d %d%n", BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath(),
                        t, path.getNodeCount() - 1, diagonal, gap, to.getX(), to.getY(), to.getZ());
                    break;
                }
            }
        }
    }

    static void variantGroups(ServerLevel world) throws Exception {
        var server = world.getServer();
        server.setDifficulty(Difficulty.NORMAL, true);
        var source = server.createCommandSourceStack().withSuppressedOutput();
        forceArea(world, 3);
        server.getCommands().performPrefixedCommand(source, "gamerule minecraft:spawn_mobs false");
        platform(world, -40, -40, 40, 40, 199);
        var client = new CombatClient();
        var player = client.join(world, "Target");
        player.setGameMode(GameType.SURVIVAL);
        // 1. Drowned and mount targeting on land by time and weather.
        String[][] cases = {{"noon","clear"}, {"noon","thunder"}, {"noon","rain"},
                            {"midnight","clear"}, {"13000","clear"}, {"23000","clear"}};
        for (var c : cases) {
            server.getCommands().performPrefixedCommand(source, "time set " + c[0]);
            server.getCommands().performPrefixedCommand(source, "weather " + c[1]);
            for (int i = 0; i < 400; i++) { world.tick(() -> true); }
            world.environmentAttributes().invalidateTickCache();
            for (var type : List.of(EntityTypes.DROWNED, EntityTypes.CAMEL_HUSK, EntityTypes.ZOMBIE_NAUTILUS, EntityTypes.HUSK)) {
                player.teleportTo(10.5, 200, 0.5);
                player.setHealth(20);
                var mob = type.create(world, EntitySpawnReason.COMMAND);
                mob.setPos(4.5, 200, 0.5);
                world.addFreshEntity(mob);
                double x0 = mob.getX();
                int first = -1;
                for (int t = 1; t <= 100; t++) {
                    world.tickNonPassenger(mob);
                    if (first < 0 && mob.getTarget() != null) first = t;
                }
                dump.printf("target %s %s %s bright=%s first=%d moved=%.3f%n", c[0], c[1], BuiltInRegistries.ENTITY_TYPE.getKey(type),
                    world.isBrightOutside(), first, mob.getX() - x0);
                mob.discard();
            }
        }
        server.getCommands().performPrefixedCommand(source, "weather clear");
        server.getCommands().performPrefixedCommand(source, "time set midnight");
        server.getPlayerList().remove(player);
        // A three-block deep pool with a level bank at sea level.
        platform(world, -24, -24, 24, 24, 59);
        for (var at : BlockPos.betweenClosed(-24, 60, -24, 24, 70, 24)) {
            var block = at.getY() >= 63 ? Blocks.AIR : at.getX() < 0 ? Blocks.STONE : Blocks.WATER;
            world.setBlock(at, block.defaultBlockState(), Block.UPDATE_CLIENTS);
        }
        record Shore(String name, String hour, String weather, boolean fromWater) {}
        for (var c : List.of(
                new Shore("near-day-land", "noon", "clear", false),
                new Shore("near-night-water", "midnight", "clear", true),
                new Shore("near-night-land", "midnight", "clear", false),
                new Shore("storm-noon-land", "noon", "thunder", false))) {
            server.getCommands().performPrefixedCommand(source, "time set " + c.hour());
            server.getCommands().performPrefixedCommand(source, "weather " + c.weather());
            for (int i = 0; i < 400; i++) { world.tick(() -> true); }
            world.environmentAttributes().invalidateTickCache();
            var ticks = new ArrayList<Integer>();
            for (int i = 0; i < 64; i++) {
                var mob = placeMob(world, EntityTypes.DROWNED.create(world, EntitySpawnReason.COMMAND),
                    c.fromWater() ? 3.5 : -3.5, c.fromWater() ? 62 : 63, 0.5);
                for (int t = 0; t < 400; t++) {
                    world.tickNonPassenger(mob);
                    if (c.fromWater() ? mob.getX() < 0 : mob.getX() > 0) { ticks.add(t); break; }
                }
                mob.discard();
            }
            java.util.Collections.sort(ticks);
            dump.printf("shore %s bright=%s crossed=%d/64 median=%s%n", c.name(), world.isBrightOutside(), ticks.size(),
                ticks.isEmpty() ? "-" : ticks.get(ticks.size() / 2));
        }
        // 2. Hand equipment by difficulty.
        for (var difficulty : List.of(Difficulty.NORMAL, Difficulty.HARD)) {
            server.setDifficulty(difficulty, true);
            for (var type : List.of(EntityTypes.HUSK, EntityTypes.ZOMBIE, EntityTypes.DROWNED)) {
                var counts = new java.util.TreeMap<String, Integer>();
                // Fewer can miss a rare weapon altogether.
                for (int i = 0; i < 16384; i++) {
                    var mob = type.create(world, EntitySpawnReason.NATURAL);
                    mob.setPos(8.5, 50, 8.5);
                    mob.finalizeSpawn(world, world.getCurrentDifficultyAt(mob.blockPosition()), EntitySpawnReason.NATURAL, null);
                    String key = BuiltInRegistries.ITEM.getKey(mob.getMainHandItem().getItem()).getPath() + (mob.isPassenger() ? "+mounted" : "")
                        + (mob.getItemBySlot(EquipmentSlot.HEAD).isEmpty() ? "" : "+armour");
                    counts.merge(key, 1, Integer::sum);
                    var vehicle = mob.getVehicle(); if (vehicle != null) { vehicle.getPassengers().forEach(Entity::discard); vehicle.discard(); }
                    mob.discard();
                }
                dump.printf("equip %s %s %s%n", difficulty, BuiltInRegistries.ENTITY_TYPE.getKey(type), counts);
            }
        }
        server.setDifficulty(Difficulty.NORMAL, true);
        // 3. Drops when a player kills each mount, and a husk riding a camel husk.
        var killer = new CombatClient().join(world, "Killer");
        killer.teleportTo(0.5, 200, -10.5);
        for (var type : List.of(EntityTypes.CAMEL_HUSK, EntityTypes.ZOMBIE_NAUTILUS, EntityTypes.HUSK)) {
            for (boolean mounted : List.of(false, true)) {
                if (mounted && type != EntityTypes.HUSK) continue;
                var totals = new java.util.TreeMap<String, Integer>();
                for (int i = 0; i < 256; i++) {
                    var mob = placeMob(world, type.create(world, EntitySpawnReason.COMMAND), 20.5, 200, 20.5);
                    Mob camel = null;
                    if (mounted) {
                        camel = placeMob(world, EntityTypes.CAMEL_HUSK.create(world, EntitySpawnReason.COMMAND), 20.5, 200, 20.5);
                        mob.startRiding(camel, true, true);
                    }
                    mob.hurtServer(world, world.damageSources().playerAttack(killer), 1000);
                    for (var item : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, mob.getBoundingBox().inflate(4))) {
                        totals.merge(BuiltInRegistries.ITEM.getKey(item.getItem().getItem()).getPath(), item.getItem().getCount(), Integer::sum);
                        item.discard();
                    }
                    for (var orb : world.getEntitiesOfClass(net.minecraft.world.entity.ExperienceOrb.class, mob.getBoundingBox().inflate(4))) {
                        totals.merge("xp", orb.getValue(), Integer::sum);
                        orb.discard();
                    }
                    if (camel != null) camel.discard();
                    mob.discard();
                }
                dump.printf("drops %s mounted=%s %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(type), mounted, totals);
            }
        }
        server.getPlayerList().remove(killer);
        // 4. Seat offsets.
        for (float yaw : new float[]{0, 90, 37}) {
            var camel = placeMob(world, EntityTypes.CAMEL_HUSK.create(world, EntitySpawnReason.COMMAND), 0.5, 200, 0.5);
            camel.setYRot(yaw); camel.yBodyRot = yaw; camel.yRotO = yaw;
            var husk = EntityTypes.HUSK.create(world, EntitySpawnReason.COMMAND);
            husk.setPos(0.5, 200, 0.5); world.addFreshEntity(husk); husk.startRiding(camel, true, true);
            var parched = EntityTypes.PARCHED.create(world, EntitySpawnReason.COMMAND);
            parched.setPos(0.5, 200, 0.5); world.addFreshEntity(parched); parched.startRiding(camel, true, true);
            camel.positionRider(husk); camel.positionRider(parched);
            dump.printf(java.util.Locale.ROOT, "seat camel yaw=%.0f husk=%.4f,%.4f,%.4f parched=%.4f,%.4f,%.4f%n", yaw,
                husk.getX() - camel.getX(), husk.getY() - camel.getY(), husk.getZ() - camel.getZ(),
                parched.getX() - camel.getX(), parched.getY() - camel.getY(), parched.getZ() - camel.getZ());
            camel.ejectPassengers(); husk.discard(); parched.discard();
            var solo = EntityTypes.HUSK.create(world, EntitySpawnReason.COMMAND);
            solo.setPos(0.5, 200, 0.5); world.addFreshEntity(solo); solo.startRiding(camel, true, true);
            camel.positionRider(solo);
            dump.printf(java.util.Locale.ROOT, "seat camel-solo yaw=%.0f husk=%.4f,%.4f,%.4f%n", yaw,
                solo.getX() - camel.getX(), solo.getY() - camel.getY(), solo.getZ() - camel.getZ());
            camel.ejectPassengers(); solo.discard(); camel.discard();
            var nautilus = placeMob(world, EntityTypes.ZOMBIE_NAUTILUS.create(world, EntitySpawnReason.COMMAND), 0.5, 200, 0.5);
            nautilus.setYRot(yaw); nautilus.yBodyRot = yaw; nautilus.yRotO = yaw;
            var drowned = EntityTypes.DROWNED.create(world, EntitySpawnReason.COMMAND);
            drowned.setPos(0.5, 200, 0.5); world.addFreshEntity(drowned); drowned.startRiding(nautilus, true, true);
            nautilus.positionRider(drowned);
            dump.printf(java.util.Locale.ROOT, "seat nautilus yaw=%.0f drowned=%.4f,%.4f,%.4f%n", yaw,
                drowned.getX() - nautilus.getX(), drowned.getY() - nautilus.getY(), drowned.getZ() - nautilus.getZ());
            nautilus.ejectPassengers(); drowned.discard(); nautilus.discard();
        }
    }

    static void companionSpawns(ServerLevel world) {
        var biomes = world.registryAccess().lookupOrThrow(Registries.BIOME);
        for (var biome : biomes.listElements().toList()) {
            var entry = biome.value().getAttributes().get(net.minecraft.world.attribute.EnvironmentAttributes.NATURAL_MOB_SPAWNS);
            if (entry == null) continue;
            var settings = entry.applyModifier(net.minecraft.world.level.biome.MobSpawnSettings.EMPTY);
            for (var category : List.of(MobCategory.CREATURE, MobCategory.MONSTER)) {
                for (var row : settings.getMobsToSpawn(category).unwrap()) {
                    var spawn = row.value();
                    if (List.of(EntityTypes.CAT, EntityTypes.WOLF, EntityTypes.OCELOT, EntityTypes.PARROT).contains(spawn.type())) {
                        dump.printf("pack %s %s %s %d %d %d%n", biome.getRegisteredName(), category,
                            BuiltInRegistries.ENTITY_TYPE.getKey(spawn.type()), row.weight(),
                            spawn.count().minInclusive(), spawn.count().maxInclusive());
                    }
                }
            }
        }
        var hut = world.registryAccess().lookupOrThrow(Registries.STRUCTURE)
            .getOrThrow(ResourceKey.create(Registries.STRUCTURE, Identifier.parse("swamp_hut"))).value();
        for (var row : hut.spawnOverrides().get(MobCategory.CREATURE).spawns().unwrap()) {
            dump.println("hut " + BuiltInRegistries.ENTITY_TYPE.getKey(row.value().type()));
        }
    }

    static void companions(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 1);
        var client = new CombatClient();
        var player = client.join(world, "Keeper");
        server.setDifficulty(Difficulty.NORMAL, true);
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "fill 0 79 0 31 79 15 stone");
        player.setPos(8.5, 80, 8.5);
        player.setOnGround(true);
        CompoundTag savedWolf = null;
        for (var type : List.of(EntityTypes.OCELOT, EntityTypes.CAT, EntityTypes.WOLF, EntityTypes.PARROT)) {
            Mob mob = placeMob(world, type.create(world, EntitySpawnReason.COMMAND), 8.5, 80, 7.5);
            var name = BuiltInRegistries.ENTITY_TYPE.getKey(type);
            dump.printf("stats %s %s %s %s %s %s %s%n", name,
                mob.getMaxHealth(), mob.getAttributeValue(Attributes.MOVEMENT_SPEED),
                mob.getAttributeValue(Attributes.FOLLOW_RANGE), mob.getBbWidth(), mob.getBbHeight(), mob.getEyeHeight());
            var food = type == EntityTypes.WOLF ? Items.BONE : type == EntityTypes.PARROT
                    ? Items.WHEAT_SEEDS : Items.COD;
            var dye = BuiltInRegistries.ITEM.getValue(Identifier.parse("blue_dye"));
            mob.setNoGravity(false);
            player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(food, 64));
            if (type == EntityTypes.OCELOT) {
                player.teleportTo(8.5, 80, 12.5);
                for (int i = 0; i < 200 && mob.distanceTo(player) > 2.8; i++) {
                    world.tick(() -> true);
                }
                dump.println("approached " + (mob.distanceTo(player) < 3));
            }
            for (var item : List.of(food, dye, Items.WOLF_ARMOR, Items.AIR)) {
                if (item != food && type != EntityTypes.WOLF && type != EntityTypes.CAT) continue;
                if (item == Items.WOLF_ARMOR && type != EntityTypes.WOLF) continue;
                for (int i = 0; i < 64; i++) {
                    player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(item));
                    mob.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
                    var tag = saveMob(world, mob);
                    if (item != food || tag.contains("Owner") || tag.getBooleanOr("Trusting", false)) break;
                }
                var tag = saveMob(world, mob);
                dump.printf("use %s %s %s %s %s %s %s %s%n", name, item, tag.contains("Owner"),
                    tag.getBooleanOr("Trusting", false), tag.getBooleanOr("Sitting", false),
                    tag.getByteOr("CollarColor", (byte)-1), mob.getMaxHealth(),
                    !mob.getItemBySlot(EquipmentSlot.BODY).isEmpty());
            }
            if (type == EntityTypes.CAT || type == EntityTypes.WOLF) {
                player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(type == EntityTypes.CAT ? Items.COD : Items.BEEF));
                mob.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
                dump.printf("love %s %d%n", name, saveMob(world, mob).getIntOr("InLove", 0));
            }
            if (type == EntityTypes.WOLF) {
                savedWolf = saveMob(world, mob);
                mob.hurtServer(world, world.damageSources().generic(), 3.5f);
                dump.printf("armour %s %d%n", mob.getHealth(), mob.getItemBySlot(EquipmentSlot.BODY).getDamageValue());
                var attacker = placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 10.5, 80, 8.5);
                attacker.setNoAi(true);
                player.tickCount += 40;
                player.hurtServer(world, world.damageSources().mobAttack(attacker), 2);
                for (int i = 0; i < 30 && mob.getTarget() == null; i++) world.tick(() -> true);
                dump.println("defence " + (mob.getTarget() == attacker));
                attacker.discard();
            }
            player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
            player.setPos(26.5, 80, 8.5);
            // Record the first arrival, before an idle stroll can move the animal away.
            boolean leapt = false;
            for (int i = 0; i < 200 && !mob.isRemoved() && mob.distanceTo(player) >= 6; i++) {
                var from = mob.position();
                world.tickNonPassenger(mob);
                leapt |= mob.position().distanceTo(from) > 2;
            }
            // An ocelot has no owner to follow. A stroll can end anywhere, so record
            // that it never teleports instead.
            if (type == EntityTypes.OCELOT) dump.printf("teleports %s %s%n", name, leapt);
            else dump.printf("near %s %s%n", name, mob.distanceTo(player) < 6 || mob.isRemoved());
            if (type == EntityTypes.PARROT) {
                player.teleportTo(26.5, 80, 8.5);
                // It lands when it happens to choose to, so give it a minute.
                for (int i = 0; i < 1200 && !mob.isRemoved(); i++) {
                    player.setOnGround(true);
                    if (i >= 110) player.setPos(mob.position());
                    world.tick(() -> true);
                }
                var out = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                player.saveWithoutId(out);
                var tag = out.buildResult();
                dump.println("shoulder " + tag.contains("ShoulderEntityLeft") + " " + tag.contains("ShoulderEntityRight"));
                var zombie = placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 25.5, 80, 8.5);
                client.events.clear();
                for (int attempt = 0; attempt < 512; attempt++) {
                    if (net.minecraft.world.entity.animal.parrot.Parrot.imitateNearbyMobs(world, player)) break;
                }
                dump.println("imitate " + client.events.stream().filter(e -> e.contains("imitate")).findFirst().orElse("none"));
                zombie.discard();
            }
            mob.discard();
            player.setPos(8.5, 80, 8.5);
        }
        var first = placeMob(world, EntityTypes.WOLF.create(world, EntitySpawnReason.COMMAND), 6.5, 80, 8.5);
        var second = placeMob(world, EntityTypes.WOLF.create(world, EntitySpawnReason.COMMAND), 4.5, 80, 8.5);
        first.setNoGravity(false);
        second.setNoGravity(false);
        world.tick(() -> true);
        first.hurtServer(world, world.damageSources().playerAttack(player), 1);
        for (int i = 0; i < 10; i++) {
            world.tick(() -> true);
        }
        dump.println("pack " + (first.getTarget() == player) + " " + (second.getTarget() == player));
        first.discard();
        second.discard();
        player.setGameMode(GameType.SPECTATOR);
        var cat = placeMob(world, EntityTypes.CAT.create(world, EntitySpawnReason.COMMAND), 8.5, 80, 8.5);
        cat.setNoAi(true);
        var creeper = placeMob(world, EntityTypes.CREEPER.create(world, EntitySpawnReason.COMMAND), 9.5, 80, 8.5);
        creeper.setNoGravity(false);
        // Once away it can stroll back, so stop as soon as it has fled.
        for (int i = 0; i < 200 && !creeper.isRemoved() && creeper.distanceTo(cat) <= 3; i++) world.tick(() -> true);
        dump.println("avoid " + (creeper.distanceTo(cat) > 3));
        creeper.discard();
        cat.discard();
        var profile = player.getGameProfile();
        server.getPlayerList().remove(player);
        var input = TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), savedWolf);
        var restored = (Mob) net.minecraft.world.entity.EntityType.loadEntityRecursive(input, world, EntitySpawnReason.LOAD, e -> e);
        if (!world.addFreshEntity(restored)) throw new IllegalStateException("Wolf reload failed");
        for (int i = 0; i < 20; i++) world.tickNonPassenger(restored);
        var offline = saveMob(world, restored);
        var keeper = new CombatClient().join(world, profile);
        keeper.setPos(26.5, 80, 8.5);
        for (int i = 0; i < 200 && restored.distanceTo(keeper) >= 6; i++) world.tickNonPassenger(restored);
        dump.printf("reload %s %s %s%n", offline.get("Owner").equals(savedWolf.get("Owner")),
            !restored.getItemBySlot(EquipmentSlot.BODY).isEmpty(), restored.distanceTo(keeper) < 6);
        server.getPlayerList().remove(keeper);
    }

    static void cmd(ServerLevel world, String c) {
        var server = world.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), c);
    }

    static String ownerNbt(ServerPlayer p) {
        int[] a = net.minecraft.core.UUIDUtil.uuidToIntArray(p.getUUID());
        return "Owner:[I;" + a[0] + "," + a[1] + "," + a[2] + "," + a[3] + "]";
    }

    static <T extends Mob> T only(ServerLevel world, net.minecraft.world.entity.EntityType<T> type, String tag) {
        var list = world.getEntities(type, new net.minecraft.world.phys.AABB(-64, 60, -64, 64, 120, 64), e -> e.entityTags().contains(tag));
        return list.get(0);
    }

    static void tickN(ServerLevel world, int n) { for (int i = 0; i < n; i++) world.tick(() -> true); }

    static void clearMobs(ServerLevel world) { cmd(world, "kill @e[type=!player]"); cmd(world, "kill @e[type=item]"); tickN(world, 25); }

    static void skelFamily(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 2);
        server.setDifficulty(Difficulty.NORMAL, true);
        cmd(world, "fill -20 79 -20 40 79 30 stone");
        cmd(world, "fill -20 80 -20 40 89 30 air");
        cmd(world, "time set midnight");
        var player = new CombatClient().join(world, "Keeper");
        player.setGameMode(GameType.CREATIVE);
        player.teleportTo(30.5, 80, 25.5);
        for (String prey : List.of("skeleton", "stray", "bogged", "wither_skeleton", "parched")) {
            for (boolean owned : List.of(false, true)) {
                clearMobs(world);
                player.teleportTo(4.5, 80, 9.5);
                String owner = owned ? ownerNbt(player) + "," : "";
                cmd(world, "summon wolf 4.5 80 4.5 {" + owner + "Tags:[\"a\"]}");
                cmd(world, "summon " + prey + " 9.5 80 4.5 {Tags:[\"b\"],PersistenceRequired:1b,NoAI:1b}");
                Mob a = only(world, EntityTypes.WOLF, "a");
                String target = "none";
                for (int i = 0; i < 600 && target.equals("none"); i++) {
                    world.tick(() -> true);
                    if (a.getTarget() != null) target = BuiltInRegistries.ENTITY_TYPE.getKey(a.getTarget().getType()).toString();
                }
                dump.printf("hunt wolf owned %b prey %s target %s%n", owned, prey, target);
            }
            clearMobs(world);
            cmd(world, "summon wolf 4.5 80 4.5 {NoAI:1b,Tags:[\"a\"]}");
            var type = (net.minecraft.world.entity.EntityType<Mob>) BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(prey));
            for (int trial = 0; trial < 256; trial++) {
                cmd(world, "summon " + prey + " 7.5 80 4.5 {Tags:[\"b\"],PersistenceRequired:1b}");
                Mob sk = only(world, type, "b");
                int first = 0;
                for (int tick = 1; tick <= 60; tick++) {
                    world.tick(() -> true);
                    if (sk.getX() > 7.51) {
                        first = tick;
                        break;
                    }
                }
                dump.printf("family flee %s %d %d%n", prey, trial, first);
                sk.discard();
            }
        }
        server.getPlayerList().remove(player);
    }

    static void tamePack(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 2);
        server.setDifficulty(Difficulty.NORMAL, true);
        cmd(world, "fill -20 79 -20 40 79 30 stone");
        cmd(world, "fill -20 80 -20 40 89 30 air");
        var player = new CombatClient().join(world, "Keeper");
        player.teleportTo(8.5, 80, 14.5);
        player.setGameMode(GameType.SURVIVAL);
        var other = new CombatClient().join(world, "Stranger");
        other.teleportTo(10.5, 80, 8.5);
        other.setGameMode(GameType.SURVIVAL);
        String own = ownerNbt(player);
        for (int trial = 0; trial < 3; trial++) {
            clearMobs(world);
            // Keep the attacker alive and in range for each independent pack.
            other.setHealth(other.getMaxHealth());
            other.teleportTo(10.5, 80, 8.5);
            cmd(world, "summon wolf 6.5 80 8.5 {" + own + ",Tags:[\"a\"]}");
            cmd(world, "summon wolf 4.5 80 8.5 {" + own + ",Tags:[\"b\"]}");
            cmd(world, "summon wolf 2.5 80 8.5 {Tags:[\"c\"]}");
            Mob a = only(world, EntityTypes.WOLF, "a");
            Mob b = only(world, EntityTypes.WOLF, "b");
            Mob c = only(world, EntityTypes.WOLF, "c");
            tickN(world, 5);
            a.hurtServer(world, world.damageSources().playerAttack(other), 1);
            String tb = "none", tc = "none";
            for (int i = 0; i < 40; i++) {
                world.tick(() -> true);
                if (b.getTarget() != null) tb = b.getTarget().getName().getString();
                if (c.getTarget() != null) tc = c.getTarget().getName().getString();
            }
            dump.println("tamepack sibling " + tb + " wild " + tc + " angerB " + saveMob(world, b).getLongOr("anger_end_time", -1));
            // A stranger hits the wild wolf: does a tame wolf join?
            clearMobs(world);
            other.setHealth(other.getMaxHealth());
            other.teleportTo(10.5, 80, 8.5);
            cmd(world, "summon wolf 6.5 80 8.5 {Tags:[\"c\"]}");
            cmd(world, "summon wolf 4.5 80 8.5 {" + own + ",Tags:[\"b\"]}");
            cmd(world, "summon wolf 2.5 80 8.5 {Tags:[\"d\"]}");
            c = only(world, EntityTypes.WOLF, "c");
            b = only(world, EntityTypes.WOLF, "b");
            Mob d = only(world, EntityTypes.WOLF, "d");
            tickN(world, 5);
            c.hurtServer(world, world.damageSources().playerAttack(other), 1);
            tb = "none"; String td = "none";
            for (int i = 0; i < 40; i++) {
                world.tick(() -> true);
                if (b.getTarget() != null) tb = b.getTarget().getName().getString();
                if (d.getTarget() != null) td = d.getTarget().getName().getString();
            }
            dump.println("wildpack tame " + tb + " wild " + td);
        }
        server.getPlayerList().remove(player);
        server.getPlayerList().remove(other);
    }

    static void catPlots(ServerLevel world) throws Exception {
        // Keep the observer alive through both nights of coat sampling.
        cmd(world, "difficulty peaceful");
        forceArea(world, 3);
        var player = new CombatClient().join(world, "Keeper");
        player.teleportTo(0.5, 80, 0.5);
        cmd(world, "fill -32 79 -32 32 79 32 stone");
        var area = new net.minecraft.world.phys.AABB(-32, 78, -32, 32, 84, 32);
        var poi = world.getPoiManager();
        var home = net.minecraft.world.entity.ai.village.poi.PoiTypes.HOME;
        for (int beds = 0; beds <= 5; beds++) {
            if (beds > 0) {
                var pos = new BlockPos(18 + beds, 80, 20);
                poi.add(pos, home);
                poi.take(h -> h.equals(home), (h,p) -> p.equals(pos), pos, 1).orElseThrow();
                poi.tick(() -> true);
            }
            for (int i = 0; i < 500; i++) new net.minecraft.world.entity.npc.CatSpawner().tick(world, true);
            var cats = world.getEntities(EntityTypes.CAT, area, e -> true);
            dump.println("village " + beds + " cats " + cats.size());
            cats.forEach(Entity::discard);
        }
        for (int beds = 1; beds <= 5; beds++) poi.remove(new BlockPos(18 + beds, 80, 20));
        world.getEntities(EntityTypes.CAT, area, e -> true).forEach(Entity::discard);
        var hut = world.registryAccess().lookupOrThrow(Registries.STRUCTURE).get(Identifier.parse("swamp_hut")).orElseThrow().value();
        var piece = new net.minecraft.world.level.levelgen.structure.structures.SwampHutPiece(world.getRandom(), -24, -24);
        piece.move(0, 79 - piece.getBoundingBox().minY(), 0);
        var chunk = world.getChunk(-2, -2);
        var start = new net.minecraft.world.level.levelgen.structure.StructureStart(hut, chunk.getPos(), 0,
            new net.minecraft.world.level.levelgen.structure.pieces.PiecesContainer(List.of(piece)));
        world.structureManager().setStartForStructure(hut, start, chunk);
        world.structureManager().addReferenceForStructure(hut, (-2L << 32) | 0xfffffffeL, chunk);
        for (int i = 0; i < 500; i++) new net.minecraft.world.entity.npc.CatSpawner().tick(world, true);
        var cats = world.getEntities(EntityTypes.CAT, area, e -> e.getX() < 0 && e.getZ() < 0);
        dump.println("hut cats " + cats.size());
        for (long day : new long[]{0, 1}) {
            cmd(world, "time set " + (day * 24000 + 18000));
            var hist = new java.util.TreeMap<String, Integer>();
            for (int n = 0; n < 256; n++) {
                world.getEntities(EntityTypes.CAT, area, e -> true).forEach(Entity::discard);
                tickN(world, 1);
                for (int i = 0; i < 2000 && world.getEntities(EntityTypes.CAT, area, e -> true).isEmpty(); i++)
                    new net.minecraft.world.entity.npc.CatSpawner().tick(world, true);
                for (var c : world.getEntities(EntityTypes.CAT, area, e -> true))
                    hist.merge(saveMob(world, c).getStringOr("variant", "?") + (c.getX() < 0 && c.getZ() < 0 ? "@hut" : "@out"), 1, Integer::sum);
            }
            dump.println("hutcoat day " + day + " " + hist);
        }
        world.getServer().getPlayerList().remove(player);
    }

    static void companionBehaviour(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 2);
        server.setDifficulty(Difficulty.NORMAL, true);
        cmd(world, "fill -20 79 -20 40 79 30 stone");
        cmd(world, "fill -20 80 -20 40 89 30 air");
        cmd(world, "time set midnight");
        var client = new CombatClient();
        var player = client.join(world, "Keeper");
        player.setPos(8.5, 80, 8.5);
        player.setOnGround(true);
        String own = ownerNbt(player);
        // Breeding offspring: tamed wolves and cats, trusting ocelots.
        String[][] species = {
            {"wolf", "variant:\"minecraft:ashen\",CollarColor:1b", "variant:\"minecraft:rusty\",CollarColor:2b", "beef"},
            {"cat", "variant:\"minecraft:tabby\",CollarColor:1b", "variant:\"minecraft:black\",CollarColor:2b", "cod"},
            {"ocelot", "Trusting:1b", "Trusting:1b", "cod"},
        };
        for (var sp : species) {
            for (int trial = 0; trial < 8; trial++) {
                clearMobs(world);
                String o = sp[0].equals("ocelot") ? "" : own + ",";
                cmd(world, "summon " + sp[0] + " 7.5 80 9.5 {" + o + sp[1] + ",Tags:[\"a\"]}");
                cmd(world, "summon " + sp[0] + " 9.5 80 9.5 {" + o + sp[2] + ",Tags:[\"b\"]}");
                var type = (net.minecraft.world.entity.EntityType<Mob>) BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(sp[0]));
                Mob a = only(world, type, "a"), b = only(world, type, "b");
                for (Mob m : List.of(a, b)) {
                    player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(BuiltInRegistries.ITEM.getValue(Identifier.parse(sp[3])), 4));
                    var r = m.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
                    dump.printf("breedfeed %s %s %s%n", sp[0], r, saveMob(world, m).getIntOr("InLove", 0));
                }
                Mob child = null;
                for (int i = 0; i < 600 && child == null; i++) {
                    world.tick(() -> true);
                    var kids = world.getEntities(type, new net.minecraft.world.phys.AABB(-64, 60, -64, 64, 120, 64), e -> e.isBaby());
                    if (!kids.isEmpty()) child = kids.get(0);
                }
                if (child == null) { dump.println("breed " + sp[0] + " none"); continue; }
                var t = saveMob(world, child);
                t.remove("UUID"); t.remove("Pos"); t.remove("Motion"); t.remove("Rotation"); t.remove("Brain"); t.remove("attributes"); t.remove("FallDistance"); t.remove("Air");
                dump.printf("breed %s child %s%n", sp[0], t);
                dump.printf("breed %s parents %d %d hp %s%n", sp[0], saveMob(world, a).getIntOr("Age", 0), saveMob(world, b).getIntOr("Age", 0), child.getMaxHealth());
            }
        }
        // A sitting partner.
        clearMobs(world);
        cmd(world, "summon wolf 7.5 80 9.5 {" + own + ",Tags:[\"a\"]}");
        cmd(world, "summon wolf 9.5 80 9.5 {" + own + ",Sitting:1b,Tags:[\"b\"]}");
        {
            Mob a = only(world, EntityTypes.WOLF, "a"), b = only(world, EntityTypes.WOLF, "b");
            for (Mob m : List.of(a, b)) {
                player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.BEEF, 4));
                m.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
            }
            dump.printf("sitbreed love %d %d sit %s%n", saveMob(world, a).getIntOr("InLove", 0), saveMob(world, b).getIntOr("InLove", 0), saveMob(world, b).getBooleanOr("Sitting", false));
            tickN(world, 400);
            dump.println("sitbreed babies " + world.getEntities(EntityTypes.WOLF, new net.minecraft.world.phys.AABB(-64, 60, -64, 64, 120, 64), e -> e.isBaby()).size());
        }
        // Healing.
        for (var sp : List.of(new String[]{"wolf", "beef"}, new String[]{"wolf", "cooked_beef"}, new String[]{"wolf", "bone"}, new String[]{"cat", "cod"}, new String[]{"cat", "cooked_cod"})) {
            clearMobs(world);
            cmd(world, "summon " + sp[0] + " 7.5 80 9.5 {" + own + ",Tags:[\"a\"]}");
            var type = (net.minecraft.world.entity.EntityType<Mob>) BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(sp[0]));
            Mob a = only(world, type, "a");
            a.setHealth(4);
            player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(BuiltInRegistries.ITEM.getValue(Identifier.parse(sp[1])), 4));
            var r = a.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
            dump.printf("heal %s %s %s health %s count %d sit %s%n", sp[0], sp[1], r, a.getHealth(), player.getMainHandItem().getCount(), saveMob(world, a).getBooleanOr("Sitting", false));
        }
        // A cookie.
        clearMobs(world);
        cmd(world, "summon parrot 7.5 80 9.5 {Tags:[\"a\"]}");
        {
            Mob a = only(world, EntityTypes.PARROT, "a");
            player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.COOKIE, 4));
            a.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
            var src = a.getLastDamageSource();
            dump.printf("cookie dead %s source %s by %s poison %s count %d%n", a.isDeadOrDying(), src == null ? "none" : src.typeHolder().getRegisteredName(),
                src == null || src.getEntity() == null ? "none" : src.getEntity().getName().getString(), a.hasEffect(MobEffects.POISON), player.getMainHandItem().getCount());
        }
        // Shoulder release.
        String[] cases = {"still", "fall03", "fall06", "feetwater", "hurt", "sneak"};
        for (var c : cases) {
            clearMobs(world);
            cmd(world, "fill 6 80 6 10 82 10 air");
            player.teleportTo(8.5, 80, 8.5);
            player.setOnGround(true);
            player.fallDistance = 0;
            cmd(world, "summon parrot 8.5 80 8.5 {" + own + ",Variant:3,Tags:[\"a\"]}");
            Mob a = only(world, EntityTypes.PARROT, "a");
            var bird = saveMob(world, a);
            boolean set = player.setEntityOnShoulder(bird);
            a.discard();
            switch (c) {
                case "fall03" -> { player.setOnGround(false); player.fallDistance = 0.3; }
                case "fall06" -> { player.setOnGround(false); player.fallDistance = 0.6; }
                case "feetwater" -> cmd(world, "setblock 8 80 8 water");
                case "hurt" -> { player.hurtServer(world, world.damageSources().generic(), 1); }
                case "sneak" -> player.setShiftKeyDown(true);
                default -> {}
            }
            for (int i = 0; i < 2; i++) { player.doTick(); }
            var out = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
            player.saveWithoutId(out);
            var tag = out.buildResult();
            dump.printf("shoulder %s set %s kept %s parrots %d%n", c, set, tag.contains("ShoulderEntityLeft"),
                world.getEntities(EntityTypes.PARROT, new net.minecraft.world.phys.AABB(-64, 60, -64, 64, 120, 64), e -> true).size());
            player.setShiftKeyDown(false);
            cmd(world, "setblock 8 80 8 air");
        }
        // Wild avoidance of a still player.
        for (var sp : List.of("cat", "ocelot")) {
            clearMobs(world);
            player.teleportTo(8.5, 80, 8.5);
            player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
            cmd(world, "summon " + sp + " 8.5 80 16.5 {Tags:[\"a\"]}");
            var type = (net.minecraft.world.entity.EntityType<Mob>) BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(sp));
            Mob a = only(world, type, "a");
            double start = a.distanceTo(player), max = start, min = start;
            for (int i = 0; i < 200; i++) { world.tick(() -> true); max = Math.max(max, a.distanceTo(player)); min = Math.min(min, a.distanceTo(player)); }
            dump.printf("avoid %s start %.2f min %.2f max %.2f%n", sp, start, min, max);
        }
        // Hunting.
        String[][] hunts = {{"wolf", "", "sheep"}, {"wolf", "", "skeleton"}, {"wolf", own, "skeleton"}, {"wolf", own, "sheep"}, {"ocelot", "", "chicken"}, {"cat", "", "chicken"}};
        for (var h : hunts) {
            clearMobs(world);
            // A distant owner can take the wolf out of the plot before it looks for prey.
            if (h[1].isEmpty()) player.teleportTo(30.5, 80, 25.5);
            else player.teleportTo(4.5, 80, 9.5);
            cmd(world, "summon " + h[0] + " 4.5 80 4.5 {" + h[1] + (h[1].isEmpty() ? "" : ",") + "Tags:[\"a\"]}");
            cmd(world, "summon " + h[2] + " 9.5 80 4.5 {Tags:[\"b\"],PersistenceRequired:1b,NoAI:1b}");
            var type = (net.minecraft.world.entity.EntityType<Mob>) BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(h[0]));
            Mob a = only(world, type, "a");
            String target = "none";
            for (int i = 0; i < 600 && target.equals("none"); i++) {
                world.tick(() -> true);
                if (a.getTarget() != null) target = BuiltInRegistries.ENTITY_TYPE.getKey(a.getTarget().getType()).toString();
            }
            dump.printf("hunt %s owned %s prey %s target %s%n", h[0], !h[1].isEmpty(), h[2], target);
        }
        // Defence against another player and retaliation by a tame wolf.
        clearMobs(world);
        player.teleportTo(8.5, 80, 8.5);
        var other = new CombatClient().join(world, "Stranger");
        other.teleportTo(10.5, 80, 8.5);
        other.setGameMode(GameType.SURVIVAL);
        player.setGameMode(GameType.SURVIVAL);
        cmd(world, "summon wolf 6.5 80 8.5 {" + own + ",Tags:[\"a\"]}");
        {
            Mob a = only(world, EntityTypes.WOLF, "a");
            player.tickCount += 40;
            player.hurtServer(world, world.damageSources().playerAttack(other), 1);
            String target = "none";
            for (int i = 0; i < 40 && target.equals("none"); i++) { world.tick(() -> true); if (a.getTarget() != null) target = a.getTarget().getName().getString(); }
            dump.println("pvp defence " + target);
            a.setTarget(null);
            tickN(world, 5);
            a.hurtServer(world, world.damageSources().playerAttack(other), 1);
            target = "none";
            for (int i = 0; i < 40 && target.equals("none"); i++) { world.tick(() -> true); if (a.getTarget() != null) target = a.getTarget().getName().getString(); }
            dump.println("tame retaliate " + target + " angry " + saveMob(world, a).getLongOr("anger_end_time", -1));
        }
        // Owner attack: does the tame wolf's grudge show as anger?
        clearMobs(world);
        cmd(world, "summon wolf 6.5 80 8.5 {" + own + ",Tags:[\"a\"]}");
        cmd(world, "summon pig 10.5 80 8.5 {Tags:[\"b\"],NoAI:1b}");
        {
            Mob a = only(world, EntityTypes.WOLF, "a");
            Mob pig = only(world, EntityTypes.PIG, "b");
            player.teleportTo(9.5, 80, 8.5);
            player.attack(pig);
            String target = "none";
            for (int i = 0; i < 40 && target.equals("none"); i++) { world.tick(() -> true); if (a.getTarget() != null) target = BuiltInRegistries.ENTITY_TYPE.getKey(a.getTarget().getType()).toString(); }
            var t = saveMob(world, a);
            dump.println("owner attack " + target + " anger " + t.getLongOr("anger_end_time", -1) + " angry_at " + t.contains("angry_at"));
        }
        // Parrot follow distance.
        clearMobs(world);
        player.teleportTo(8.5, 80, 8.5);
        cmd(world, "summon parrot 11.5 80 8.5 {" + own + ",Tags:[\"a\"]}");
        {
            Mob a = only(world, EntityTypes.PARROT, "a");
            double min = 99;
            for (int i = 0; i < 100; i++) { world.tick(() -> true); min = Math.min(min, a.distanceTo(player)); }
            dump.printf("parrot follow min %.2f%n", min);
        }
        // Taming a cat from five blocks.
        clearMobs(world);
        cmd(world, "summon cat 8.5 80 13.5 {NoAI:1b,Tags:[\"a\"]}");
        {
            Mob a = only(world, EntityTypes.CAT, "a");
            boolean tamed = false;
            for (int i = 0; i < 64 && !tamed; i++) {
                player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.COD, 4));
                a.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
                tamed = saveMob(world, a).contains("Owner");
            }
            dump.println("cat far tame " + tamed);
        }
        server.getPlayerList().remove(other);
        server.getPlayerList().remove(player);
    }

    static void companionDetails(ServerLevel world) throws Exception {
        var server = world.getServer();
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, server);
        forceArea(world, 2);
        server.setDifficulty(Difficulty.NORMAL, true);
        cmd(world, "fill -20 79 -20 40 79 30 stone");
        cmd(world, "fill -20 80 -20 40 89 30 air");
        cmd(world, "time set midnight");
        var client = new CombatClient();
        var player = client.join(world, "Keeper");
        player.setPos(8.5, 80, 8.5);
        player.setOnGround(true);
        String own = ownerNbt(player);
        for (var food : List.of(Items.BEEF, Items.COOKED_BEEF, Items.ROTTEN_FLESH)) {
            clearMobs(world);
            cmd(world, "summon wolf 7.5 80 9.5 {NoAI:1b,Tags:[\"a\"]}");
            Mob a = only(world, EntityTypes.WOLF, "a");
            for (int i = 0; i < 64 && !saveMob(world, a).contains("Owner"); i++) {
                player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.BONE));
                a.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
            }
            a.setHealth(10);
            player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(food, 4));
            a.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
            dump.printf("wolfheal %s max %s health %s%n", food, a.getMaxHealth(), a.getHealth());
        }
        // Ocelot offspring with an empty hand afterwards.
        for (int trial = 0; trial < 3; trial++) {
            clearMobs(world);
            cmd(world, "summon ocelot 7.5 80 9.5 {Trusting:1b,Tags:[\"a\"]}");
            cmd(world, "summon ocelot 9.5 80 9.5 {Trusting:1b,Tags:[\"b\"]}");
            Mob a = only(world, EntityTypes.OCELOT, "a"), b = only(world, EntityTypes.OCELOT, "b");
            for (Mob m : List.of(a, b)) {
                player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.COD, 1));
                m.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
            }
            player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
            Mob child = null;
            for (int i = 0; i < 900 && child == null; i++) {
                world.tick(() -> true);
                var kids = world.getEntities(EntityTypes.OCELOT, new net.minecraft.world.phys.AABB(-64, 60, -64, 64, 120, 64), e -> e.isBaby());
                if (!kids.isEmpty()) child = kids.get(0);
            }
            dump.println("ocelot child " + (child == null ? "none" : saveMob(world, child).getBooleanOr("Trusting", false)));
        }
        // Owner hurts a pig with no one else about.
        clearMobs(world);
        player.teleportTo(9.5, 80, 8.5);
        cmd(world, "summon wolf 6.5 80 8.5 {" + own + ",Tags:[\"a\"]}");
        cmd(world, "summon pig 10.5 80 8.5 {Tags:[\"b\"],NoAI:1b}");
        {
            Mob a = only(world, EntityTypes.WOLF, "a");
            Mob pig = only(world, EntityTypes.PIG, "b");
            tickN(world, 120);
            player.attack(pig);
            String target = "none";
            for (int i = 0; i < 40 && target.equals("none"); i++) { world.tick(() -> true); if (a.getTarget() != null) target = BuiltInRegistries.ENTITY_TYPE.getKey(a.getTarget().getType()).toString(); }
            var t = saveMob(world, a);
            dump.println("owner attack " + target + " anger " + t.getLongOr("anger_end_time", -1) + " angry_at " + t.contains("angry_at"));
        }
        // Sample the gift table through command loot, independent of the sleep roll.
        var gifts = new java.util.TreeSet<String>();
        for (int i = 0; i < 512; i++) {
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(),
                "loot replace entity Keeper hotbar.0 loot minecraft:gameplay/cat_morning_gift");
            gifts.add(player.getInventory().getItem(0).getItem().toString());
        }
        dump.println("gifts " + String.join(" ", gifts));
        // Keep the zombie out of direct sun for the whole sample.
        cmd(world, "fill 9 84 5 18 84 12 stone");
        // Imitation from the shoulder.
        clearMobs(world);
        player.teleportTo(8.5, 80, 8.5);
        player.setOnGround(true);
        cmd(world, "summon parrot 8.5 80 8.5 {" + own + ",Tags:[\"a\"]}");
        {
            Mob a = only(world, EntityTypes.PARROT, "a");
            tickN(world, 30);
            boolean set = player.setEntityOnShoulder(saveMob(world, a));
            a.discard();
            placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 12.5, 80, 8.5).setNoAi(true);
            client.events.clear();
            for (int i = 0; i < 40000; i++) { player.doTick(); world.tick(() -> true); }
            long imitate = client.events.stream().filter(e -> e.contains("parrot.imitate")).count();
            long ambient = client.events.stream().filter(e -> e.contains("parrot.ambient")).count();
            dump.println("shoulder sounds set " + set + " imitate " + imitate + " ambient " + ambient + " ticks 40000");
        }
        // A sitting parrot beside a zombie.
        clearMobs(world);
        cmd(world, "summon parrot 8.5 80 8.5 {" + own + ",Sitting:1b,Tags:[\"a\"]}");
        placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 12.5, 80, 8.5).setNoAi(true);
        client.events.clear();
        for (int i = 0; i < 40000; i++) world.tick(() -> true);
        dump.println("sitting sounds imitate " + client.events.stream().filter(e -> e.contains("parrot.imitate")).count() + " ticks 40000");
        var skeleton = placeMob(world, EntityTypes.SKELETON.create(world, EntitySpawnReason.COMMAND), 16.5, 80, 8.5);
        skeleton.setNoAi(true);
        client.events.clear();
        for (int i = 0; i < 2000; i++)
            net.minecraft.world.entity.animal.parrot.Parrot.imitateNearbyMobs(world, player);
        for (String kind : List.of("skeleton", "zombie"))
            dump.println("choice " + kind + " " + client.events.stream().filter(e -> e.contains("imitate." + kind)).count());
        clearMobs(world);
        player.teleportTo(160.5, 80, 8.5);
        player.setGameMode(GameType.SURVIVAL);
        for (int age : new int[]{0, 600, 601, 2400, 2401, 4800}) for (boolean trust : List.of(false, true)) {
            cmd(world, "summon ocelot 8.5 80 8.5 {Trusting:" + trust + ",Tags:[\"far\"]}");
            Mob o = only(world, EntityTypes.OCELOT, "far");
            o.tickCount = age;
            o.setNoActionTime(0);
            o.checkDespawn();
            dump.println("despawn ocelot " + age + " " + trust + " " + o.isRemoved());
            o.discard();
        }
        server.getPlayerList().remove(player);
    }

    static void reinforcements(ServerLevel world) throws Exception {
        var server = world.getServer();
        forceArea(world, 4);
        var player = anchor(world, 1, 2, 100, 0, false);
        var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 3, 100, 0);
        var attr = Attributes.SPAWN_REINFORCEMENTS_CHANCE;
        var area = new net.minecraft.world.phys.AABB(-42, 55, -42, 42, 145, 42);
        server.setDifficulty(Difficulty.HARD, true);
        world.getGameRules().set(GameRules.SPAWN_MOBS, true, server);
        var site = new BlockPos(0, 100, 0);
        platform(world, -16, -16, 16, 16, 99);
        cmd(world, "time set midnight");
        world.updateSkyBrightness();
        for (var plot : List.of("open", "roof", "powder", "head", "column")) {
            for (var at : BlockPos.betweenClosed(-16, 100, -16, 16, 103, 16)) {
                var cover = switch (plot) {
                    case "roof" -> at.getY() == 103 ? Blocks.STONE : Blocks.AIR;
                    case "powder" -> at.getY() == 103 ? Blocks.POWDER_SNOW : Blocks.AIR;
                    case "head" -> at.getY() == 101 ? Blocks.POWDER_SNOW : Blocks.AIR;
                    case "column" -> Blocks.POWDER_SNOW;
                    default -> Blocks.AIR;
                };
                world.setBlock(at, cover.defaultBlockState(), Block.UPDATE_CLIENTS);
            }
            awaitRoofLight(world);
            for (var reason : List.of(EntitySpawnReason.NATURAL, EntitySpawnReason.REINFORCEMENT)) {
                for (var type : List.of(EntityTypes.FROSTBITE, EntityTypes.STRAY)) {
                    int count = 0;
                    for (int i = 0; i < 512; i++)
                        if (SpawnPlacements.checkSpawnRules(type, world, reason, site, new LegacyRandomSource(7919L * i + 13))) count++;
                    dump.println("cover " + plot + " " + type + " " + reason + " " + count);
                }
            }
        }
        for (var at : BlockPos.betweenClosed(-16, 99, -16, 16, 103, 16))
            world.setBlock(at, Blocks.AIR.defaultBlockState(), Block.UPDATE_CLIENTS);
        cmd(world, "time set noon");
        world.updateSkyBrightness();
        awaitRoofLight(world);
        var pad = new BlockPos(0, 99, 22);
        for (String test : List.of("survival", "creative", "spectator", "edge", "inside", "glass", "solid", "liquid", "occupied", "repeat")) {
            player.setGameMode(switch(test) {
                case "creative" -> GameType.CREATIVE;
                case "spectator" -> GameType.SPECTATOR;
                default -> GameType.SURVIVAL;
            });
            double distance = switch(test) {
                case "edge" -> 7;
                case "inside", "creative", "spectator" -> 6.99;
                default -> 10;
            };
            player.setPos(distance, 100, 22);
            world.setBlockAndUpdate(pad, (test.equals("glass") ? Blocks.GLASS : Blocks.STONE).defaultBlockState());
            world.setBlockAndUpdate(pad.above(2), (test.equals("solid") ? Blocks.STONE : test.equals("liquid") ? Blocks.WATER : Blocks.AIR).defaultBlockState());
            pig.setPos(test.equals("occupied") ? 0 : 3, 100, 22);
            var z = placeMob(world, EntityTypes.ZOMBIFIED_PIGLIN.create(world, EntitySpawnReason.COMMAND), .5, 100, .5);
            z.getAttribute(attr).setBaseValue(1);
            for (int round = 0; round <= (test.equals("repeat") ? 1 : 0); round++) {
                world.getRandom().setSeed(211);
                z.getRandom().setSeed(13);
                if (round == 1) { z.getRandom().nextFloat(); z.getRandom().nextFloat(); }
                z.hurtServer(world, world.damageSources().playerAttack(player), 1 + round);
                var allies = world.getEntitiesOfClass(Mob.class, area, m -> m != z && m != pig);
                dump.println("pad " + test + " " + allies.size() + " " + z.getAttributeValue(attr));
                for (var ally : allies) {
                    dump.println("yaw " + test + " " + ally.getYRot() + " " + world.getRandom().nextInt() + " " + z.getRandom().nextInt());
                    dump.println("focus " + test + " " + (ally.getTarget() == player) + " " + saveMob(world, ally));
                    ally.discard();
                }
            }
            z.discard();
        }
        world.setBlockAndUpdate(pad, Blocks.AIR.defaultBlockState());
        player.setGameMode(GameType.SURVIVAL);
        player.setPos(2, 100, 0);
        pig.setPos(3, 100, 0);
        var arrow = EntityTypes.ARROW.create(world, EntitySpawnReason.COMMAND);
        arrow.setOwner(player);
        for (var test : List.of("void", "day", "night", "normal", "off", "monsters", "generic", "target", "mob", "both", "arrow", "unowned",
                "fatal", "zero", "noai", "half", "baby", "grief", "roof", "water", "blocked")) {
            if (test.equals("day")) platform(world, -41, -41, 41, 41, 99);
            if (test.equals("night")) cmd(world, "time set midnight");
            world.updateSkyBrightness();
            if (test.equals("roof")) platform(world, -57, -57, 57, 57, 103);
            if (test.equals("water")) cmd(world, "fill -41 100 -41 41 100 41 water");
            if (test.equals("blocked")) platform(world, -41, -41, 41, 41, 101);
            if (test.equals("roof")) {
                var lighting = world.getChunkSource().getLightEngine();
                for (int x = -4; x <= 3; x++) for (int z = -4; z <= 3; z++) {
                    var ready = lighting.waitForPendingTasks(x, z);
                    for (int wait = 0; !ready.isDone() && wait < 30000; wait++) {
                        lighting.tryScheduleUpdate();
                        world.getChunkSource().pollTask();
                        Thread.sleep(1);
                    }
                    if (!ready.isDone()) throw new IllegalStateException("Light did not settle");
                }
            }
            awaitRoofLight(world);
            dump.println("light " + test + " " + world.getBrightness(LightLayer.SKY, new BlockPos(0,100,0)) + " " + world.getSkyDarken());
            server.setDifficulty(test.equals("normal") ? Difficulty.NORMAL : Difficulty.HARD, true);
            world.getGameRules().set(GameRules.SPAWN_MOBS, !test.equals("off"), server);
            world.getGameRules().set(GameRules.SPAWN_MONSTERS, !test.equals("monsters"), server);
            cmd(world, "gamerule mob_griefing " + !test.equals("grief"));
            for (var type : List.of(EntityTypes.ZOMBIE, EntityTypes.HUSK, EntityTypes.DROWNED,
                    EntityTypes.ZOMBIE_VILLAGER, EntityTypes.ZOMBIFIED_PIGLIN, EntityTypes.FROSTBITE)) {
                if (type != EntityTypes.ZOMBIE && !List.of("night", "roof", "water").contains(test)) continue;
                int calls = 0, armed = 0, young = 0;
                int runs = test.equals("half") || test.equals("night") ? 512 : 32;
                for (int i = 0; i < runs; i++) {
                    var z = placeMob(world, type.create(world, EntitySpawnReason.COMMAND), .5, 100, .5);
                    z.getAttribute(attr).setBaseValue(test.equals("half") ? .5 : 1);
                    z.setNoAi(test.equals("noai"));
                    z.setBaby(test.equals("baby"));
                    if (test.equals("target") || test.equals("both")) z.setTarget(pig);
                    long seed = 7919L * i + 13;
                    z.getRandom().setSeed(seed);
                    world.getRandom().setSeed(seed);
                    var source = switch(test) {
                        case "target", "generic" -> world.damageSources().generic();
                        case "arrow" -> world.damageSources().arrow(arrow, player);
                        case "unowned" -> world.damageSources().arrow(arrow, null);
                        case "mob" -> world.damageSources().mobAttack(pig);
                        default -> world.damageSources().playerAttack(player);
                    };
                    boolean hurt = z.hurtServer(world, source, test.equals("fatal") ? 40 : test.equals("zero") ? 0 : 1);
                    if (i == 0) dump.println("draw " + test + " " + type + " " + hurt + " " + z.getRandom().nextInt());
                    for (var ally : world.getEntitiesOfClass(Mob.class, area, m -> m != z && m != pig)) {
                        if (ally.getAttribute(attr) != null) {
                            if (calls++ < 3) dump.println("ally " + test + " " + type + " " + seed + " " + ally.getType()
                                + " " + ally.position() + " " + (ally.getTarget() == player ? "player" : ally.getTarget() == pig ? "pig" : "none")
                                + " " + z.getAttribute(attr).getModifiers() + " " + ally.getAttribute(attr).getModifiers()
                                + " " + ally.getMainHandItem());
                            if (!ally.getMainHandItem().isEmpty()) armed++;
                            if (ally.isBaby()) young++;
                            if (test.equals("night") && type == EntityTypes.ZOMBIE)
                                dump.println("point " + seed + " " + ally.getX() + " " + ally.getY() + " " + ally.getZ());
                        }
                        ally.discard();
                    }
                    z.discard();
                }
                dump.printf("rate %s %s %d %d %d %d%n", test, BuiltInRegistries.ENTITY_TYPE.getKey(type), runs, calls, armed, young);
                dump.flush();
            }
        }
    }

    static void zombieVariants(ServerLevel world) {
        var server = world.getServer();
        server.setDifficulty(Difficulty.NORMAL, true);
        var source = server.createCommandSourceStack().withSuppressedOutput();
        server.getCommands().performPrefixedCommand(source, "time set midnight");
        world.getChunk(0, 0);
        for (var type : List.of(EntityTypes.HUSK, EntityTypes.DROWNED, EntityTypes.BOGGED,
                EntityTypes.PARCHED, EntityTypes.CAMEL_HUSK, EntityTypes.ZOMBIE_NAUTILUS)) {
            var mob = type.create(world, EntitySpawnReason.COMMAND);
            dump.printf("stats %s %s %s %s %s %s %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(type),
                mob.getMaxHealth(), mob.getAttributeValue(Attributes.MOVEMENT_SPEED),
                mob.getAttributeValue(Attributes.FOLLOW_RANGE), mob.getBbWidth(), mob.getBbHeight(), mob.getEyeHeight());
        }
        var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, 80, 4.5);
        var husk = placeMob(world, EntityTypes.HUSK.create(world, EntitySpawnReason.COMMAND), 8.5, 80, 5.5);
        husk.doHurtTarget(world, pig);
        dump.println("hunger " + pig.getActiveEffects());
        husk.discard();
        pig.discard();
        for (var type : List.of(EntityTypes.HUSK, EntityTypes.ZOMBIE, EntityTypes.DROWNED)) {
            var mob = placeMob(world, type.create(world, EntitySpawnReason.COMMAND), 3.5, 80, 3.5);
            mob.setCustomName(net.minecraft.network.chat.Component.literal("Reef"));
            mob.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.TRIDENT));
            var at = mob.blockPosition();
            for (int dy = 0; dy < 3; dy++) world.setBlockAndUpdate(at.above(dy), Blocks.WATER.defaultBlockState());
            for (int tick = 1; tick <= 905 && !mob.isRemoved(); tick++) {
                mob.setPos(3.5, 80, 3.5);
                mob.setDeltaMovement(Vec3.ZERO);
                world.tickNonPassenger(mob);
                if (tick == 1 || tick == 600 || tick == 601 || tick == 900 || mob.isRemoved()) {
                    var nbt = saveMob(world, mob);
                    dump.printf("water %s %d %d %d %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(type), tick,
                        nbt.getIntOr("InWaterTime", -1), nbt.getIntOr("DrownedConversionTime", -1), mob.isRemoved());
                }
            }
            for (var result : world.getEntitiesOfClass(Mob.class, new net.minecraft.world.phys.AABB(at).inflate(2))) {
                dump.printf("result %s %s %s%n", result.getType(), result.getName().getString(), result.getMainHandItem());
                result.discard();
            }
        }
        for (var difficulty : List.of(Difficulty.NORMAL, Difficulty.HARD)) {
            server.setDifficulty(difficulty, true);
            for (var type : List.of(EntityTypes.BOGGED, EntityTypes.PARCHED, EntityTypes.DROWNED)) {
                var mob = placeMob(world, type.create(world, EntitySpawnReason.COMMAND), 2.5, 90, 2.5);
                var victim = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 10.5, 90, 2.5);
                mob.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(type == EntityTypes.DROWNED ? Items.TRIDENT : Items.BOW));
                mob.setTarget(victim);
                for (int tick = 1; tick <= 150; tick++) {
                    mob.setPos(2.5, 90, 2.5);
                    mob.setDeltaMovement(Vec3.ZERO);
                    world.tickNonPassenger(mob);
                    for (var shot : world.getEntitiesOfClass(net.minecraft.world.entity.projectile.Projectile.class,
                            mob.getBoundingBox().inflate(16))) {
                        var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                        shot.save(output);
                        dump.printf("shot %s %s %d %.4f %s%n", difficulty, BuiltInRegistries.ENTITY_TYPE.getKey(type), tick,
                            shot.getDeltaMovement().length(), output.buildResult().get("item"));
                        shot.discard();
                    }
                }
                mob.discard();
                victim.discard();
            }
        }
        var bogged = placeMob(world, EntityTypes.BOGGED.create(world, EntitySpawnReason.COMMAND), 2.5, 104, 2.5);
        bogged.shear(world, net.minecraft.sounds.SoundSource.PLAYERS, new ItemStack(Items.SHEARS));
        dump.println("shear " + saveMob(world, bogged));
        for (var drop : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, bogged.getBoundingBox().inflate(3)))
            dump.println("mushroom " + drop.getItem());
        bogged.discard();
        for (var type : List.of(EntityTypes.BOGGED, EntityTypes.PARCHED)) {
            var maxima = new java.util.TreeMap<String, Integer>();
            for (int i = 0; i < 64; i++) {
                var mob = placeMob(world, type.create(world, EntitySpawnReason.COMMAND), 7.5, 100, 7.5);
                mob.hurtServer(world, world.damageSources().genericKill(), 100);
                for (var item : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, mob.getBoundingBox().inflate(2))) {
                    var stack = item.getItem();
                    maxima.merge(BuiltInRegistries.ITEM.getKey(stack.getItem()).getPath(), stack.getCount(), Math::max);
                    item.discard();
                }
                mob.discard();
            }
            dump.println("loot " + BuiltInRegistries.ENTITY_TYPE.getKey(type) + " " + maxima);
        }
        for (var at : BlockPos.betweenClosed(0, 69, 0, 15, 69, 6))
            world.setBlock(at, Blocks.STONE.defaultBlockState(), Block.UPDATE_CLIENTS);
        for (var at : BlockPos.betweenClosed(1, 70, 1, 14, 76, 5))
            world.setBlock(at, Blocks.WATER.defaultBlockState(), Block.UPDATE_CLIENTS);
        var prey = placeMob(world, EntityTypes.VILLAGER.create(world, EntitySpawnReason.COMMAND), 11.5, 74, 3.5);
        world.tickNonPassenger(prey);
        for (int trial = 0; trial < 16; trial++) {
            var swimmer = placeMob(world, EntityTypes.DROWNED.create(world, EntitySpawnReason.COMMAND), 2.5, 71, 3.5);
            swimmer.setNoGravity(false);
            world.tickNonPassenger(swimmer);
            if (!swimmer.isInWater() || !prey.isInWater()) throw new IllegalStateException("Dry pursuit plot");
            for (int tick = 1; tick <= 80; tick++) {
                swimmer.setTarget(prey);
                if (tick % 10 == 1) swimmer.getNavigation().moveTo(prey, 1.0);
                world.tickNonPassenger(swimmer);
                if (tick % 20 == 0) dump.printf("swim %d %d %.3f %.3f%n", trial, tick, swimmer.getX(), swimmer.getY());
            }
            swimmer.discard();
        }
        prey.discard();
        server.getCommands().performPrefixedCommand(source, "time set noon");
        world.environmentAttributes().invalidateTickCache();
        for (var type : List.of(EntityTypes.HUSK, EntityTypes.DROWNED, EntityTypes.BOGGED, EntityTypes.PARCHED)) {
            // A short spell in sunlight can end before the first ignition roll succeeds.
            boolean burns = false;
            for (int trial = 0; trial < 8 && !burns; trial++) {
                var mob = placeMob(world, type.create(world, EntitySpawnReason.COMMAND), 8.5, 110, 8.5);
                for (int t = 0; t < 80 && !mob.isOnFire(); t++) world.tickNonPassenger(mob);
                burns = mob.isOnFire();
                mob.discard();
            }
            dump.printf("sun %s %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(type), burns);
        }
    }

    static void vindicator(ServerLevel world) throws Exception {
        world.getGameRules().set(GameRules.SPAWN_MOBS, false, world.getServer());
        forceArea(world, 1);
        var player = new CombatClient().join(world, new GameProfile(new UUID(0, 1001), "Alice"));
        player.setGameMode(GameType.SURVIVAL);
        for (int t = 0; t < 65; t++) { world.tick(() -> true); player.doTick(); }
        for (int seed = 1; seed <= 2048; seed++) {
            player.setPos(8.5, -60, 8.5);
            player.setDeltaMovement(Vec3.ZERO);
            player.getFoodData().setFoodLevel(20);
            player.getFoodData().setSaturation(5);
            player.setInvulnerableTime(0);
            player.setHealth(20);
            var guard = placeMob(world, EntityTypes.VINDICATOR.create(world, EntitySpawnReason.COMMAND), 8.5, -60, 15.5);
            guard.setNoGravity(false);
            guard.setHealth(4);
            guard.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.IRON_AXE));
            guard.getRandom().setSeed(seed);
            int target = 0, move = 0, hit = 0, hidden = 0;
            float stroll = 0, farthest = 0;
            for (int tick = 1; tick <= 240; tick++) {
                world.tick(() -> true);
                player.doTick();
                if (!guard.hasLineOfSight(player)) hidden++;
                farthest = Math.max(farthest, guard.distanceTo(player));
                if (target == 0 && guard.getTarget() == null) stroll = Math.max(stroll, guard.getSpeed());
                if (target == 0 && guard.getTarget() == player) target = tick;
                if (move == 0 && guard.getZ() < 15.5) move = tick;
                if (player.getHealth() < 20) { hit = tick; break; }
            }
            if (stroll > 0 || hit == 0) System.out.printf("walk %d %.4f %.3f%n", seed, stroll, farthest);
            dump.printf("guard %d %d %d %d %d%n", seed, target, move, hit, hidden);
            guard.discard();
        }
        world.getServer().getPlayerList().remove(player);
    }

    static void illagers(ServerLevel world) throws Exception {
        forceArea(world, 0);
        world.getServer().setDifficulty(Difficulty.NORMAL, true);
        for (int x = 0; x < 16; x++) for (int z = 0; z < 16; z++)
            world.setBlockAndUpdate(new BlockPos(x, 79, z), Blocks.STONE.defaultBlockState());
        var victim = placeMob(world, EntityTypes.IRON_GOLEM.create(world, EntitySpawnReason.COMMAND), 11.5, 80, 8.5);
        victim.setNoAi(true);
        for (var type : List.of(EntityTypes.PILLAGER, EntityTypes.VINDICATOR, EntityTypes.EVOKER,
                EntityTypes.WITCH, EntityTypes.RAVAGER, EntityTypes.VEX, EntityTypes.GIANT, EntityTypes.ILLUSIONER)) {
            var mob = placeMob(world, (Mob) type.create(world, EntitySpawnReason.COMMAND), 3.5, 80, 8.5);
            mob.finalizeSpawn(world, world.getCurrentDifficultyAt(mob.blockPosition()), EntitySpawnReason.COMMAND, null);
            var id = BuiltInRegistries.ENTITY_TYPE.getKey(type);
            dump.printf("type %s %s %s %s %s %s %s %s %s%n", id, mob.getMaxHealth(), mob.getBbWidth(),
                mob.getBbHeight(), mob.getEyeHeight(), mob.getAttributeValue(Attributes.MOVEMENT_SPEED),
                mob.getAttributeBaseValue(Attributes.FOLLOW_RANGE), type.clientTrackingRange() * 16, mob.getMainHandItem().getItem());
            if (mob instanceof net.minecraft.world.entity.monster.Vex vex) {
                vex.setOwner(victim);
                vex.setLimitedLife(3);
                vex.setBoundOrigin(vex.blockPosition());
                vex.setNoAi(true);
                for (int t = 1; t <= 24; t++) {
                    world.tickNonPassenger(vex);
                    dump.printf("life %d %s %s%n", t, vex.getHealth(), saveMob(world, vex).getIntOr("life_ticks", -1));
                }
            }
            if (mob instanceof net.minecraft.world.entity.monster.Ravager beast) {
                var rider = placeMob(world, EntityTypes.PILLAGER.create(world, EntitySpawnReason.COMMAND), 4, 80, 8);
                rider.startRiding(beast, true, false);
                beast.positionRider(rider);
                dump.printf("seat %s%n", rider.getY() - beast.getY());
                rider.discard();
                var data = saveMob(world, beast);
                data.putInt("StunTick", 40);
                beast.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), data));
                var bystander = placeMob(world, EntityTypes.IRON_GOLEM.create(world, EntitySpawnReason.COMMAND), 5.5, 80, 8.5);
                bystander.setNoAi(true);
                for (int t = 1; t <= 60; t++) {
                    world.tickNonPassenger(beast);
                    dump.printf("stun %d %d %d %s%n", t, beast.getStunnedTick(), beast.getRoarTick(), bystander.getHealth());
                }
                bystander.discard();
            }
            var bytes = new java.io.ByteArrayOutputStream();
            NbtIo.write(saveMob(world, mob), new java.io.DataOutputStream(bytes));
            dump.printf("save %s %s%n", id, java.util.HexFormat.of().formatHex(bytes.toByteArray()));
            if (type == EntityTypes.PILLAGER || type == EntityTypes.EVOKER || type == EntityTypes.WITCH || type == EntityTypes.VINDICATOR) {
                victim.setHealth(100);
                mob.setOnGround(true);
                mob.setTarget(victim);
                mob.setNoGravity(false);
                if (type == EntityTypes.WITCH) victim.setPos(9.5, 80, 8.5);
                var area = mob.getBoundingBox().inflate(20);
                for (int t = 1; t <= 200; t++) {
                    if (t == 101 && type == EntityTypes.WITCH) mob.setHealth(8);
                    world.tickNonPassenger(mob);
                    if (t % 10 == 0) dump.printf("combat %s %d %.3f %s %s %s%n", id, t, mob.getX(), victim.getHealth(), mob.getHealth(), mob.getMainHandItem());
                    for (var e : world.getEntities(mob, area, e -> e != victim)) {
                        var out = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                        e.saveWithoutId(out);
                        dump.printf("shot %s %d %s %.3f %.3f %s%n", id, t, BuiltInRegistries.ENTITY_TYPE.getKey(e.getType()), e.getX(), e.getZ(), out.buildResult());
                        e.discard();
                    }
                }
            }
            mob.discard();
        }
        victim.discard();
        for (double range : new double[]{1.5, 6}) {
            var witch = placeMob(world, EntityTypes.WITCH.create(world, EntitySpawnReason.COMMAND), 4, 80, 8);
            var golem = placeMob(world, EntityTypes.IRON_GOLEM.create(world, EntitySpawnReason.COMMAND), 4 + range, 80, 8);
            golem.setDeltaMovement(0, 0, 0.8);
            for (int n = 0; n < 64; n++) {
                witch.performRangedAttack(golem, 1);
                for (var e : world.getEntities(witch, witch.getBoundingBox().inflate(1), e -> e != golem)) {
                    dump.printf("aim %s %s%n", range, vector(e.getDeltaMovement()));
                    e.discard();
                }
            }
            golem.discard();
            witch.discard();
        }
        for (var type : List.of(EntityTypes.PILLAGER, EntityTypes.VINDICATOR, EntityTypes.EVOKER,
                EntityTypes.RAVAGER, EntityTypes.VEX, EntityTypes.ILLUSIONER, EntityTypes.WITCH)) {
            var id = BuiltInRegistries.ENTITY_TYPE.getKey(type);
            int enchanted = 0;
            var difficulty = new net.minecraft.world.DifficultyInstance(Difficulty.HARD, 5000000, 3600000, 1);
            for (int i = 0; i < 300; i++) {
                var m = (Mob) type.create(world, EntitySpawnReason.NATURAL);
                m.finalizeSpawn(world, difficulty, EntitySpawnReason.NATURAL, null);
                if (m.getMainHandItem().isEnchanted()) enchanted++;
                if (i == 0) dump.printf("raid %s %s%n", id, saveMob(world, m).getBooleanOr("CanJoinRaid", false));
            }
            dump.printf("gear %s %d%n", id, enchanted);
            for (var prey : List.of(EntityTypes.IRON_GOLEM, EntityTypes.VILLAGER, EntityTypes.PIG)) {
                var m = placeMob(world, (Mob) type.create(world, EntitySpawnReason.COMMAND), 3.5, 80, 8.5);
                var target = placeMob(world, (Mob) prey.create(world, EntitySpawnReason.COMMAND), 10, 80, 8.5);
                if (target instanceof Villager v) v.setAge(-200);
                if (prey == EntityTypes.PIG) m.setCustomName(Component.literal("Johnny"));
                target.setNoAi(true);
                for (int i = 0; i < 100 && m.getTarget() == null; i++) world.tickNonPassenger(m);
                dump.printf("target %s %s %s%n", id, BuiltInRegistries.ENTITY_TYPE.getKey(prey), m.getTarget() == target);
                m.discard();
                target.discard();
            }
        }
        var sheep = placeMob(world, EntityTypes.SHEEP.create(world, EntitySpawnReason.COMMAND), 7, 80, 8);
        sheep.setColor(net.minecraft.world.item.DyeColor.BLUE);
        var caster = placeMob(world, EntityTypes.EVOKER.create(world, EntitySpawnReason.COMMAND), 4, 80, 8);
        for (int t = 1; t <= 80; t++) {
            world.tickNonPassenger(caster);
            dump.printf("wool %d %d %s%n", t, saveMob(world, caster).getIntOr("SpellTicks", 0), sheep.getColor());
        }
        sheep.discard();
        caster.discard();
        var server = world.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(),
            "summon pillager 8 80 8 {PatrolLeader:1b}");
        for (var leader : world.getEntitiesOfClass(net.minecraft.world.entity.monster.PatrollingMonster.class, new net.minecraft.world.phys.AABB(7,79,7,9,83,9))) {
            dump.printf("captain %s %s%n", leader.isPatrolLeader(), leader.getItemBySlot(EquipmentSlot.HEAD).isEmpty());
            leader.discard();
        }
        var client = new CombatClient();
        var defender = client.join(world, "Defender");
        defender.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.SHIELD));
        for (int t = 0; t < 80; t++) {
            defender.setPos(8, 80, 10);
            defender.setYRot(180);
            defender.tick();
            defender.doTick();
            if (t == 70) defender.startUsingItem(InteractionHand.MAIN_HAND);
        }
        for (int i = 0; i < 16; i++) {
            var beast = placeMob(world, EntityTypes.RAVAGER.create(world, EntitySpawnReason.COMMAND), 8, 80, 8);
            defender.setDeltaMovement(Vec3.ZERO);
            client.drain();
            beast.doHurtTarget(world, defender);
            dump.printf("block %d %s %s%n", beast.getStunnedTick(), vector(defender.getDeltaMovement()), client.drain());
            beast.discard();
        }
        defender.stopUsingItem();
        defender.setPos(8, 80, 8);
        for (int trial = 0; trial < 12; trial++) {
            var fleeing = placeMob(world, EntityTypes.EVOKER.create(world, EntitySpawnReason.COMMAND), 8, 80, 5);
            fleeing.setOnGround(true);
            fleeing.setNoGravity(false);
            for (int t = 0; t < 16; t++) world.tickNonPassenger(fleeing);
            dump.printf("flee %s %s%n", fleeing.getZ() < 5, saveMob(world, fleeing).getIntOr("SpellTicks", 0));
            fleeing.discard();
        }
        defender.setPos(8, 80, 10);
        for (int i = 0; i < 5; i++) world.tick(() -> true);
        var roaring = placeMob(world, EntityTypes.RAVAGER.create(world, EntitySpawnReason.COMMAND), 8, 80, 8);
        for (int i = 0; i < 3; i++) world.tick(() -> true);
        defender.connection.chunkSender.sendNextChunks(defender);
        world.getChunkSource().move(defender);
        var data = saveMob(world, roaring);
        data.putInt("RoarTick", 11);
        roaring.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), data));
        defender.setDeltaMovement(Vec3.ZERO);
        client.drain();
        world.tickNonPassenger(roaring);
        dump.printf("roar %s %s%n", vector(defender.getDeltaMovement()), client.drain());
        roaring.discard();
        world.getServer().getPlayerList().remove(defender);
        for (boolean grief : List.of(false, true)) {
            world.getServer().getCommands().performPrefixedCommand(world.getServer().createCommandSourceStack(), "gamerule mob_griefing " + grief);
            var beast = placeMob(world, EntityTypes.RAVAGER.create(world, EntitySpawnReason.COMMAND), 8, 80, 8);
            var leaf = new BlockPos(8, 81, 9);
            world.setBlockAndUpdate(leaf, Blocks.OAK_LEAVES.defaultBlockState());
            beast.setOnGround(true);
            beast.setNoGravity(false);
            beast.setDeltaMovement(0, -0.1, 0.3);
            var prey = placeMob(world, EntityTypes.IRON_GOLEM.create(world, EntitySpawnReason.COMMAND), 8, 80, 14);
            beast.setTarget(prey);
            for (int t = 1; t <= 5; t++) {
                world.tickNonPassenger(beast);
                dump.printf("leaves %s %d %s %s%n", grief, t, world.getBlockState(leaf).isAir(), beast.getAttributeValue(Attributes.MOVEMENT_SPEED));
            }
            world.setBlockAndUpdate(leaf, Blocks.AIR.defaultBlockState());
            beast.discard();
            prey.discard();
        }
        var owner = placeMob(world, EntityTypes.EVOKER.create(world, EntitySpawnReason.COMMAND), 4, 80, 8);
        for (var type : List.of(EntityTypes.WITCH, EntityTypes.RAVAGER, EntityTypes.VEX, EntityTypes.VINDICATOR)) {
            var prey = placeMob(world, (Mob) type.create(world, EntitySpawnReason.COMMAND), 8, 80, 8);
            var fang = new net.minecraft.world.entity.projectile.EvokerFangs(world, 8, 80, 8, 0, 0, owner);
            world.addFreshEntity(fang);
            for (int t = 0; t < 8; t++) world.tickNonPassenger(fang);
            dump.printf("fang %s %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(type), prey.getHealth());
            prey.discard();
            fang.discard();
        }
        owner.discard();
        illagerCombat(world);
    }

    static void illagerCombat(ServerLevel world) throws Exception {
        forceArea(world, 2);
        {
            var client = new CombatClient();
            var runner = client.join(world, "Runner");
            runner.setPos(10, -60, 0);
            runner.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);
            for (var mode : List.of("known", "delta", "easy", "normal", "hard")) {
                boolean spread = !mode.equals("known") && !mode.equals("delta");
                if (spread) {
                    var difficulty = Difficulty.valueOf(mode.toUpperCase(java.util.Locale.ROOT));
                    world.getServer().setDifficulty(difficulty, true);
                    if (world.getDifficulty() != difficulty) throw new IllegalStateException(mode);
                }
                double sum = 0; int n = 0;
                for (int i = 0; i < (spread ? 512 : 64); i++) {
                    var witch = placeMob(world, EntityTypes.WITCH.create(world, EntitySpawnReason.COMMAND), 4, -60, 0);
                    runner.setPos(10, -60, 0);
                    if (spread) { runner.setDeltaMovement(Vec3.ZERO); runner.setKnownMovement(Vec3.ZERO); }
                    else if (mode.equals("known")) { runner.setDeltaMovement(Vec3.ZERO); runner.setKnownMovement(new Vec3(0, 0, 0.8)); }
                    else { runner.setKnownMovement(Vec3.ZERO); runner.setDeltaMovement(new Vec3(0, 0, 0.8)); }
                    witch.performRangedAttack(runner, 1);
                    for (var e : world.getEntities(witch, witch.getBoundingBox().inflate(1), e -> e != runner)) {
                        var v = e.getDeltaMovement();
                        sum += spread ? v.z * v.z : v.z / v.x;
                        n++;
                        e.discard();
                    }
                    witch.discard();
                }
                dump.printf("%s %s %d %.5f%n", spread ? "spread" : "xlead", mode, n,
                    spread ? Math.sqrt(sum / n) : sum / n);
            }
            world.getServer().setDifficulty(Difficulty.NORMAL, true);
            world.getServer().getPlayerList().remove(runner);
        }
        {
            var golem = placeMob(world, EntityTypes.IRON_GOLEM.create(world, EntitySpawnReason.COMMAND), 8, -60, 6);
            golem.setNoAi(true);
            var beast = placeMob(world, EntityTypes.RAVAGER.create(world, EntitySpawnReason.COMMAND), 8, -60, 0);
            for (var mob : List.of(beast, golem))
                dump.printf("resist %s %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(mob.getType()),
                    mob.getAttributeBaseValue(Attributes.KNOCKBACK_RESISTANCE));
            var bd = saveMob(world, beast);
            bd.putInt("AttackTick", 10);
            beast.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), bd));
            beast.setTarget(golem);
            for (int t = 1; t <= 25; t++) {
                world.tickNonPassenger(beast);
                beast.setTarget(golem);
                dump.printf("xspeed %d %d %.5f%n", t, beast.getAttackTick(), beast.getAttributeBaseValue(Attributes.MOVEMENT_SPEED));
            }
            beast.discard();
            for (var preyType : List.of(EntityTypes.PILLAGER, EntityTypes.EVOKER, EntityTypes.WITCH, EntityTypes.RAVAGER)) {
                var johnny = placeMob(world, EntityTypes.VINDICATOR.create(world, EntitySpawnReason.COMMAND), 3.5, -60, 20);
                johnny.setCustomName(Component.literal("Johnny"));
                var prey = placeMob(world, (Mob) preyType.create(world, EntitySpawnReason.COMMAND), 9, -60, 20);
                prey.setNoAi(true);
                for (int i = 0; i < 100 && johnny.getTarget() == null; i++) world.tickNonPassenger(johnny);
                dump.printf("xjohnny %s %s%n", BuiltInRegistries.ENTITY_TYPE.getKey(preyType), johnny.getTarget() == prey);
                johnny.discard();
                prey.discard();
            }
            var evoker = placeMob(world, EntityTypes.EVOKER.create(world, EntitySpawnReason.COMMAND), 8, -60, -6);
            var field = net.minecraft.world.entity.monster.illager.SpellcasterIllager.class.getDeclaredField("DATA_SPELL_CASTING_ID");
            field.setAccessible(true);
            @SuppressWarnings("unchecked")
            var key = (net.minecraft.network.syncher.EntityDataAccessor<Byte>) field.get(null);
            int last = -1;
            for (int t = 0; t < 400; t++) {
                evoker.setTarget(golem);
                world.tickNonPassenger(evoker);
                int spell = evoker.getEntityData().get(key);
                if (spell != last) {
                    int vexes = world.getEntitiesOfClass(net.minecraft.world.entity.monster.Vex.class, evoker.getBoundingBox().inflate(16)).size();
                    int fangs = world.getEntitiesOfClass(net.minecraft.world.entity.projectile.EvokerFangs.class, evoker.getBoundingBox().inflate(16)).size();
                    dump.printf("xspell %d %d vexes=%d fangs=%d%n", t, spell, vexes, fangs);
                    last = spell;
                }
            }
            evoker.discard();
            golem.discard();
        }
    }

    static void patrols(ServerLevel world) throws Exception {
        forceArea(world, 5);
        var server = world.getServer();
        server.setDifficulty(Difficulty.NORMAL, true);
        var at = new BlockPos(0, -60, 0);
        var player = anchor(world, 1, 0, -60, 0, false);
        var registry = world.registryAccess().lookupOrThrow(net.minecraft.core.registries.Registries.STRUCTURE);
        var outpost = registry.getValue(net.minecraft.world.level.levelgen.structure.BuiltinStructures.PILLAGER_OUTPOST);
        var monsters = outpost.spawnOverrides().get(net.minecraft.world.entity.MobCategory.MONSTER);
        for (var entry : monsters.spawns().unwrap()) dump.printf("outpost %s %s%n", monsters.boundingBox(), entry);
        for (int light = 0; light <= 15; light++) {
            int blockLight = light;
            var level = (ServerLevelAccessor) Proxy.newProxyInstance(ServerLevelAccessor.class.getClassLoader(),
                new Class<?>[] {ServerLevelAccessor.class}, (self, method, values) -> switch (method.getName()) {
                    case "getBrightness" -> values[0] == LightLayer.SKY ? 15 : blockLight;
                    case "getBlockState" -> at.below().equals(values[0]) ? Blocks.GRASS_BLOCK.defaultBlockState() : Blocks.AIR.defaultBlockState();
                    default -> method.isDefault() ? java.lang.reflect.InvocationHandler.invokeDefault(self, method, values)
                        : method.invoke(world, values);
                });
            dump.printf("light %d %s%n", light, SpawnPlacements.checkSpawnRules(EntityTypes.PILLAGER,
                level, EntitySpawnReason.NATURAL, at, new LegacyRandomSource(42)));
        }
        int leaders = 0;
        for (int i = 0; i < 2000; i++) {
            var m = EntityTypes.PILLAGER.create(world, EntitySpawnReason.NATURAL);
            m.finalizeSpawn(world, world.getCurrentDifficultyAt(at), EntitySpawnReason.NATURAL, null);
            if (m.isPatrolLeader()) leaders++;
        }
        dump.printf("leaders %d 2000%n", leaders);
        var allowed = net.minecraft.world.attribute.EnvironmentAttributes.CAN_PILLAGER_PATROL_SPAWN;
        for (int time : new int[]{119999, 120000, 126000}) {
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "time set " + time);
            world.environmentAttributes().invalidateTickCache();
            dump.printf("clock %d %s%n", time, world.environmentAttributes().getDimensionValue(allowed));
        }
        for (int distance : new int[]{20, 50, 100, 200, 400}) {
            var guide = placeMob(world, EntityTypes.PILLAGER.create(world, EntitySpawnReason.PATROL), 40, -60, 0);
            var scout = placeMob(world, EntityTypes.PILLAGER.create(world, EntitySpawnReason.PATROL), 41, -60, 0);
            guide.setPatrolLeader(true);
            guide.setPatrolTarget(new BlockPos(40 + distance, -60, 0));
            guide.setOnGround(true);
            scout.setPatrolTarget(guide.blockPosition());
            world.tickNonPassenger(guide);
            dump.printf("bend %d %s%n", distance, scout.getPatrolTarget());
            guide.discard();
            scout.discard();
        }
        var captain = placeMob(world, EntityTypes.PILLAGER.create(world, EntitySpawnReason.PATROL), 40, -60, 0);
        var follower = placeMob(world, EntityTypes.PILLAGER.create(world, EntitySpawnReason.PATROL), 41, -60, 0);
        captain.setOnGround(true);
        follower.setOnGround(true);
        captain.setNoGravity(false);
        follower.setNoGravity(false);
        captain.setPatrolLeader(true);
        captain.setPatrolTarget(new BlockPos(140, -60, 0));
        var member = saveMob(world, follower);
        member.putBoolean("Patrolling", true);
        follower.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), member));
        for (int t = 1; t <= 4000; t++) {
            if (t == 120) captain.setPatrolTarget(captain.blockPosition());
            captain.checkDespawn();
            if (t <= 240) {
                world.tickNonPassenger(captain);
                world.tickNonPassenger(follower);
                if (t < 5 || t % 20 == 0) dump.printf("leg %d %s %s %s %s%n", t, captain.getPatrolTarget(), follower.getPatrolTarget(),
                    captain.getMoveControl().getSpeedModifier(), follower.getMoveControl().getSpeedModifier());
            } else {
                captain.setPos(40, -60, 0);
                world.tickNonPassenger(captain);
                follower.setPos(41, -60, 0);
            }
        }
        dump.printf("survived %s%n", captain.isAlive());
        captain.discard();
        follower.discard();
        for (int ty : new int[]{0, -60}) {
            var cap = placeMob(world, EntityTypes.PILLAGER.create(world, EntitySpawnReason.PATROL), 40, -60, 0);
            var fol = placeMob(world, EntityTypes.PILLAGER.create(world, EntitySpawnReason.PATROL), 41, -60, 0);
            for (var m : List.of(cap, fol)) { m.setOnGround(true); m.setNoGravity(false); }
            cap.setPatrolLeader(true);
            cap.setPatrolTarget(new BlockPos(46, ty, 0));
            var md = saveMob(world, fol);
            md.putBoolean("Patrolling", true);
            fol.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), md));
            for (int t = 1; t <= 600; t++) {
                world.tickNonPassenger(cap);
                world.tickNonPassenger(fol);
                if (t % 100 == 0) dump.printf("xorbit %d %d %s %s%n", ty, t, cap.getPatrolTarget(), vector(cap.position()));
            }
            cap.discard();
            fol.discard();
        }
        for (var enabled : List.of(false, true)) {
            for (var command : List.of("time set 126000", "gamerule spawn_patrols " + enabled))
                server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), command);
            int groups = 0;
            for (int i = 0; i < 100; i++) {
                new net.minecraft.world.level.levelgen.PatrolSpawner().tick(world, true);
                var pack = world.getEntitiesOfClass(net.minecraft.world.entity.monster.PatrollingMonster.class, player.getBoundingBox().inflate(96));
                if (pack.isEmpty()) continue;
                groups++;
                dump.printf("pack %s %d %d%n", enabled, pack.size(), pack.stream().filter(m -> m.isPatrolLeader()).count());
                for (var m : pack) {
                    dump.printf("member %s %s%n", m.position(), saveMob(world, m));
                    m.discard();
                }
                break;
            }
            dump.printf("groups %s %d%n", enabled, groups);
        }
    }

    static class ProbeObserver extends Farmer {
        @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
                io.netty.channel.ChannelFutureListener listener, boolean flush) {
            if (packet instanceof ClientboundBundlePacket bundle) {
                bundle.subPackets().forEach(this::send);
            } else if (packet instanceof net.minecraft.network.protocol.game.ClientboundBlockDestructionPacket p) {
                events.add("crack:" + p.getId() + ":" + p.getPos().getX() + "," + p.getPos().getY() + "," + p.getPos().getZ() + ":" + p.getProgress());
            } else if (packet instanceof net.minecraft.network.protocol.game.ClientboundLevelEventPacket e) {
                events.add("level:" + e.getType() + ":" + e.getData() + ":" + e.getPos().getX() + "," + e.getPos().getY() + "," + e.getPos().getZ());
            } else if (packet instanceof ClientboundSoundPacket p) {
                events.add(String.format(java.util.Locale.ROOT, "sound:%s:%s:%.2f:%.2f",
                    p.getSound().value().location().getPath(), p.getSource().getName(), p.getVolume(), p.getPitch()));
            } else if (packet instanceof ClientboundAnimatePacket p) {
                events.add("anim:" + p.getId() + ":" + p.getAction());
            } else if (packet instanceof net.minecraft.network.protocol.game.ClientboundTakeItemEntityPacket p) {
                events.add("take:" + p.itemId() + ":" + p.playerId() + ":" + p.amount());
            } else if (packet instanceof ClientboundSetEquipmentPacket p) {
                var parts = new ArrayList<String>();
                for (var slot : p.getSlots()) {
                    parts.add(slot.getFirst().getSerializedName() + "=" + BuiltInRegistries.ITEM.getKey(slot.getSecond().getItem()).getPath() + "x" + slot.getSecond().getCount());
                }
                events.add("equip:" + p.getEntity() + ":" + String.join(",", parts));
            } else {
                super.send(packet, listener, flush);
            }
        }
    }

    static void buildDoorRoom(ServerLevel world, Block doorBlock, boolean open) {
        for (int x = 5; x <= 15; x++) {
            for (int z = 5; z <= 11; z++) {
                world.setBlockAndUpdate(new BlockPos(x, 79, z), Blocks.STONE.defaultBlockState());
                for (int y = 80; y <= 83; y++) {
                    boolean wall = (x == 10 && z >= 6 && z <= 10)
                        || (x >= 10 && x <= 14 && (z == 6 || z == 10))
                        || (x == 14 && z >= 6 && z <= 10)
                        || (y == 83 && x >= 10 && x <= 14 && z >= 6 && z <= 10);
                    // Eye-level glass beside the door lets mobs acquire the target inside.
                    Block block = !wall ? Blocks.AIR
                        : (x == 10 && y == 81 && (z == 7 || z == 9)) ? Blocks.GLASS
                        : Blocks.STONE;
                    world.setBlockAndUpdate(new BlockPos(x, y, z), block.defaultBlockState());
                }
            }
        }
        var lower = doorBlock.defaultBlockState()
            .setValue(BlockStateProperties.HORIZONTAL_FACING, net.minecraft.core.Direction.EAST)
            .setValue(BlockStateProperties.OPEN, open)
            .setValue(BlockStateProperties.DOUBLE_BLOCK_HALF, net.minecraft.world.level.block.state.properties.DoubleBlockHalf.LOWER);
        var upper = lower.setValue(BlockStateProperties.DOUBLE_BLOCK_HALF, net.minecraft.world.level.block.state.properties.DoubleBlockHalf.UPPER);
        world.setBlockAndUpdate(new BlockPos(10, 80, 8), lower);
        world.setBlockAndUpdate(new BlockPos(10, 81, 8), upper);
    }

    static void clearArenaEntities(ServerLevel world, ServerPlayer observer) {
        for (var entity : com.google.common.collect.ImmutableList.copyOf(world.getAllEntities())) {
            if (!(entity instanceof ServerPlayer)) entity.discard();
        }
    }

    static void zombieDoors(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var server = world.getServer();
        var cmds = server.getCommands();
        var src = server.createCommandSourceStack();
        cmds.performPrefixedCommand(src, "time set midnight");
        cmds.performPrefixedCommand(src, "gamerule spawn_mobs false");
        cmds.performPrefixedCommand(src, "gamerule mob_griefing true");
        cmds.performPrefixedCommand(src, "difficulty hard");
        var witness = new ProbeObserver();
        var observer = witness.watch(world);
        observer.setPos(8.5, 84, 13.5);
        world.getChunkSource().move(observer);
        for (int i = 0; i < 5; i++) world.tick(() -> true);

        // 1. Detailed tick-by-tick trace across 3 seeds on Hard for adult zombie with CanBreakDoors:1b.
        for (int seed : new int[]{42, 7, 1337}) {
            clearArenaEntities(world, observer);
            buildDoorRoom(world, Blocks.OAK_DOOR, false);
            cmds.performPrefixedCommand(src, "difficulty hard");
            cmds.performPrefixedCommand(src, "gamerule mob_griefing true");
            cmds.performPrefixedCommand(src, "summon villager 12.5 80 8.5 {NoAI:1b}");
            cmds.performPrefixedCommand(src, "summon zombie 9.2 80 8.5 {CanBreakDoors:1b}");
            Mob zombie = null, villager = null;
            for (var e : world.getAllEntities()) {
                if (e.getType() == EntityTypes.ZOMBIE) zombie = (Mob) e;
                if (e.getType() == EntityTypes.VILLAGER) villager = (Mob) e;
            }
            zombie.getRandom().setSeed(seed);
            zombie.setTarget(villager);
            witness.events.clear();
            for (int tick = 1; tick <= 280; tick++) {
                world.tick(() -> true);
                var evs = witness.drain();
                var lower = BuiltInRegistries.BLOCK.getKey(world.getBlockState(new BlockPos(10, 80, 8)).getBlock()).getPath();
                var upper = BuiltInRegistries.BLOCK.getKey(world.getBlockState(new BlockPos(10, 81, 8)).getBlock()).getPath();
                if (!evs.equals("-") || !lower.equals("oak_door")) {
                    dump.printf("trace seed=%d tick=%d pos=%.2f,%.2f,%.2f door=%s/%s events=%s%n",
                        seed, tick, zombie.getX(), zombie.getY(), zombie.getZ(), lower, upper, evs);
                }
                if (lower.equals("air")) {
                    long items = world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class,
                        new net.minecraft.world.phys.AABB(new BlockPos(10, 80, 8)).inflate(4)).size();
                    dump.printf("broken seed=%d id=%d tick=%d items=%d%n", seed, zombie.getId(), tick, items);
                    break;
                }
            }
        }

        // 2. Difficulties, mob_griefing, mid-break interruptions, door types, starting distance, no target.
        record Scenario(String name, String difficulty, boolean griefing, Block door, boolean open, double startX, boolean hasTarget, String midAction, int midTick) {}
        var scenarios = List.of(
            new Scenario("easy", "easy", true, Blocks.OAK_DOOR, false, 9.2, true, "", 0),
            new Scenario("normal", "normal", true, Blocks.OAK_DOOR, false, 9.2, true, "", 0),
            new Scenario("hard_far", "hard", true, Blocks.OAK_DOOR, false, 6.5, true, "", 0),
            new Scenario("hard_no_target", "hard", true, Blocks.OAK_DOOR, false, 9.2, false, "", 0),
            new Scenario("hard_no_target_moveto", "hard", true, Blocks.OAK_DOOR, false, 9.2, false, "moveto", 1),
            new Scenario("no_grief", "hard", false, Blocks.OAK_DOOR, false, 9.2, true, "", 0),
            new Scenario("grief_off_mid", "hard", true, Blocks.OAK_DOOR, false, 9.2, true, "grief_off", 120),
            new Scenario("open_mid", "hard", true, Blocks.OAK_DOOR, false, 9.2, true, "open", 120),
            new Scenario("remove_mid", "hard", true, Blocks.OAK_DOOR, false, 9.2, true, "remove", 120),
            new Scenario("kill_mid", "hard", true, Blocks.OAK_DOOR, false, 9.2, true, "kill", 120),
            new Scenario("push_far_mid", "hard", true, Blocks.OAK_DOOR, false, 9.2, true, "push", 120),
            new Scenario("lower_diff_mid", "hard", true, Blocks.OAK_DOOR, false, 9.2, true, "normal", 120),
            new Scenario("spruce_door", "hard", true, Blocks.SPRUCE_DOOR, false, 9.2, true, "", 0),
            new Scenario("crimson_door", "hard", true, Blocks.CRIMSON_DOOR, false, 9.2, true, "", 0),
            new Scenario("bamboo_door", "hard", true, Blocks.BAMBOO_DOOR, false, 9.2, true, "", 0),
            new Scenario("copper_door", "hard", true, BuiltInRegistries.BLOCK.getValue(Identifier.parse("copper_door")), false, 9.2, true, "", 0),
            new Scenario("iron_door", "hard", true, Blocks.IRON_DOOR, false, 9.2, true, "", 0),
            new Scenario("already_open", "hard", true, Blocks.OAK_DOOR, true, 9.2, true, "", 0)
        );
        for (var s : scenarios) {
            clearArenaEntities(world, observer);
            buildDoorRoom(world, s.door, s.open);
            cmds.performPrefixedCommand(src, "difficulty " + s.difficulty);
            cmds.performPrefixedCommand(src, "gamerule mob_griefing " + s.griefing);
            if (s.hasTarget) cmds.performPrefixedCommand(src, "summon villager 12.5 80 8.5 {NoAI:1b}");
            cmds.performPrefixedCommand(src, String.format(java.util.Locale.ROOT, "summon zombie %.2f 80 8.5 {CanBreakDoors:1b}", s.startX));
            Mob zombie = null, villager = null;
            for (var e : world.getAllEntities()) {
                if (e.getType() == EntityTypes.ZOMBIE) zombie = (Mob) e;
                if (e.getType() == EntityTypes.VILLAGER) villager = (Mob) e;
            }
            zombie.getRandom().setSeed(42);
            if (villager != null) zombie.setTarget(villager);
            witness.events.clear();
            int firstCrack = -1, breakTick = -1, lastCrackProgress = -99, clearTick = -1;
            String midEvents = "-";
            for (int tick = 1; tick <= 320; tick++) {
                if (s.midAction.equals("moveto") && tick % 10 == 1) {
                    zombie.getNavigation().moveTo(12.5, 80, 8.5, 1.0);
                } else if (tick == s.midTick) {
                    switch (s.midAction) {
                        case "grief_off" -> cmds.performPrefixedCommand(src, "gamerule mob_griefing false");
                        case "open" -> {
                            var st = world.getBlockState(new BlockPos(10, 80, 8));
                            world.setBlockAndUpdate(new BlockPos(10, 80, 8), st.setValue(BlockStateProperties.OPEN, true));
                        }
                        case "remove" -> world.setBlockAndUpdate(new BlockPos(10, 80, 8), Blocks.AIR.defaultBlockState());
                        case "kill" -> zombie.kill(world);
                        case "push" -> zombie.setPos(5.5, 80, 8.5);
                        case "normal" -> cmds.performPrefixedCommand(src, "difficulty normal");
                    }
                }
                world.tick(() -> true);
                var evs = new ArrayList<>(witness.events);
                witness.events.clear();
                for (var ev : evs) {
                    if (ev.startsWith("crack:")) {
                        int prog = Integer.parseInt(ev.substring(ev.lastIndexOf(':') + 1));
                        if (firstCrack < 0 && prog >= 0) firstCrack = tick;
                        lastCrackProgress = prog;
                        if (prog == -1) clearTick = tick;
                    }
                }
                if (s.midTick > 0 && tick >= s.midTick && tick <= s.midTick + 5 && !evs.isEmpty()) {
                    midEvents = (midEvents.equals("-") ? "" : midEvents + ";") + "t" + tick + "=" + String.join("/", evs);
                }
                if (world.getBlockState(new BlockPos(10, 80, 8)).isAir() && !s.midAction.equals("remove")) {
                    if (breakTick < 0) breakTick = tick;
                    if (clearTick >= breakTick) break;
                }
            }
            dump.printf("scenario %s id=%d firstCrack=%d breakTick=%d lastCrack=%d clearTick=%d finalDoor=%s mid=%s%n",
                s.name, zombie.getId(), firstCrack, breakTick, lastCrackProgress, clearTick,
                BuiltInRegistries.BLOCK.getKey(world.getBlockState(new BlockPos(10, 80, 8)).getBlock()).getPath(), midEvents);
        }

        // 3. Variants & babies (summoned with CanBreakDoors:1b vs 0b).
        cmds.performPrefixedCommand(src, "difficulty hard");
        cmds.performPrefixedCommand(src, "gamerule mob_griefing true");
        var baitClient = new ProbeObserver();
        var bait = baitClient.join(world, "Bait");
        bait.setGameMode(GameType.SURVIVAL);
        bait.setPos(12.5, 80, 8.5);
        for (int i = 0; i < 3; i++) world.tick(() -> true);
        for (String kind : List.of("zombie", "husk", "drowned", "zombie_villager", "zombified_piglin", "frostbite", "vindicator")) {
            for (boolean baby : new boolean[]{false, true}) {
                if (kind.equals("vindicator") && baby) continue;
                for (boolean flag : new boolean[]{false, true}) {
                    if (kind.equals("vindicator") && !flag) continue;
                    clearArenaEntities(world, observer);
                    // keep bait alive; clearArenaEntities removes non-observer entities unless guarded
                    buildDoorRoom(world, Blocks.OAK_DOOR, false);
                    bait.setPos(12.5, 80, 8.5);
                    String nbt = "{CanBreakDoors:" + (flag ? "1b" : "0b") + (baby ? ",IsBaby:1b" : "") + "}";
                    cmds.performPrefixedCommand(src, "summon " + kind + " 9.2 80 8.5 " + nbt);
                    Mob mob = null;
                    for (var e : world.getAllEntities()) {
                        if (e instanceof Mob m) mob = m;
                    }
                    var saved = saveMob(world, mob);
                    boolean savedFlag = saved.getBooleanOr("CanBreakDoors", false);
                    mob.getRandom().setSeed(42);
                    mob.setTarget(bait);
                    witness.events.clear();
                    int breakTick = -1, firstCrack = -1;
                    for (int tick = 1; tick <= 280; tick++) {
                        world.tick(() -> true);
                        for (var ev : witness.events) {
                            if (ev.startsWith("crack:") && firstCrack < 0) firstCrack = tick;
                        }
                        witness.events.clear();
                        if (world.getBlockState(new BlockPos(10, 80, 8)).isAir()) {
                            breakTick = tick;
                            break;
                        }
                    }
                    dump.printf("variant %s baby=%b req=%b saved=%b id=%d firstCrack=%d breakTick=%d%n",
                        kind, baby, flag, savedFlag, mob.getId(), firstCrack, breakTick);
                }
            }
        }
        world.getServer().getPlayerList().remove(bait);

        // 4. Distance abort threshold: hold zombie at exact X positions relative to door at x=10.
        for (double x : new double[]{9.2, 8.8, 8.6, 8.5, 8.4, 8.2, 7.9}) {
            clearArenaEntities(world, observer);
            buildDoorRoom(world, Blocks.OAK_DOOR, false);
            cmds.performPrefixedCommand(src, "summon villager 12.5 80 8.5 {NoAI:1b}");
            cmds.performPrefixedCommand(src, "summon zombie 9.2 80 8.5 {CanBreakDoors:1b}");
            Mob zombie = null, villager = null;
            for (var e : world.getAllEntities()) {
                if (e.getType() == EntityTypes.ZOMBIE) zombie = (Mob) e;
                if (e.getType() == EntityTypes.VILLAGER) villager = (Mob) e;
            }
            zombie.getRandom().setSeed(42);
            zombie.setTarget(villager);
            for (int t = 1; t <= 50; t++) world.tick(() -> true);
            zombie.setPos(x, 80, 8.5);
            zombie.getAttribute(Attributes.MOVEMENT_SPEED).setBaseValue(0);
            witness.events.clear();
            int lastProg = -99;
            for (int t = 1; t <= 30; t++) {
                world.tick(() -> true);
                for (var ev : witness.events) {
                    if (ev.startsWith("crack:")) lastProg = Integer.parseInt(ev.substring(ev.lastIndexOf(':') + 1));
                }
                witness.events.clear();
            }
            dump.printf("hold x=%.2f distToCentre=%.3f id=%d lastProg=%d%n", x, Math.abs(10.5 - x), zombie.getId(), lastProg);
        }

        world.getServer().getPlayerList().remove(observer);
    }

    static void mobPickup(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var server = world.getServer();
        var cmds = server.getCommands();
        var src = server.createCommandSourceStack();
        cmds.performPrefixedCommand(src, "time set midnight");
        cmds.performPrefixedCommand(src, "gamerule spawn_mobs false");
        cmds.performPrefixedCommand(src, "gamerule mob_griefing true");
        cmds.performPrefixedCommand(src, "difficulty normal");
        for (int x = 0; x <= 20; x++) for (int z = 0; z <= 20; z++) {
            world.setBlockAndUpdate(new BlockPos(x, 79, z), Blocks.STONE.defaultBlockState());
            for (int y = 80; y <= 84; y++) world.setBlockAndUpdate(new BlockPos(x, y, z), Blocks.AIR.defaultBlockState());
        }
        var witness = new ProbeObserver();
        var observer = witness.watch(world);
        observer.setPos(8.5, 81, 11.5);
        world.getChunkSource().move(observer);
        for (int i = 0; i < 5; i++) world.tick(() -> true);

        // 1. Which mobs pick up an iron_sword / diamond_helmet when CanPickUpLoot:1b is set?
        for (String kind : List.of("zombie", "husk", "drowned", "zombie_villager", "zombified_piglin", "frostbite",
                "skeleton", "stray", "bogged", "parched", "wither_skeleton",
                "piglin", "piglin_brute", "pillager", "vindicator", "creeper", "spider", "pig")) {
            clearArenaEntities(world, observer);
            cmds.performPrefixedCommand(src, "summon " + kind + " 8.5 80 8.5 {CanPickUpLoot:1b,equipment:{}}");
            Mob mob = null;
            for (var e : world.getAllEntities()) if (e instanceof Mob m) mob = m;
            var defMob = BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(kind)).create(world, EntitySpawnReason.COMMAND);
            var defSaved = saveMob(world, (Mob) defMob);
            boolean defaultPickup = defSaved.getBooleanOr("CanPickUpLoot", false);
            cmds.performPrefixedCommand(src, "summon item 8.5 80 8.5 {Item:{id:\"minecraft:diamond_helmet\",count:1}}");
            cmds.performPrefixedCommand(src, "summon item 8.5 80 8.5 {Item:{id:\"minecraft:iron_sword\",count:1}}");
            witness.events.clear();
            for (int t = 0; t < 3; t++) world.tick(() -> true);
            var saved = saveMob(world, mob);
            dump.printf("species %s defaultPickup=%b main=%s head=%s persist=%b dropChances=%s events=%s%n",
                kind, defaultPickup,
                BuiltInRegistries.ITEM.getKey(mob.getMainHandItem().getItem()).getPath(),
                BuiltInRegistries.ITEM.getKey(mob.getItemBySlot(EquipmentSlot.HEAD).getItem()).getPath(),
                mob.isPersistenceRequired(),
                saved.getCompoundOrEmpty("drop_chances"),
                witness.drain());
        }

        // 2. Equipment comparison matrix via live tick pickup.
        var enchants = world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT);
        var sharpness = enchants.getOrThrow(Enchantments.SHARPNESS);
        var unbreaking = enchants.getOrThrow(Enchantments.UNBREAKING);
        var protection = enchants.getOrThrow(Enchantments.PROTECTION);
        var binding = enchants.getOrThrow(Enchantments.BINDING_CURSE);
        var vanishing = enchants.getOrThrow(Enchantments.VANISHING_CURSE);
        var power = enchants.getOrThrow(Enchantments.POWER);

        java.util.function.Function<String, ItemStack> mk = spec -> {
            return switch (spec) {
                case "empty" -> ItemStack.EMPTY;
                case "dirt" -> new ItemStack(Items.DIRT);
                case "dirt5" -> new ItemStack(Items.DIRT, 5);
                case "stone" -> new ItemStack(Items.STONE);
                case "stick" -> new ItemStack(Items.STICK);
                case "wood_sword" -> new ItemStack(Items.WOODEN_SWORD);
                case "stone_sword" -> new ItemStack(Items.STONE_SWORD);
                case "iron_sword" -> new ItemStack(Items.IRON_SWORD);
                case "gold_sword" -> new ItemStack(Items.GOLDEN_SWORD);
                case "diamond_sword" -> new ItemStack(Items.DIAMOND_SWORD);
                case "netherite_sword" -> new ItemStack(Items.NETHERITE_SWORD);
                case "iron_axe" -> new ItemStack(Items.IRON_AXE);
                case "diamond_axe" -> new ItemStack(Items.DIAMOND_AXE);
                case "iron_shovel" -> new ItemStack(Items.IRON_SHOVEL);
                case "iron_spear" -> new ItemStack(Items.IRON_SPEAR);
                case "gold_spear" -> new ItemStack(Items.GOLDEN_SPEAR);
                case "bow" -> new ItemStack(Items.BOW);
                case "crossbow" -> new ItemStack(Items.CROSSBOW);
                case "trident" -> new ItemStack(Items.TRIDENT);
                case "fishing_rod" -> new ItemStack(Items.FISHING_ROD);
                case "ice_ball4" -> new ItemStack(Items.ICE_BALL, 4);
                case "shield" -> new ItemStack(Items.SHIELD);
                case "totem" -> new ItemStack(Items.TOTEM_OF_UNDYING);
                case "shell" -> new ItemStack(Items.NAUTILUS_SHELL);
                case "shell5" -> new ItemStack(Items.NAUTILUS_SHELL, 5);
                case "pumpkin" -> new ItemStack(Items.CARVED_PUMPKIN);
                case "pumpkin5" -> new ItemStack(Items.CARVED_PUMPKIN, 5);
                case "zombie_head" -> new ItemStack(Items.ZOMBIE_HEAD);
                case "leather_helm" -> new ItemStack(Items.LEATHER_HELMET);
                case "copper_helm" -> new ItemStack(Items.COPPER_HELMET);
                case "gold_helm" -> new ItemStack(Items.GOLDEN_HELMET);
                case "chain_helm" -> new ItemStack(Items.CHAINMAIL_HELMET);
                case "iron_helm" -> new ItemStack(Items.IRON_HELMET);
                case "diamond_helm" -> new ItemStack(Items.DIAMOND_HELMET);
                case "netherite_helm" -> new ItemStack(Items.NETHERITE_HELMET);
                case "turtle_helm" -> new ItemStack(Items.TURTLE_HELMET);
                case "leather_chest" -> new ItemStack(Items.LEATHER_CHESTPLATE);
                case "iron_chest" -> new ItemStack(Items.IRON_CHESTPLATE);
                case "diamond_chest" -> new ItemStack(Items.DIAMOND_CHESTPLATE);
                case "netherite_chest" -> new ItemStack(Items.NETHERITE_CHESTPLATE);
                case "elytra" -> new ItemStack(Items.ELYTRA);
                case "diamond_sword_dmg500" -> { var s = new ItemStack(Items.DIAMOND_SWORD); s.setDamageValue(500); yield s; }
                case "diamond_sword_dmg100" -> { var s = new ItemStack(Items.DIAMOND_SWORD); s.setDamageValue(100); yield s; }
                case "gold_ingot" -> new ItemStack(Items.GOLD_INGOT);
                case "gold_nugget" -> new ItemStack(Items.GOLD_NUGGET);
                case "gold_block" -> new ItemStack(Items.GOLD_BLOCK);
                case "diamond_sword_unb" -> { var s = new ItemStack(Items.DIAMOND_SWORD); s.enchant(unbreaking, 1); yield s; }
                case "diamond_sword_dmg500_sharp1" -> { var s = new ItemStack(Items.DIAMOND_SWORD); s.setDamageValue(500); s.enchant(sharpness, 1); yield s; }
                case "diamond_sword_named" -> { var s = new ItemStack(Items.DIAMOND_SWORD); s.set(DataComponents.CUSTOM_NAME, Component.literal("Blade")); yield s; }
                case "iron_sword_sharp5" -> { var s = new ItemStack(Items.IRON_SWORD); s.enchant(sharpness, 5); yield s; }
                case "iron_sword_sharp1" -> { var s = new ItemStack(Items.IRON_SWORD); s.enchant(sharpness, 1); yield s; }
                case "iron_sword_unb1" -> { var s = new ItemStack(Items.IRON_SWORD); s.enchant(unbreaking, 1); yield s; }
                case "iron_sword_vanish" -> { var s = new ItemStack(Items.IRON_SWORD); s.enchant(vanishing, 1); yield s; }
                case "iron_helm_prot4" -> { var s = new ItemStack(Items.IRON_HELMET); s.enchant(protection, 4); yield s; }
                case "iron_helm_unb1" -> { var s = new ItemStack(Items.IRON_HELMET); s.enchant(unbreaking, 1); yield s; }
                case "iron_helm_binding" -> { var s = new ItemStack(Items.IRON_HELMET); s.enchant(binding, 1); yield s; }
                case "iron_helm_dmg50" -> { var s = new ItemStack(Items.IRON_HELMET); s.setDamageValue(50); yield s; }
                case "diamond_helm_dmg50" -> { var s = new ItemStack(Items.DIAMOND_HELMET); s.setDamageValue(50); yield s; }
                case "diamond_helm_dmg50_unb1" -> { var s = new ItemStack(Items.DIAMOND_HELMET); s.setDamageValue(50); s.enchant(unbreaking, 1); yield s; }
                case "bow_power2" -> { var s = new ItemStack(Items.BOW); s.enchant(power, 2); yield s; }
                case "bow_dmg50" -> { var s = new ItemStack(Items.BOW); s.setDamageValue(50); yield s; }
                case "shield_dmg50" -> { var s = new ItemStack(Items.SHIELD); s.setDamageValue(50); yield s; }
                case "shield_unb1" -> { var s = new ItemStack(Items.SHIELD); s.enchant(unbreaking, 1); yield s; }
                default -> throw new IllegalArgumentException(spec);
            };
        };

        record Cmp(String mob, EquipmentSlot slot, String held, String cand) {}
        var cases = List.of(
            // Basic zombie mainhand & offhand & head
            new Cmp("zombie", EquipmentSlot.MAINHAND, "empty", "dirt5"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "dirt", "stone"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "dirt", "iron_sword"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "iron_sword", "dirt"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "wood_sword", "stone_sword"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "iron_sword", "diamond_sword"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "diamond_sword", "iron_sword"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "iron_sword", "iron_axe"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "diamond_sword", "iron_axe"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "iron_axe", "diamond_sword"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "iron_sword", "iron_spear"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "diamond_sword", "netherite_sword"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "diamond_sword_dmg500", "diamond_sword_dmg100"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "diamond_sword_dmg100", "diamond_sword_dmg500"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "diamond_sword", "diamond_sword"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "diamond_sword", "diamond_sword_unb"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "diamond_sword_unb", "diamond_sword"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "diamond_sword", "diamond_sword_named"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "diamond_sword", "diamond_sword_dmg500_sharp1"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "diamond_sword_dmg500_sharp1", "diamond_sword"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "iron_sword_sharp5", "diamond_sword"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "diamond_sword", "iron_sword_sharp5"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "iron_sword", "iron_sword_sharp1"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "iron_sword", "iron_sword_unb1"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "iron_sword_unb1", "iron_sword_sharp1"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "empty", "bow"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "bow", "iron_sword"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "iron_sword", "bow"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "empty", "shield"),
            new Cmp("zombie", EquipmentSlot.OFFHAND, "empty", "shield"),
            new Cmp("zombie", EquipmentSlot.OFFHAND, "shield_dmg50", "shield"),
            new Cmp("zombie", EquipmentSlot.OFFHAND, "shield", "shield_unb1"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "empty", "totem"),
            new Cmp("zombie", EquipmentSlot.MAINHAND, "empty", "shell5"),
            // Armour & head
            new Cmp("zombie", EquipmentSlot.HEAD, "empty", "pumpkin5"),
            new Cmp("zombie", EquipmentSlot.HEAD, "pumpkin", "leather_helm"),
            new Cmp("zombie", EquipmentSlot.HEAD, "leather_helm", "pumpkin"),
            new Cmp("zombie", EquipmentSlot.HEAD, "empty", "zombie_head"),
            new Cmp("zombie", EquipmentSlot.HEAD, "zombie_head", "leather_helm"),
            new Cmp("zombie", EquipmentSlot.HEAD, "leather_helm", "copper_helm"),
            new Cmp("zombie", EquipmentSlot.HEAD, "copper_helm", "gold_helm"),
            new Cmp("zombie", EquipmentSlot.HEAD, "gold_helm", "chain_helm"),
            new Cmp("zombie", EquipmentSlot.HEAD, "chain_helm", "iron_helm"),
            new Cmp("zombie", EquipmentSlot.HEAD, "iron_helm", "diamond_helm"),
            new Cmp("zombie", EquipmentSlot.HEAD, "diamond_helm", "netherite_helm"),
            new Cmp("zombie", EquipmentSlot.HEAD, "iron_helm", "turtle_helm"),
            new Cmp("zombie", EquipmentSlot.HEAD, "iron_helm_prot4", "diamond_helm"),
            new Cmp("zombie", EquipmentSlot.HEAD, "diamond_helm", "iron_helm_prot4"),
            new Cmp("zombie", EquipmentSlot.HEAD, "iron_helm_binding", "diamond_helm"),
            new Cmp("zombie", EquipmentSlot.HEAD, "iron_helm", "iron_helm_unb1"),
            new Cmp("zombie", EquipmentSlot.HEAD, "iron_helm_dmg50", "iron_helm"),
            new Cmp("zombie", EquipmentSlot.HEAD, "diamond_helm", "diamond_helm_dmg50_unb1"),
            new Cmp("zombie", EquipmentSlot.HEAD, "diamond_helm_dmg50_unb1", "diamond_helm"),
            new Cmp("zombie", EquipmentSlot.CHEST, "diamond_chest", "netherite_chest"),
            new Cmp("zombie", EquipmentSlot.CHEST, "empty", "elytra"),
            new Cmp("zombie", EquipmentSlot.CHEST, "elytra", "leather_chest"),
            new Cmp("zombie", EquipmentSlot.CHEST, "leather_chest", "elytra"),
            // Skeleton preferred weapons
            new Cmp("skeleton", EquipmentSlot.MAINHAND, "bow", "diamond_sword"),
            new Cmp("skeleton", EquipmentSlot.MAINHAND, "diamond_sword", "bow"),
            new Cmp("skeleton", EquipmentSlot.MAINHAND, "bow", "bow_power2"),
            new Cmp("skeleton", EquipmentSlot.MAINHAND, "bow_dmg50", "bow"),
            new Cmp("skeleton", EquipmentSlot.MAINHAND, "bow", "crossbow"),
            new Cmp("stray", EquipmentSlot.MAINHAND, "diamond_sword", "bow"),
            new Cmp("bogged", EquipmentSlot.MAINHAND, "diamond_sword", "bow"),
            new Cmp("parched", EquipmentSlot.MAINHAND, "diamond_sword", "bow"),
            // Wither skeleton disliked weapons
            new Cmp("wither_skeleton", EquipmentSlot.MAINHAND, "empty", "bow"),
            new Cmp("wither_skeleton", EquipmentSlot.MAINHAND, "empty", "crossbow"),
            new Cmp("wither_skeleton", EquipmentSlot.MAINHAND, "stone_sword", "bow"),
            new Cmp("wither_skeleton", EquipmentSlot.MAINHAND, "stone_sword", "diamond_sword"),
            // Drowned preferred & offhand shell
            new Cmp("drowned", EquipmentSlot.MAINHAND, "fishing_rod", "trident"),
            new Cmp("drowned", EquipmentSlot.MAINHAND, "diamond_sword", "trident"),
            new Cmp("drowned", EquipmentSlot.MAINHAND, "trident", "diamond_sword"),
            new Cmp("drowned", EquipmentSlot.OFFHAND, "empty", "shell5"),
            new Cmp("drowned", EquipmentSlot.MAINHAND, "empty", "shell5"),
            new Cmp("drowned", EquipmentSlot.OFFHAND, "shell", "shield"),
            // Frostbite
            new Cmp("frostbite", EquipmentSlot.MAINHAND, "iron_sword", "ice_ball4"),
            new Cmp("frostbite", EquipmentSlot.MAINHAND, "ice_ball4", "diamond_sword"),
            // Piglin
            new Cmp("piglin", EquipmentSlot.MAINHAND, "gold_sword", "iron_sword"),
            new Cmp("piglin", EquipmentSlot.MAINHAND, "gold_sword", "diamond_sword"),
            new Cmp("piglin", EquipmentSlot.MAINHAND, "diamond_sword", "gold_spear"),
            new Cmp("piglin", EquipmentSlot.MAINHAND, "diamond_sword", "crossbow"),
            new Cmp("piglin", EquipmentSlot.HEAD, "gold_helm", "diamond_helm"),
            new Cmp("piglin", EquipmentSlot.OFFHAND, "empty", "gold_ingot"),
            new Cmp("piglin", EquipmentSlot.OFFHAND, "empty", "gold_nugget"),
            new Cmp("piglin", EquipmentSlot.OFFHAND, "empty", "gold_block")
        );
        for (var c : cases) {
            clearArenaEntities(world, observer);
            var mob = (Mob) BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(c.mob)).create(world, EntitySpawnReason.COMMAND);
            mob.setPos(8.5, 80, 8.5);
            mob.setCanPickUpLoot(true);
            for (var s : EquipmentSlot.values()) mob.setItemSlot(s, ItemStack.EMPTY);
            if (!c.held.equals("empty")) mob.setItemSlot(c.slot, mk.apply(c.held));
            world.addFreshEntity(mob);
            var item = new net.minecraft.world.entity.item.ItemEntity(world, 8.5, 80, 8.5, mk.apply(c.cand));
            item.setNoPickUpDelay();
            world.addFreshEntity(item);
            witness.events.clear();
            world.tick(() -> true);
            var nowMain = mob.getMainHandItem();
            var nowOff = mob.getOffhandItem();
            var nowSlot = mob.getItemBySlot(c.slot);
            boolean picked = item.isRemoved() || item.getItem().getCount() < mk.apply(c.cand).getCount();
            int rem = item.isRemoved() ? 0 : item.getItem().getCount();
            dump.printf("cmp %s %s %s->%s picked=%b rem=%d slot=%sx%d main=%sx%d off=%sx%d persist=%b%n",
                c.mob, c.slot.getSerializedName(), c.held, c.cand, picked, rem,
                BuiltInRegistries.ITEM.getKey(nowSlot.getItem()).getPath(), nowSlot.getCount(),
                BuiltInRegistries.ITEM.getKey(nowMain.getItem()).getPath(), nowMain.getCount(),
                BuiltInRegistries.ITEM.getKey(nowOff.getItem()).getPath(), nowOff.getCount(),
                mob.isPersistenceRequired());
        }

        // 3. Pickup reach geometry (offsets from zombie at 8.5, 80, 8.5; width 0.6 -> half 0.3).
        for (double[] off : new double[][]{
            {1.30, 0.0, 0.0}, {1.42, 0.0, 0.0}, {1.43, 0.0, 0.0}, {1.45, 0.0, 0.0},
            {0.0, 1.94, 0.0}, {0.0, 1.96, 0.0}, {0.0, 2.0, 0.0}, {0.0, -0.1, 0.0}, {0.0, -0.3, 0.0}
        }) {
            clearArenaEntities(world, observer);
            cmds.performPrefixedCommand(src, "summon zombie 8.5 80 8.5 {CanPickUpLoot:1b,NoGravity:1b,equipment:{}}");
            Mob mob = null;
            for (var e : world.getAllEntities()) if (e instanceof Mob m) mob = m;
            var item = new net.minecraft.world.entity.item.ItemEntity(world, 8.5 + off[0], 80 + off[1], 8.5 + off[2], new ItemStack(Items.IRON_SWORD));
            item.setNoGravity(true);
            item.setDeltaMovement(Vec3.ZERO);
            item.setNoPickUpDelay();
            world.addFreshEntity(item);
            world.tickNonPassenger(mob);
            dump.printf("reach %.2f,%.2f,%.2f picked=%b%n", off[0], off[1], off[2], !mob.getMainHandItem().isEmpty());
        }

        // 4. Replaced item drop rate, durability & vanishing over 200 trials per drop chance.
        for (float chance : new float[]{0.0f, 0.085f, 0.5f, 1.0f, 2.0f}) {
            int dropped = 0;
            int minDmg = 99999, maxDmg = -1;
            for (int trial = 0; trial < 200; trial++) {
                clearArenaEntities(world, observer);
                var mob = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
                mob.setPos(8.5, 80, 8.5);
                mob.setCanPickUpLoot(true);
                mob.getRandom().setSeed(1000 + trial);
                var old = new ItemStack(Items.IRON_SWORD);
                old.setDamageValue(10);
                mob.setItemSlot(EquipmentSlot.MAINHAND, old);
                mob.setDropChance(EquipmentSlot.MAINHAND, chance);
                world.addFreshEntity(mob);
                var cand = new net.minecraft.world.entity.item.ItemEntity(world, 8.5, 80, 8.5, new ItemStack(Items.DIAMOND_SWORD));
                cand.setNoPickUpDelay();
                world.addFreshEntity(cand);
                world.tickNonPassenger(mob);
                for (var ie : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, mob.getBoundingBox().inflate(3))) {
                    if (ie.getItem().is(Items.IRON_SWORD)) {
                        dropped++;
                        int d = ie.getItem().getDamageValue();
                        minDmg = Math.min(minDmg, d);
                        maxDmg = Math.max(maxDmg, d);
                    }
                }
            }
            dump.printf("replace-drop chance=%.3f dropped=%d/200 dmg=%d..%d%n", chance, dropped, minDmg, maxDmg);
        }

        // Vanishing curse on replaced item with guaranteed drop (2.0).
        clearArenaEntities(world, observer);
        {
            var mob = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
            mob.setPos(8.5, 80, 8.5);
            mob.setCanPickUpLoot(true);
            mob.setItemSlot(EquipmentSlot.MAINHAND, mk.apply("iron_sword_vanish"));
            mob.setDropChance(EquipmentSlot.MAINHAND, 2.0f);
            world.addFreshEntity(mob);
            var cand = new net.minecraft.world.entity.item.ItemEntity(world, 8.5, 80, 8.5, new ItemStack(Items.DIAMOND_SWORD));
            cand.setNoPickUpDelay();
            world.addFreshEntity(cand);
            world.tickNonPassenger(mob);
            long dropped = world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, mob.getBoundingBox().inflate(3))
                .stream().filter(ie -> ie.getItem().is(Items.IRON_SWORD)).count();
            dump.printf("replace-vanish dropped=%d%n", dropped);
        }

        // 5. Despawn effect after pickup: far (>128) in Normal vs Peaceful.
        clearArenaEntities(world, observer);
        observer.setGameMode(GameType.SURVIVAL);
        observer.setPos(8.5, 80, 8.5);
        var z1 = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
        z1.setPos(8.5, 80, 8.5);
        z1.setCanPickUpLoot(true);
        world.addFreshEntity(z1);
        var z2 = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
        z2.setPos(8.5, 80, 8.5);
        z2.setCanPickUpLoot(false);
        world.addFreshEntity(z2);
        var sw = new net.minecraft.world.entity.item.ItemEntity(world, 8.5, 80, 8.5, new ItemStack(Items.IRON_SWORD));
        sw.setNoPickUpDelay();
        world.addFreshEntity(sw);
        world.tickNonPassenger(z1);
        // Move observer 140 blocks away and check despawn.
        observer.setPos(148.5, 80, 8.5);
        z1.checkDespawn();
        z2.checkDespawn();
        dump.printf("despawn-normal pickedAlive=%b plainAlive=%b pickedPersist=%b%n",
            !z1.isRemoved(), !z2.isRemoved(), z1.isPersistenceRequired());
        cmds.performPrefixedCommand(src, "difficulty peaceful");
        z1.checkDespawn();
        dump.printf("despawn-peaceful pickedAlive=%b%n", !z1.isRemoved());
        cmds.performPrefixedCommand(src, "difficulty normal");

        // 6. Follow-up pickup edge cases: mainhand occupied during armour comparison, named vs dmg/enchant,
        // gates (mob_griefing, NoAI, CanPickUpLoot:0b, pickup_delay, dead, passenger), equip sounds, packet trace.
        for (String[] pair : new String[][]{
            {"leather_helm", "copper_helm"},
            {"copper_helm", "gold_helm"},
            {"gold_helm", "chain_helm"},
            {"chain_helm", "iron_helm"},
            {"iron_helm", "turtle_helm"},
            {"iron_helm_binding", "diamond_helm"},
            {"leather_helm", "pumpkin"},
            {"leather_chest", "elytra"},
            {"diamond_helm", "diamond_helm_dmg50_unb1"},
            {"diamond_helm_dmg50_unb1", "diamond_helm"},
            {"diamond_helm", "iron_helm_prot4"},
        }) {
            clearArenaEntities(world, observer);
            var mob = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
            mob.setPos(8.5, 80, 8.5);
            mob.setCanPickUpLoot(true);
            mob.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.NETHERITE_SWORD));
            var slot = pair[0].contains("chest") ? EquipmentSlot.CHEST : EquipmentSlot.HEAD;
            mob.setItemSlot(slot, mk.apply(pair[0]));
            world.addFreshEntity(mob);
            var item = new net.minecraft.world.entity.item.ItemEntity(world, 8.5, 80, 8.5, mk.apply(pair[1]));
            item.setNoPickUpDelay();
            world.addFreshEntity(item);
            world.tickNonPassenger(mob);
            var nowSlot = mob.getItemBySlot(slot);
            dump.printf("armour-fullhand %s->%s picked=%b slot=%s%n", pair[0], pair[1], item.isRemoved(),
                BuiltInRegistries.ITEM.getKey(nowSlot.getItem()).getPath());
        }

        // Tiebreakers: named vs damaged, named vs enchanted, pickaxe vs sword, dirt vs named dirt, custom attrs.
        var namedDmgSword = new ItemStack(Items.DIAMOND_SWORD);
        namedDmgSword.setDamageValue(500);
        namedDmgSword.set(DataComponents.CUSTOM_NAME, Component.literal("Worn"));
        var namedDirt = new ItemStack(Items.DIRT);
        namedDirt.set(DataComponents.CUSTOM_NAME, Component.literal("Special"));
        var customStick = new ItemStack(Items.STICK);
        customStick.set(DataComponents.ATTRIBUTE_MODIFIERS,
            net.minecraft.world.item.component.ItemAttributeModifiers.builder()
                .add(Attributes.ATTACK_DAMAGE,
                    new net.minecraft.world.entity.ai.attributes.AttributeModifier(
                        Identifier.parse("test:bonk"), 20.0,
                        net.minecraft.world.entity.ai.attributes.AttributeModifier.Operation.ADD_VALUE),
                    net.minecraft.world.entity.EquipmentSlotGroup.MAINHAND)
                .build());
        var extraPairs = List.of(
            new Object[]{"undmg->named_dmg", new ItemStack(Items.DIAMOND_SWORD), namedDmgSword},
            new Object[]{"named_dmg->undmg", namedDmgSword.copy(), new ItemStack(Items.DIAMOND_SWORD)},
            new Object[]{"unb->named", mk.apply("diamond_sword_unb"), mk.apply("diamond_sword_named")},
            new Object[]{"named->unb", mk.apply("diamond_sword_named"), mk.apply("diamond_sword_unb")},
            new Object[]{"dirt->named_dirt", new ItemStack(Items.DIRT), namedDirt},
            new Object[]{"netherite->custom_stick", new ItemStack(Items.NETHERITE_SWORD), customStick},
            new Object[]{"iron_sword->diamond_pickaxe", new ItemStack(Items.IRON_SWORD), new ItemStack(Items.DIAMOND_PICKAXE)},
            new Object[]{"diamond_pickaxe->iron_sword", new ItemStack(Items.DIAMOND_PICKAXE), new ItemStack(Items.IRON_SWORD)},
            new Object[]{"iron_sword->mace", new ItemStack(Items.IRON_SWORD), new ItemStack(Items.MACE)},
            new Object[]{"netherite_boots->diamond_boots", new ItemStack(Items.NETHERITE_BOOTS), new ItemStack(Items.DIAMOND_BOOTS)},
            new Object[]{"diamond_boots->netherite_boots", new ItemStack(Items.DIAMOND_BOOTS), new ItemStack(Items.NETHERITE_BOOTS)}
        );
        for (var ep : extraPairs) {
            clearArenaEntities(world, observer);
            var mob = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
            mob.setPos(8.5, 80, 8.5);
            mob.setCanPickUpLoot(true);
            var h = ((ItemStack) ep[1]).copy();
            var c = ((ItemStack) ep[2]).copy();
            var slot = ((String) ep[0]).contains("boots") ? EquipmentSlot.FEET : EquipmentSlot.MAINHAND;
            mob.setItemSlot(slot, h);
            if (slot != EquipmentSlot.MAINHAND) mob.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.NETHERITE_SWORD));
            world.addFreshEntity(mob);
            var item = new net.minecraft.world.entity.item.ItemEntity(world, 8.5, 80, 8.5, c);
            item.setNoPickUpDelay();
            world.addFreshEntity(item);
            world.tickNonPassenger(mob);
            dump.printf("tie %s picked=%b%n", ep[0], item.isRemoved());
        }

        // Gates & packets (observer close by and tracking).
        observer.setGameMode(GameType.CREATIVE);
        observer.setPos(8.5, 81, 10.5);
        for (String gate : List.of("normal", "no_grief", "no_ai", "flag_false", "delay_1", "baby_zombie", "sound_sword", "sound_pumpkin", "sound_iron_helm", "sound_shield")) {
            clearArenaEntities(world, observer);
            cmds.performPrefixedCommand(src, "gamerule mob_griefing " + !gate.equals("no_grief"));
            var mob = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
            mob.setPos(8.5, 80, 8.5);
            mob.setCanPickUpLoot(!gate.equals("flag_false"));
            mob.setNoAi(gate.equals("no_ai"));
            mob.setBaby(gate.equals("baby_zombie"));
            world.addFreshEntity(mob);
            world.tick(() -> true); // ensure observer tracks mob
            var stack = switch (gate) {
                case "sound_pumpkin" -> new ItemStack(Items.CARVED_PUMPKIN);
                case "sound_iron_helm" -> new ItemStack(Items.IRON_HELMET);
                case "sound_shield" -> new ItemStack(Items.SHIELD);
                default -> new ItemStack(Items.IRON_SWORD);
            };
            var item = new net.minecraft.world.entity.item.ItemEntity(world, 8.5, 80, 8.5, stack);
            if (gate.equals("delay_1")) item.setPickUpDelay(2); else item.setNoPickUpDelay();
            world.addFreshEntity(item);
            witness.events.clear();
            world.tick(() -> true);
            dump.printf("gate %s picked=%b events=%s%n", gate, item.isRemoved(), witness.drain());
        }
        // 6b. Extra micro-checks: dirt in mainhand + worse helm, custom armor, knockback resistance,
        // non-name component (lore / unbreakable), dead mob, passenger mob.
        var loreSword = new ItemStack(Items.DIAMOND_SWORD);
        loreSword.set(DataComponents.LORE, new net.minecraft.world.item.component.ItemLore(List.of(Component.literal("Lore"))));
        var unbreakSword = new ItemStack(Items.DIAMOND_SWORD);
        unbreakSword.set(DataComponents.UNBREAKABLE, net.minecraft.util.Unit.INSTANCE);
        var customHelm = new ItemStack(Items.LEATHER_HELMET);
        customHelm.set(DataComponents.ATTRIBUTE_MODIFIERS,
            net.minecraft.world.item.component.ItemAttributeModifiers.builder()
                .add(Attributes.ARMOR,
                    new net.minecraft.world.entity.ai.attributes.AttributeModifier(
                        Identifier.parse("test:helm"), 10.0,
                        net.minecraft.world.entity.ai.attributes.AttributeModifier.Operation.ADD_VALUE),
                    net.minecraft.world.entity.EquipmentSlotGroup.HEAD)
                .build());
        var kbChest = new ItemStack(Items.DIAMOND_CHESTPLATE);
        kbChest.set(DataComponents.ATTRIBUTE_MODIFIERS,
            net.minecraft.world.item.component.ItemAttributeModifiers.builder()
                .add(Attributes.ARMOR,
                    new net.minecraft.world.entity.ai.attributes.AttributeModifier(
                        Identifier.parse("test:a"), 8.0,
                        net.minecraft.world.entity.ai.attributes.AttributeModifier.Operation.ADD_VALUE),
                    net.minecraft.world.entity.EquipmentSlotGroup.CHEST)
                .add(Attributes.ARMOR_TOUGHNESS,
                    new net.minecraft.world.entity.ai.attributes.AttributeModifier(
                        Identifier.parse("test:t"), 2.0,
                        net.minecraft.world.entity.ai.attributes.AttributeModifier.Operation.ADD_VALUE),
                    net.minecraft.world.entity.EquipmentSlotGroup.CHEST)
                .add(Attributes.KNOCKBACK_RESISTANCE,
                    new net.minecraft.world.entity.ai.attributes.AttributeModifier(
                        Identifier.parse("test:k"), 0.5,
                        net.minecraft.world.entity.ai.attributes.AttributeModifier.Operation.ADD_VALUE),
                    net.minecraft.world.entity.EquipmentSlotGroup.CHEST)
                .build());
        for (var ep : List.of(
            new Object[]{"sword->lore_sword", EquipmentSlot.MAINHAND, new ItemStack(Items.DIAMOND_SWORD), loreSword},
            new Object[]{"sword->unbreak_sword", EquipmentSlot.MAINHAND, new ItemStack(Items.DIAMOND_SWORD), unbreakSword},
            new Object[]{"iron_helm->custom_helm", EquipmentSlot.HEAD, new ItemStack(Items.IRON_HELMET), customHelm},
            new Object[]{"diamond_chest->kb_chest", EquipmentSlot.CHEST, new ItemStack(Items.DIAMOND_CHESTPLATE), kbChest}
        )) {
            clearArenaEntities(world, observer);
            var mob = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
            mob.setPos(8.5, 80, 8.5);
            mob.setCanPickUpLoot(true);
            var slot = (EquipmentSlot) ep[1];
            mob.setItemSlot(slot, ((ItemStack) ep[2]).copy());
            if (slot != EquipmentSlot.MAINHAND) mob.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.NETHERITE_SWORD));
            world.addFreshEntity(mob);
            var item = new net.minecraft.world.entity.item.ItemEntity(world, 8.5, 80, 8.5, ((ItemStack) ep[3]).copy());
            item.setNoPickUpDelay();
            world.addFreshEntity(item);
            world.tickNonPassenger(mob);
            dump.printf("micro %s picked=%b%n", ep[0], item.isRemoved());
        }
        {
            clearArenaEntities(world, observer);
            var mob = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
            mob.setPos(8.5, 80, 8.5);
            mob.setCanPickUpLoot(true);
            mob.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.DIRT));
            mob.setItemSlot(EquipmentSlot.HEAD, new ItemStack(Items.IRON_HELMET));
            world.addFreshEntity(mob);
            var item = new net.minecraft.world.entity.item.ItemEntity(world, 8.5, 80, 8.5, new ItemStack(Items.GOLDEN_HELMET));
            item.setNoPickUpDelay();
            world.addFreshEntity(item);
            world.tickNonPassenger(mob);
            dump.printf("micro dirt_plus_helm->gold_helm picked=%b main=%s head=%s%n",
                item.isRemoved(),
                BuiltInRegistries.ITEM.getKey(mob.getMainHandItem().getItem()).getPath(),
                BuiltInRegistries.ITEM.getKey(mob.getItemBySlot(EquipmentSlot.HEAD).getItem()).getPath());
        }
        {
            clearArenaEntities(world, observer);
            var mob = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
            mob.setPos(8.5, 80, 8.5);
            mob.setCanPickUpLoot(true);
            world.addFreshEntity(mob);
            mob.kill(world);
            var item = new net.minecraft.world.entity.item.ItemEntity(world, 8.5, 80, 8.5, new ItemStack(Items.IRON_SWORD));
            item.setNoPickUpDelay();
            world.addFreshEntity(item);
            world.tickNonPassenger(mob);
            dump.printf("micro dead picked=%b%n", item.isRemoved());
        }
        {
            clearArenaEntities(world, observer);
            var chicken = EntityTypes.CHICKEN.create(world, EntitySpawnReason.COMMAND);
            chicken.setPos(8.5, 80, 8.5);
            world.addFreshEntity(chicken);
            var mob = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
            mob.setBaby(true);
            mob.setPos(8.5, 80, 8.5);
            mob.setCanPickUpLoot(true);
            world.addFreshEntity(mob);
            mob.startRiding(chicken);
            var item = new net.minecraft.world.entity.item.ItemEntity(world, 8.5, 80, 8.5, new ItemStack(Items.IRON_SWORD));
            item.setNoPickUpDelay();
            world.addFreshEntity(item);
            world.tick(() -> true);
            dump.printf("micro passenger picked=%b%n", item.isRemoved());
        }
        for (String kind : List.of("witch", "evoker", "illusioner", "villager", "iron_golem", "snow_golem")) {
            clearArenaEntities(world, observer);
            var mob = (Mob) BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(kind)).create(world, EntitySpawnReason.COMMAND);
            mob.setPos(8.5, 80, 8.5);
            mob.setCanPickUpLoot(true);
            world.addFreshEntity(mob);
            var item = new net.minecraft.world.entity.item.ItemEntity(world, 8.5, 80, 8.5, new ItemStack(Items.IRON_SWORD));
            item.setNoPickUpDelay();
            world.addFreshEntity(item);
            world.tickNonPassenger(mob);
            dump.printf("micro species_%s picked=%b main=%s%n", kind, item.isRemoved(),
                BuiltInRegistries.ITEM.getKey(mob.getMainHandItem().getItem()).getPath());
        }
        cmds.performPrefixedCommand(src, "gamerule mob_griefing true");

        world.getServer().getPlayerList().remove(observer);
    }

    static void creeperDrops(ServerLevel world) throws Exception {
        forceArea(world, 0);
        var server = world.getServer();
        var cmds = server.getCommands();
        var src = server.createCommandSourceStack();
        cmds.performPrefixedCommand(src, "time set midnight");
        cmds.performPrefixedCommand(src, "gamerule spawn_mobs false");
        cmds.performPrefixedCommand(src, "gamerule mob_drops true");
        cmds.performPrefixedCommand(src, "gamerule mob_griefing true");
        cmds.performPrefixedCommand(src, "difficulty normal");
        for (int x = 0; x <= 20; x++) for (int z = 0; z <= 20; z++) {
            world.setBlockAndUpdate(new BlockPos(x, 79, z), Blocks.STONE.defaultBlockState());
            for (int y = 80; y <= 84; y++) world.setBlockAndUpdate(new BlockPos(x, y, z), Blocks.AIR.defaultBlockState());
        }

        // 1. Skeleton / stray / bogged / parched / wither_skeleton / pillager / player kills of creeper.
        for (String mode : List.of("skeleton-arrow", "stray-arrow", "bogged-arrow", "parched-arrow",
                "wither-melee", "skeleton-melee", "pillager-arrow", "charged-skeleton-arrow",
                "skeleton-dead-arrow", "skeleton-mob-drops-off")) {
            clearArenaEntities(world, null);
            cmds.performPrefixedCommand(src, "gamerule mob_drops " + !mode.equals("skeleton-mob-drops-off"));
            var creeper = EntityTypes.CREEPER.create(world, EntitySpawnReason.COMMAND);
            creeper.setPos(8.5, 80, 8.5);
            creeper.setNoAi(true);
            creeper.setHealth(1.0f);
            if (mode.equals("charged-skeleton-arrow")) {
                var tag = saveMob(world, creeper);
                tag.putBoolean("powered", true);
                creeper.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), tag));
            }
            world.addFreshEntity(creeper);
            Mob killer = switch (mode) {
                case "stray-arrow" -> EntityTypes.STRAY.create(world, EntitySpawnReason.COMMAND);
                case "bogged-arrow" -> EntityTypes.BOGGED.create(world, EntitySpawnReason.COMMAND);
                case "parched-arrow" -> EntityTypes.PARCHED.create(world, EntitySpawnReason.COMMAND);
                case "wither-melee" -> EntityTypes.WITHER_SKELETON.create(world, EntitySpawnReason.COMMAND);
                case "pillager-arrow" -> EntityTypes.PILLAGER.create(world, EntitySpawnReason.COMMAND);
                default -> EntityTypes.SKELETON.create(world, EntitySpawnReason.COMMAND);
            };
            killer.setPos(5.5, 80, 8.5);
            killer.setNoAi(true);
            world.addFreshEntity(killer);
            if (mode.endsWith("-melee")) {
                creeper.hurtServer(world, world.damageSources().mobAttack(killer), 10.0f);
            } else {
                var arrow = new net.minecraft.world.entity.projectile.arrow.Arrow(world, killer, new ItemStack(Items.ARROW), new ItemStack(Items.BOW));
                arrow.setPos(7.5, 80.5, 8.5);
                arrow.setDeltaMovement(2.0, 0.0, 0.0);
                world.addFreshEntity(arrow);
                if (mode.equals("skeleton-dead-arrow")) killer.discard();
                for (int t = 0; t < 5 && creeper.isAlive(); t++) world.tick(() -> true);
            }
            var drops = world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class, creeper.getBoundingBox().inflate(4))
                .stream().map(ie -> BuiltInRegistries.ITEM.getKey(ie.getItem().getItem()).getPath() + "x" + ie.getItem().getCount())
                .sorted().toList();
            dump.printf("disc %s alive=%b drops=%s%n", mode, creeper.isAlive(), drops);
        }

        // 2. Charged creeper head drops: single victim per species.
        cmds.performPrefixedCommand(src, "gamerule mob_drops true");
        for (String victimKind : List.of("zombie", "skeleton", "wither_skeleton", "creeper", "piglin",
                "husk", "drowned", "zombie_villager", "frostbite", "stray", "bogged", "parched",
                "zombified_piglin", "pig", "villager")) {
            clearArenaEntities(world, null);
            for (int x = 5; x <= 12; x++) for (int z = 5; z <= 12; z++)
                world.setBlockAndUpdate(new BlockPos(x, 79, z), Blocks.BEDROCK.defaultBlockState());
            cmds.performPrefixedCommand(src, "summon " + victimKind + " 9.0 80 8.5 {NoAI:1b,Health:1.0f}");
            cmds.performPrefixedCommand(src, "summon creeper 8.5 80 8.5 {powered:1b,ignited:1b,Fuse:1s}");
            for (int t = 0; t < 3; t++) world.tick(() -> true);
            var drops = world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class,
                    new net.minecraft.world.phys.AABB(new BlockPos(8, 80, 8)).inflate(6))
                .stream().map(ie -> BuiltInRegistries.ITEM.getKey(ie.getItem().getItem()).getPath() + "x" + ie.getItem().getCount())
                .sorted().toList();
            dump.printf("head-single %s drops=%s%n", victimKind, drops);
        }

        // 3. Multi-victim, non-charged, mob_griefing=false, mob_drops=false, pig+zombie+skeleton, totem+skeleton.
        for (String test : List.of("three-zombies", "pig-zombie-skeleton", "totem-zombie-skeleton",
                "uncharged-zombie", "griefing-false", "mob-drops-false")) {
            clearArenaEntities(world, null);
            cmds.performPrefixedCommand(src, "gamerule mob_griefing " + !test.equals("griefing-false"));
            cmds.performPrefixedCommand(src, "gamerule mob_drops " + !test.equals("mob-drops-false"));
            switch (test) {
                case "three-zombies" -> {
                    for (int i = 0; i < 3; i++)
                        cmds.performPrefixedCommand(src, "summon zombie " + (9.0 + i * 0.2) + " 80 8.5 {NoAI:1b,Health:1.0f}");
                }
                case "pig-zombie-skeleton" -> {
                    cmds.performPrefixedCommand(src, "summon pig 9.0 80 8.5 {NoAI:1b,Health:1.0f}");
                    cmds.performPrefixedCommand(src, "summon zombie 9.2 80 8.5 {NoAI:1b,Health:1.0f}");
                    cmds.performPrefixedCommand(src, "summon skeleton 9.4 80 8.5 {NoAI:1b,Health:1.0f}");
                }
                case "totem-zombie-skeleton" -> {
                    cmds.performPrefixedCommand(src, "summon zombie 9.0 80 8.5 {NoAI:1b,Health:1.0f,equipment:{offhand:{id:\"minecraft:totem_of_undying\",count:1}}}");
                    cmds.performPrefixedCommand(src, "summon skeleton 9.2 80 8.5 {NoAI:1b,Health:1.0f}");
                }
                default -> cmds.performPrefixedCommand(src, "summon zombie 9.0 80 8.5 {NoAI:1b,Health:1.0f}");
            }
            String powered = test.equals("uncharged-zombie") ? "0b" : "1b";
            cmds.performPrefixedCommand(src, "summon creeper 8.5 80 8.5 {powered:" + powered + ",ignited:1b,Fuse:1s}");
            for (int t = 0; t < 3; t++) world.tick(() -> true);
            var drops = world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class,
                    new net.minecraft.world.phys.AABB(new BlockPos(8, 80, 8)).inflate(6))
                .stream().map(ie -> BuiltInRegistries.ITEM.getKey(ie.getItem().getItem()).getPath() + "x" + ie.getItem().getCount())
                .sorted().toList();
            long heads = drops.stream().filter(d -> d.contains("head") || d.contains("skull")).count();
            dump.printf("head-case %s heads=%d drops=%s%n", test, heads, drops);
        }
    }

    static void strayConversion(ServerLevel world) throws Exception {
        var at = new BlockPos(8, 80, 8);
        world.getChunk(0, 0);
        world.getServer().getCommands().performPrefixedCommand(world.getServer().createCommandSourceStack(), "time set midnight");
        var witness = new Farmer();
        var observer = witness.join(world, "Observer");
        observer.setGameMode(GameType.CREATIVE);
        observer.setPos(4.5, 80, 8.5);
        for (String plot : List.of("snow", "boots", "helmet", "gap", "exit", "disabled", "reload", "early")) {
            witness.events.clear();
            var skeleton = placeMob(world, EntityTypes.SKELETON.create(world, EntitySpawnReason.COMMAND), 8.5, 80, 8.5);
            skeleton.getRandom().setSeed(42);
            skeleton.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.IRON_SWORD));
            skeleton.setPersistenceRequired();
            if (plot.equals("boots")) skeleton.setItemSlot(EquipmentSlot.FEET, new ItemStack(Items.LEATHER_BOOTS));
            if (plot.equals("helmet")) skeleton.setItemSlot(EquipmentSlot.HEAD, new ItemStack(Items.LEATHER_HELMET));
            skeleton.setNoAi(plot.equals("disabled"));
            for (int tick = 1; tick <= 620; tick++) {
                boolean snow = !(plot.equals("gap") && tick == 100 || plot.equals("exit") && tick > 160);
                var state = (snow ? Blocks.POWDER_SNOW : Blocks.AIR).defaultBlockState();
                world.setBlockAndUpdate(at, state);
                world.setBlockAndUpdate(at.above(), state);
                skeleton.setPos(8.5, 80, 8.5);
                skeleton.setDeltaMovement(Vec3.ZERO);
                world.tickNonPassenger(skeleton);
                if (skeleton.isRemoved()) break;
                var data = saveMob(world, skeleton);
                dump.printf("clock %s %d %b %d %d%n", plot, tick, snow, data.getIntOr("StrayConversionTime", -2), data.getIntOr("FreezingTime", -2));
                if (tick == 200 && plot.equals("reload") || tick == 100 && plot.equals("early")) {
                    skeleton.discard();
                    skeleton = EntityTypes.SKELETON.create(world, EntitySpawnReason.LOAD);
                    skeleton.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), data));
                    if (!world.addFreshEntity(skeleton)) throw new IllegalStateException("Skeleton reload failed");
                }
            }
            for (var entity : com.google.common.collect.ImmutableList.copyOf(world.getAllEntities())) {
                if (!(entity instanceof Mob mob) || mob.isRemoved()) continue;
                dump.printf("result %s %s %s %b %s%n", plot, BuiltInRegistries.ENTITY_TYPE.getKey(mob.getType()),
                    mob.getMainHandItem().getItem(), mob.isPersistenceRequired(),
                    witness.events.stream().filter(e -> e.startsWith("level:")).findFirst().orElse("-"));
                mob.discard();
            }
        }
        world.getServer().getPlayerList().remove(observer);
    }

    static void frostbite(ServerLevel world) throws Exception {
        world.getChunk(0, 0);
        var source = world.getServer().createCommandSourceStack();
        world.getServer().getCommands().performPrefixedCommand(source, "time set midnight");
        var frozen = placeMob(world, EntityTypes.FROSTBITE.create(world, EntitySpawnReason.COMMAND), 2.5, 80, 2.5);
        var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 3.5, 80, 2.5);
        var freeze = net.minecraft.world.effect.MobEffects.FREEZING;
        dump.printf("attributes %.1f %.2f %.1f %.1f %.1f%n", frozen.getMaxHealth(),
            frozen.getAttributeValue(Attributes.MOVEMENT_SPEED), frozen.getAttributeValue(Attributes.ATTACK_DAMAGE),
            frozen.getAttributeValue(Attributes.ARMOR), frozen.getAttributeValue(Attributes.FOLLOW_RANGE));
        frozen.doHurtTarget(world, pig);
        dump.printf("melee health %.1f duration %d%n", pig.getHealth(), pig.getEffect(freeze).getDuration());
        for (int tick = 1; tick <= 61; tick++) {
            world.tickNonPassenger(pig);
            if (tick == 1 || tick == 59 || tick == 60 || tick == 61) {
                dump.printf("freezing %d %d %.1f%n", tick, pig.getTicksFrozen(), pig.getHealth());
            }
        }
        dump.printf("immunity zombie %s frostbite %s pig %s%n",
            EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND).canBeAffected(new net.minecraft.world.effect.MobEffectInstance(freeze, 60)),
            frozen.canBeAffected(new net.minecraft.world.effect.MobEffectInstance(freeze, 60)),
            pig.canBeAffected(new net.minecraft.world.effect.MobEffectInstance(freeze, 60)));
        var ranged = EntityTypes.FROSTBITE.create(world, EntitySpawnReason.COMMAND);
        ranged.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.IRON_SWORD));
        var equipped = ranged.equipItemIfPossible(world, new ItemStack(Items.ICE_BALL, 4));
        var rejected = ranged.equipItemIfPossible(world, new ItemStack(Items.DIAMOND_SWORD));
        dump.printf("preferred %s %s %s%n", equipped, rejected, ranged.getMainHandItem());
        placeMob(world, ranged, 2.5, 90, 2.5);
        var target = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 10.5, 90, 2.5);
        ranged.setTarget(target);
        for (int tick = 1; tick <= 65; tick++) {
            ranged.setPos(2.5, 90, 2.5);
            ranged.setDeltaMovement(Vec3.ZERO);
            world.tickNonPassenger(ranged);
            var shots = world.getEntitiesOfClass(net.minecraft.world.entity.projectile.throwableitemprojectile.IceBall.class,
                ranged.getBoundingBox().inflate(16));
            if (!shots.isEmpty()) {
                dump.printf("ranged-goal %d %.4f %d%n", tick,
                    shots.getFirst().getDeltaMovement().length(), ranged.getMainHandItem().getCount());
                shots.forEach(Entity::discard);
                break;
            }
        }
        ranged.discard();
        target.discard();

        var a = net.minecraft.world.effect.MobEffects.POISON;
        var b = net.minecraft.world.effect.MobEffects.REGENERATION;
        var c = net.minecraft.world.effect.MobEffects.WITHER;
        for (var type : List.of(EntityTypes.ZOMBIE, EntityTypes.FROSTBITE, EntityTypes.PIG,
                EntityTypes.SPIDER, EntityTypes.WITHER_SKELETON)) {
            var mob = type.create(world, EntitySpawnReason.COMMAND);
            dump.printf("effect-accepts %s %s %s %s%n", type,
                mob.canBeAffected(new net.minecraft.world.effect.MobEffectInstance(a, 60)),
                mob.canBeAffected(new net.minecraft.world.effect.MobEffectInstance(b, 60)),
                mob.canBeAffected(new net.minecraft.world.effect.MobEffectInstance(c, 60)));
        }

        var victim = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, 80, 4.5);
        var shot = new net.minecraft.world.entity.projectile.throwableitemprojectile.IceBall(
            world, 5.5, 80.5, 4.5, new ItemStack(Items.ICE_BALL));
        shot.setDeltaMovement(1.5, 0.0, 0.0);
        world.addFreshEntity(shot);
        for (int tick = 1; tick <= 4 && !shot.isRemoved(); tick++) {
            world.tickNonPassenger(shot);
            dump.printf("ice-ball %d %.5f %.5f %.5f %.1f %s %s%n", tick, shot.getX(), shot.getY(),
                shot.getDeltaMovement().length(), victim.getHealth(), victim.hasEffect(freeze), shot.isRemoved());
        }

        var zombie = placeMob(world, EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND), 10.5, 80, 10.5);
        var at = zombie.blockPosition();
        world.setBlockAndUpdate(at, Blocks.POWDER_SNOW.defaultBlockState());
        world.setBlockAndUpdate(at.above(), Blocks.POWDER_SNOW.defaultBlockState());
        var inWater = placeMob(world, EntityTypes.FROSTBITE.create(world, EntitySpawnReason.COMMAND), 13.5, 80, 13.5);
        world.setBlockAndUpdate(inWater.blockPosition(), Blocks.WATER.defaultBlockState());
        world.setBlockAndUpdate(inWater.blockPosition().above(), Blocks.WATER.defaultBlockState());
        inWater.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.ICE_BALL));
        for (int tick = 1; tick <= 902; tick++) {
            if (!zombie.isRemoved()) {
                zombie.setPos(10.5, 80, 10.5);
                zombie.setDeltaMovement(Vec3.ZERO);
                world.tickNonPassenger(zombie);
                if (tick == 139 || tick == 140 || tick == 440 || zombie.isRemoved()) {
                    var nbt = saveMob(world, zombie);
                    dump.printf("conversion snow %d %d %d %s%n", tick, nbt.getIntOr("FreezingTime", -1),
                        nbt.getIntOr("FrostbiteConversionTime", -1), zombie.isRemoved());
                }
            }
            if (!inWater.isRemoved()) {
                inWater.setPos(13.5, 80, 13.5);
                inWater.setDeltaMovement(Vec3.ZERO);
                world.tickNonPassenger(inWater);
                if (tick == 599 || tick == 600 || tick == 900 || inWater.isRemoved()) {
                    var nbt = saveMob(world, inWater);
                    dump.printf("conversion water %d %d %d %s%n", tick, nbt.getIntOr("InWaterTime", -1),
                        nbt.getIntOr("DrownedConversionTime", -1), inWater.isRemoved());
                }
            }
        }
        for (var mob : world.getEntitiesOfClass(Mob.class, new net.minecraft.world.phys.AABB(9, 79, 9, 15, 83, 15))) {
            dump.printf("converted %s %.1f %s%n", mob.getType(), mob.getHealth(), mob.getMainHandItem());
        }

        var hazards = new BlockPos(1, 80, 10);
        for (var block : List.of(Blocks.ICICLE, Blocks.ICE_CRYSTAL, Blocks.BRITTLE_ICE, Blocks.POWDER_SNOW,
                Blocks.MAGMA_BLOCK, Blocks.CACTUS, Blocks.WITHER_ROSE)) {
            world.setBlockAndUpdate(hazards.below(), Blocks.STONE.defaultBlockState());
            world.setBlock(hazards, block.defaultBlockState(), Block.UPDATE_CLIENTS);
            var type = net.minecraft.world.level.pathfinder.WalkNodeEvaluator.getPathTypeStatic(pig, hazards);
            var above = net.minecraft.world.level.pathfinder.WalkNodeEvaluator.getPathTypeStatic(pig, hazards.above());
            dump.printf("hazard %s %s %s %.1f%n", block, type, above, frozen.getPathfindingMalus(above));
            hazards = hazards.east(2);
        }

        var origin = new BlockPos(2, 100, 2);
        java.util.TreeMap<String, Integer> maxima = new java.util.TreeMap<>();
        for (int seed = 0; seed < 32; seed++) {
            var mob = placeMob(world, EntityTypes.FROSTBITE.create(world, EntitySpawnReason.COMMAND),
                2.5, 100, 2.5);
            mob.hurtServer(world, world.damageSources().genericKill(), 100);
            for (var item : world.getEntitiesOfClass(net.minecraft.world.entity.item.ItemEntity.class,
                    new net.minecraft.world.phys.AABB(origin).inflate(2))) {
                var stack = item.getItem();
                maxima.merge(BuiltInRegistries.ITEM.getKey(stack.getItem()).getPath(), stack.getCount(), Math::max);
                item.discard();
            }
            mob.discard();
        }
        dump.printf("drops maxima %s%n", maxima);
    }

    static void winterReview(ServerLevel world) throws Exception {
        world.getChunk(0, 0);
        var server = world.getServer();
        world.getGameRules().set(GameRules.RANDOM_TICK_SPEED, 0, server);
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "time set midnight");
        var player = new ServerPlayer(server, world, new GameProfile(new UUID(0, 1), "WinterProbe"),
            ClientInformation.createDefault());
        player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND),
            player, CommonListenerCookie.createInitial(player.getGameProfile(), false)) {
            @Override public void send(net.minecraft.network.protocol.Packet<?> packet) {}
            @Override public boolean hasClientLoaded() { return true; }
        };
        player.setGameMode(GameType.SURVIVAL);
        player.setInvulnerableTime(0);

        var shot = new net.minecraft.world.entity.projectile.throwableitemprojectile.IceBall(
            world, 2.5, 90.5, 2.5, new ItemStack(Items.ICE_BALL));
        shot.setNoGravity(true);
        shot.setDeltaMovement(1.5, 0.0, 0.0);
        world.tickNonPassenger(shot);
        var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
        shot.saveWithoutId(output);
        var saved = output.buildResult();
        var reloaded = EntityTypes.ICE_BALL.create(world, EntitySpawnReason.COMMAND);
        reloaded.load(net.minecraft.world.level.storage.TagValueInput.create(
            ProblemReporter.DISCARDING, world.registryAccess(), saved));
        world.tickNonPassenger(reloaded);
        dump.printf("ice-ball-gravity %.5f %.5f %s %.5f %.5f%n", shot.getX(), shot.getY(),
            saved.getBooleanOr("NoGravity", false), reloaded.getX(), reloaded.getY());

        var freeze = net.minecraft.world.effect.MobEffects.FREEZING;
        player.setPos(6.5, 84, 6.5);
        world.setBlockAndUpdate(new BlockPos(6, 83, 6), Blocks.STONE.defaultBlockState());
        var pig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 8.5, 84, 6.5);
        for (boolean damage : new boolean[] {false, true}) {
            world.getGameRules().set(GameRules.FREEZE_DAMAGE, damage, server);
            for (var living : List.<LivingEntity>of(player, pig)) {
                living.setHealth(living.getMaxHealth());
                living.setInvulnerableTime(0);
                living.setTicksFrozen(140);
                living.addEffect(new net.minecraft.world.effect.MobEffectInstance(freeze, 100));
                for (int tick = 0; tick < 41; tick++) {
                    if (living == player) {
                        player.tick();
                        player.doTick();
                    } else {
                        world.tickNonPassenger(pig);
                    }
                }
                dump.printf("freeze-rule %s %s %d %.1f%n", damage, living.getType(),
                    living.getTicksFrozen(), living.getHealth());
                living.removeEffect(freeze);
            }
        }

        player.setTicksFrozen(0);
        player.getEntityData().packDirty();
        var sync = (ServerEntity.Synchronizer) Proxy.newProxyInstance(
            ServerEntity.Synchronizer.class.getClassLoader(), new Class<?>[] {ServerEntity.Synchronizer.class},
            (self, method, values) -> {
                if (values != null && values[0] instanceof ClientboundSetEntityDataPacket packet) {
                    for (var entry : packet.packedItems()) {
                        if (entry.id() == 7) {
                            dump.printf("frozen-metadata %s %s%n", method.getName(), entry.value());
                        }
                    }
                }
                return null;
            });
        var tracked = new ServerEntity(world, player, net.minecraft.world.entity.UpdateInterval.periodic(2), true, sync);
        player.setTicksFrozen(1);
        tracked.sendChanges();
        player.doTick();
        tracked.sendChanges();

        var pickup = EntityTypes.FROSTBITE.create(world, EntitySpawnReason.COMMAND);
        for (var item : List.of(Items.STONE, Items.CARVED_PUMPKIN, Items.IRON_SWORD, Items.DIAMOND_SWORD, Items.ICE_BALL,
                Items.ICE_BALL, Items.IRON_HELMET, Items.DIAMOND_HELMET, Items.IRON_HELMET)) {
            var picked = pickup.equipItemIfPossible(world, new ItemStack(item, item == Items.ICE_BALL || item == Items.STONE || item == Items.CARVED_PUMPKIN ? 4 : 1));
            dump.printf("pickup %s %s %s %s%n", item, picked, pickup.getMainHandItem(),
                pickup.getItemBySlot(EquipmentSlot.HEAD));
        }

        var tip = new BlockPos(4, 80, 4);
        world.setBlockAndUpdate(tip.below(), Blocks.STONE.defaultBlockState());
        world.setBlockAndUpdate(tip, Blocks.ICICLE.defaultBlockState()
            .setValue(BlockStateProperties.VERTICAL_DIRECTION, net.minecraft.core.Direction.UP));
        var state = world.getBlockState(tip);
        var fallPig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
        fallPig.setPos(4.5, 80.6875, 4.5);
        state.getBlock().fallOn(world, state, tip, fallPig, 1.25);
        dump.printf("icicle-fall %.1f%n", fallPig.getMaxHealth() - fallPig.getHealth());
        var random = RandomSource.create(42);
        for (boolean wet : new boolean[] {false, true}) {
            var hanging = new BlockPos(wet ? 6 : 4, 92, 4);
            world.setBlockAndUpdate(hanging.above(), Blocks.PACKED_ICE.defaultBlockState());
            world.setBlockAndUpdate(hanging, Blocks.ICICLE.defaultBlockState()
                .setValue(BlockStateProperties.VERTICAL_DIRECTION, net.minecraft.core.Direction.DOWN)
                .setValue(BlockStateProperties.WATERLOGGED, wet));
            for (int sample = 0; sample < 2000 && world.isEmptyBlock(hanging.below()); sample++) {
                world.getBlockState(hanging).randomTick(world, hanging, random);
            }
            dump.printf("icicle-growth %s %s%n", wet, world.getBlockState(hanging.below()));
        }

        world.setChunkForced(0, 0, true);
        var runTasks = GameTestServer.class.getDeclaredMethod("waitUntilNextTick");
        runTasks.setAccessible(true);
        long deadline = System.nanoTime() + 15_000_000_000L;
        while (!world.getChunkSource().isPositionTicking(0)
                || !world.areEntitiesActuallyLoadedAndTicking(new ChunkPos(0, 0))) {
            runTasks.invoke(server);
            for (int task = 0; task < 64 && world.getChunkSource().pollTask(); task++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Fixture chunk never started ticking");
        }
        var standingPig = placeMob(world, EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND), 14.5, 80.1, 5.5);
        standingPig.getAttribute(Attributes.MOVEMENT_SPEED).setBaseValue(0);
        for (var living : List.<LivingEntity>of(player, standingPig)) {
            var brittle = new BlockPos(living == player ? 12 : 14, 79, 5);
            world.setBlockAndUpdate(brittle, Blocks.BRITTLE_ICE.defaultBlockState());
            living.setPos(brittle.getX() + 0.5, 80.1, 5.5);
            living.setDeltaMovement(Vec3.ZERO);
            living.setNoGravity(false);
            var previous = "";
            for (int tick = 0; tick <= 105; tick++) {
                if (tick != 0) {
                    var previousAge = living.tickCount;
                    world.tick(() -> true);
                    if (living.tickCount == previousAge) world.tickNonPassenger(living);
                    if (living == player) player.doTick();
                }
                var current = world.getBlockState(brittle).toString();
                if (!current.equals(previous)) {
                    dump.printf("brittle-stationary %s %d %s%n", living.getType(), tick, current);
                    previous = current;
                }
            }
        }
        for (int x = 1; x < 15; x++) {
            for (int z = 9; z < 12; z++) {
                world.setBlockAndUpdate(new BlockPos(x, 79, z), Blocks.STONE.defaultBlockState());
            }
        }
        for (var weapon : List.of(Items.IRON_SWORD, Items.ICE_BALL)) {
            var villager = placeMob(world, EntityTypes.VILLAGER.create(world, EntitySpawnReason.COMMAND), 10.5, 80, 10.5);
            villager.setNoAi(true);
            var frostbite = placeMob(world, EntityTypes.FROSTBITE.create(world, EntitySpawnReason.COMMAND),
                weapon == Items.IRON_SWORD ? 9.5 : 2.5, 80, 10.5);
            frostbite.setNoGravity(false);
            frostbite.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(weapon));
            boolean shotAtVillager = false;
            for (int tick = 0; tick < 100 && villager.getHealth() == 20; tick++) {
                frostbite.setDeltaMovement(Vec3.ZERO);
                world.tickNonPassenger(frostbite);
                var shots = world.getEntitiesOfClass(net.minecraft.world.entity.projectile.throwableitemprojectile.IceBall.class,
                    frostbite.getBoundingBox().inflate(16));
                if (!shots.isEmpty()) {
                    shotAtVillager = true;
                    shots.forEach(Entity::discard);
                    break;
                }
            }
            dump.printf("villager %s %s %.1f %s %s%n", weapon, frostbite.getTarget() == villager,
                villager.getHealth(), villager.hasEffect(freeze), shotAtVillager);
            if (weapon == Items.IRON_SWORD && villager.getHealth() == 20) {
                boolean hurt = frostbite.doHurtTarget(world, villager);
                dump.printf("villager-melee %s %.1f %s%n", hurt, villager.getHealth(), villager.hasEffect(freeze));
            }
            frostbite.discard();
            villager.discard();
        }

        pig.discard();
    }

    static void entity(CompoundTag tag) {
        var pos = tag.getListOrEmpty("Pos");
        var rot = tag.getListOrEmpty("Rotation");
        dump.printf("entity %s %s %s %s %s %s %s %s %d %d %s%n",
            tag.getStringOr("id", "?"), pos.getDoubleOr(0, 0), pos.getDoubleOr(1, 0), pos.getDoubleOr(2, 0),
            rot.getFloatOr(0, 0), rot.getFloatOr(1, 0), tag.getStringOr("variant", "-"),
            tag.getStringOr("sound_variant", "-"), tag.getIntOr("Age", 0), tag.getByteOr("Color", (byte) -1), tag);
    }

    static void flat(ServerLevel world, String[] args) throws Exception {
        var biomeKey = ResourceKey.create(Registries.BIOME, Identifier.parse(args[1]));
        var biome = world.registryAccess().lookupOrThrow(Registries.BIOME).getOrThrow(biomeKey);
        var biomes = new BiomeManager((x, y, z) -> biome, 0);
        var origin = new ChunkPos(Integer.parseInt(args[2]), Integer.parseInt(args[3]));
        boolean trace = args[4].startsWith("trace");
        boolean legacy = args[4].endsWith("legacy");
        var ground = BuiltInRegistries.BLOCK.getValue(Identifier.parse(System.getenv().getOrDefault("MOB_PROBE_GROUND", "grass_block")));
        boolean stripes = System.getenv("MOB_PROBE_STRIPES") != null;
        var env = new EnvironmentAttributeReader() {
            public <T> T getDimensionValue(EnvironmentAttribute<T> attr) {
                return world.environmentAttributes().getDimensionValue(attr);
            }
            public <T> T getValue(EnvironmentAttribute<T> attr, Vec3 at, SpatialAttributeInterpolator ignored) {
                if (trace) dump.println("attribute " + attr + " " + at);
                return biome.value().getAttributes().applyModifier(attr, getDimensionValue(attr));
            }
        };
        var proxy = (ServerLevelAccessor) Proxy.newProxyInstance(
            ServerLevelAccessor.class.getClassLoader(), new Class<?>[] {ServerLevelAccessor.class},
            (self, method, values) -> {
                return switch (method.getName()) {
                    case "getBiomeManager" -> biomes;
                    case "getUncachedNoiseBiome", "getBiome", "getNoiseBiome" -> biome;
                    case "environmentAttributes" -> env;
                    case "getHeight" -> {
                        if (values == null) yield world.getHeight();
                        if (trace) dump.println("height " + java.util.Arrays.toString(values));
                        yield 64;
                    }
                    case "getBlockState" -> {
                        var pos = (BlockPos) values[0];
                        if (trace) dump.println("block " + pos.toShortString());
                        yield (pos.getY() >= 64 ? Blocks.AIR : stripes && pos.getX() % 2 == 0 ? Blocks.STONE : ground).defaultBlockState();
                    }
                    case "getFluidState" -> ((ServerLevelAccessor) self).getBlockState((BlockPos) values[0]).getFluidState();
                    case "getEntities" -> List.of();
                    case "addFreshEntity" -> {
                        var entity = (Entity) values[0];
                        var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                        entity.save(output);
                        entity(output.buildResult());
                        yield true;
                    }
                    default -> {
                        if (method.isDefault()) yield java.lang.reflect.InvocationHandler.invokeDefault(self, method, values);
                        try {
                            yield method.invoke(world, values);
                        } catch (InvocationTargetException e) {
                            throw e.getCause();
                        }
                    }
                };
            });
        for (int i = 5; i < args.length; i++) {
            long seed = Long.parseLong(args[i]);
            var random = new WorldgenRandom(legacy ? new LegacyRandomSource(0) : new XoroshiroRandomSource(0));
            random.setDecorationSeed(seed, origin.getMinBlockX(), origin.getMinBlockZ());
            dump.printf("flat %d %d %d %s%s %s%n", seed, origin.x(), origin.z(), args[1],
                stripes ? " striped" : "", BuiltInRegistries.BLOCK.getKey(ground));
            var observed = trace ? (RandomSource) Proxy.newProxyInstance(
                RandomSource.class.getClassLoader(), new Class<?>[] {RandomSource.class},
                (self, method, values) -> {
                    if (method.isDefault()) return java.lang.reflect.InvocationHandler.invokeDefault(self, method, values);
                    var result = method.invoke(random, values);
                    dump.println(method.getName() + " " + java.util.Arrays.toString(values) + " -> " + result);
                    return result;
                }) : random;
            NaturalSpawner.spawnMobsForChunkGeneration(proxy, origin.getWorldPosition().atY(world.getMaxY()), origin, observed);
        }
    }

    @SuppressWarnings("unchecked")
    static void strollWaits(ServerLevel world) throws Exception {
        for (var rule : List.of(GameRules.SPAWN_MOBS, GameRules.ADVANCE_TIME, GameRules.MOB_GRIEFING))
            world.getGameRules().set(rule, false, world.getServer());
        cmd(world, "time set midnight");
        forceArea(world, 1);
        pushFloor(world, false);
        var player = anchor(world, 0, 12.5, 100, 8.5, true);
        tickN(world, 30);
        for (String kind : List.of("silverfish", "hoglin", "zoglin")) {
            var type = (net.minecraft.world.entity.EntityType<Mob>) BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(kind));
            for (int seed = 0; seed < 256; seed++) {
                clearArenaEntities(world, player);
                player.setGameMode(GameType.SPECTATOR);
                var mob = pushSpawn(world, type, 4.5, 100, 8.5, false, false, false, false, seed, 7002);
                for (int t = 1; t <= 22; t++) {
                    if (t == 7) {
                        player.setGameMode(GameType.SURVIVAL);
                        mob.hurtServer(world, world.damageSources().playerAttack(player), 1);
                        mob.setDeltaMovement(Vec3.ZERO);
                        mob.setOnGround(true);
                    }
                    world.tick(() -> true);
                    var nav = mob.getNavigation();
                    dump.printf("%s %d %d %b %s %.6f %.6f%n", kind, seed, t, mob.getTarget() != null,
                        nav.isDone() ? "-" : nav.getTargetPos().toShortString().replace(" ", ""), mob.getX(), mob.getZ());
                }
                mob.discard();
            }
            dump.flush();
        }
    }

}
