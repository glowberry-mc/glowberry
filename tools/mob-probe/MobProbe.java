import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Proxy;
import java.nio.file.Path;
import java.nio.file.Files;
import java.io.PrintWriter;
import java.io.DataOutputStream;
import java.util.List;
import java.util.Optional;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.Registries;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.nbt.CompoundTag;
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
import net.minecraft.world.attribute.EnvironmentAttribute;
import net.minecraft.world.attribute.EnvironmentAttributeReader;
import net.minecraft.world.attribute.SpatialAttributeInterpolator;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.SpawnPlacements;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.NaturalSpawner;
import net.minecraft.world.level.ServerLevelAccessor;
import net.minecraft.world.level.biome.BiomeManager;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.chunk.storage.SerializableChunkData;
import net.minecraft.world.level.levelgen.WorldGenSettings;
import net.minecraft.world.level.levelgen.WorldOptions;
import net.minecraft.world.level.levelgen.presets.WorldPresets;
import net.minecraft.world.level.levelgen.LegacyRandomSource;
import net.minecraft.world.level.levelgen.WorldgenRandom;
import net.minecraft.world.level.levelgen.XoroshiroRandomSource;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.phys.Vec3;

/** Runs vanilla population without ticking or starting a network listener. */
public final class MobProbe {
    static PrintWriter dump;

    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("mobs");
            var packs = ServerPacksSource.createPackRepository(storage);
            boolean real = args[0].equals("normal") || args[0].equals("survey");
            var server = real ? normalServer(storage, packs, Long.parseLong(args[1]))
                : GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = real ? MinecraftServer.class.getDeclaredMethod("createLevels")
                : GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            try (var file = new PrintWriter(Files.newBufferedWriter(Path.of("mobs.txt")))) {
                dump = file;
                switch (args[0]) {
                    case "flat" -> flat(server.overworld(), args);
                    case "normal" -> normal(server.overworld(), args);
                    case "survey" -> survey(server.overworld(), args);
                    case "placements" -> placements(args);
                    default -> throw new IllegalArgumentException(args[0]);
                }
            }
            server.close();
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static GameTestServer normalServer(LevelStorageSource.LevelStorageAccess storage, PackRepository packs, long seed) throws Exception {
        var packConfig = new WorldLoader.PackConfig(packs, WorldDataConfiguration.DEFAULT, false, true);
        var config = new WorldLoader.InitConfig(packConfig, Commands.CommandSelection.DEDICATED, PermissionSet.ALL_PERMISSIONS);
        var stem = Util.blockUntilDone(executor -> WorldLoader.load(config, context -> {
            var dimensions = WorldPresets.createNormalWorldDimensions(context.datapackWorldRegistries());
            var baked = dimensions.bake(context.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM));
            var difficulty = new LevelSettings.DifficultySettings(Difficulty.NORMAL, false, false);
            var settings = new LevelSettings("Mob Probe", GameType.SURVIVAL, difficulty, false, context.dataConfiguration());
            var data = new PrimaryLevelData(settings, baked.specialWorldProperty(), com.mojang.serialization.Lifecycle.stable());
            // Skip spawn preparation so every requested chunk is still a protochunk.
            data.setInitialized(true);
            var options = new WorldOptions(seed, false, false);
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

    static void survey(ServerLevel world, String[] args) {
        int radius = Integer.parseInt(args[2]);
        var nearest = new java.util.HashMap<String, ChunkPos>();
        for (int z = -radius; z <= radius; z += 8) {
            for (int x = -radius; x <= radius; x += 8) {
                var biome = world.uncachedBiomeResolver().getNoiseBiome(x * 4, 79, z * 4).getRegisteredName();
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

    static void placements(String[] args) {
        for (int i = 1; i < args.length; i++) {
            var type = BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(args[i]));
            var placement = SpawnPlacements.getPlacementType(type);
            dump.printf("%s %s %s %s %s%n", args[i], SpawnPlacements.getHeightmapType(type), type.getWidth(), type.getHeight(),
                placement.getClass().getSimpleName());
        }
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
            dump.printf("flat %d %d %d %s%s%n", seed, origin.x(), origin.z(), args[1], stripes ? " striped" : "");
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
}
